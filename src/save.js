(function () {
  'use strict';
  const invoke = window.__TAURI__.core.invoke;
  const $ = (id) => document.getElementById(id);
  const MAX_DIM = 16384;
  const MAX_PIXELS = 64000000;
  const FORMAT_INFO = {
    png: { ext: '.png', label: 'PNG', hint: 'PNG 格式为无损压缩，支持透明背景，不使用质量参数。' },
    jpeg: { ext: '.jpg', label: 'JPEG', hint: 'JPEG 使用白底有损压缩，不支持透明背景；质量越高越清晰。' },
    webp: { ext: '.webp', label: 'WebP', hint: 'WebP 使用有损压缩，通常比 JPEG 更小；适合网页与聊天分享。' },
  };
  const st = {
    origW: 0, origH: 0, baseW: 0, baseH: 0, defaultDir: '', desktopDir: '',
    dir: '', name: '', format: 'png', quality: 90,
    width: 0, height: 0, unit: 'pixel', lock: true,
    showResult: true, result: null, previewMode: 'original',
    previewUrl: '', estimateSeq: 0, estimateTimer: 0, saving: false,
    overwriteResolve: null, toastTimer: 0, copied: false, copyError: '',
  };

  function errMsg(e) { return e && e.message ? e.message : String(e || '未知错误'); }
  function clamp(n, lo, hi) { return Math.min(hi, Math.max(lo, n)); }
  function intOr(v, fallback) { const n = Number.parseInt(v, 10); return Number.isFinite(n) ? n : fallback; }
  function formatBytes(bytes) {
    if (!Number.isFinite(bytes) || bytes < 0) return '—';
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10240 ? 2 : 1)} KB`;
    return `${(bytes / 1048576).toFixed(2)} MB`;
  }
  function extOf(fmt) { return (FORMAT_INFO[fmt] || FORMAT_INFO.png).ext; }
  function labelOf(fmt) { return (FORMAT_INFO[fmt] || FORMAT_INFO.png).label; }
  function asArrayBuffer(buf) {
    if (buf instanceof ArrayBuffer) return buf;
    if (buf && buf.buffer) return buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);
    return new Uint8Array(buf).buffer;
  }
  function showFormError(msg) {
    const el = $('formError');
    if (!msg) { el.classList.add('hidden'); el.textContent = ''; return; }
    el.textContent = msg; el.classList.remove('hidden');
  }
  function showToast(msg, isError) {
    const el = $('toast');
    el.textContent = msg;
    el.style.background = isError ? 'rgba(170,36,36,.94)' : 'rgba(22,32,48,.92)';
    el.classList.remove('hidden');
    clearTimeout(st.toastTimer);
    st.toastTimer = setTimeout(() => el.classList.add('hidden'), 2400);
  }
  function setActionToast(msg) {
    $('savedActionToast').textContent = msg || '';
    if (msg) setTimeout(() => { if ($('savedActionToast').textContent === msg) $('savedActionToast').textContent = ''; }, 2200);
  }

  function dimsValid() {
    return st.width >= 1 && st.height >= 1 && st.width <= MAX_DIM && st.height <= MAX_DIM;
  }
  function areaValid() { return dimsValid() && st.width * st.height <= MAX_PIXELS; }
  function syncDimWarning() {
    const warn = $('sizeWarning');
    if (!dimsValid()) {
      warn.textContent = `输出宽高需在 1–${MAX_DIM} px 之间。`;
      warn.classList.remove('hidden');
    } else if (st.width * st.height > MAX_PIXELS) {
      warn.textContent = '输出像素总数过大（最多约 6400 万像素），请降低尺寸。';
      warn.classList.remove('hidden');
    } else {
      warn.classList.add('hidden'); warn.textContent = '';
    }
    $('saveBtn').disabled = st.saving || !areaValid();
    $('systemDialogBtn').disabled = st.saving || !areaValid();
    if (st.previewMode === 'effect') updatePreviewBadge();
  }
  function syncDimInputs(updatePercent) {
    $('widthInput').value = String(st.width);
    $('heightInput').value = String(st.height);
    if (updatePercent && st.baseW > 0) {
      $('percentInput').value = String(Math.max(1, Math.round(st.width / st.baseW * 100)));
    }
    $('percentResult').textContent = `${st.width} × ${st.height} px`;
    $('baseSizeText').textContent = `原始尺寸 ${st.baseW} × ${st.baseH} px`;
    syncDimWarning();
    scheduleEstimate();
  }
  function setWidth(raw, fromInput) {
    const baseW = st.baseW || 1, baseH = st.baseH || 1;
    let w = intOr(raw, st.width);
    if (w < 1) w = 1;
    if (w > MAX_DIM) w = MAX_DIM;
    let h;
    if (st.lock) {
      h = Math.max(1, Math.round(w * baseH / baseW));
      if (h > MAX_DIM) { h = MAX_DIM; w = clamp(Math.round(h * baseW / baseH), 1, MAX_DIM); }
    } else {
      h = st.height || baseH;
    }
    st.width = w; st.height = h;
    if (fromInput && st.lock && String(raw).trim() !== '') $('heightInput').value = String(h);
    syncDimInputs(false);
  }
  function setHeight(raw, fromInput) {
    const baseW = st.baseW || 1, baseH = st.baseH || 1;
    let h = intOr(raw, st.height);
    if (h < 1) h = 1;
    if (h > MAX_DIM) h = MAX_DIM;
    let w;
    if (st.lock) {
      w = Math.max(1, Math.round(h * baseW / baseH));
      if (w > MAX_DIM) { w = MAX_DIM; h = clamp(Math.round(w * baseH / baseW), 1, MAX_DIM); }
    } else {
      w = st.width || baseW;
    }
    st.width = w; st.height = h;
    if (fromInput && st.lock && String(raw).trim() !== '') $('widthInput').value = String(w);
    syncDimInputs(false);
  }
  function applyPercent(raw) {
    let p = Number(raw);
    if (!Number.isFinite(p)) p = 100;
    p = clamp(p, 1, 800);
    st.width = clamp(Math.round(st.baseW * p / 100), 1, MAX_DIM);
    st.height = clamp(Math.round(st.baseH * p / 100), 1, MAX_DIM);
    $('percentInput').value = String(Math.round(p));
    syncDimInputs(false);
  }
  function resetSize() {
    st.width = st.baseW; st.height = st.baseH;
    $('percentInput').value = '100';
    $('sizePreset').value = '';
    syncDimInputs(false);
  }
  function setUnit(unit) {
    st.unit = unit;
    $('unitPixel').classList.toggle('active', unit === 'pixel');
    $('unitPercent').classList.toggle('active', unit === 'percent');
    $('pixelRow').classList.toggle('hidden', unit !== 'pixel');
    $('percentRow').classList.toggle('hidden', unit !== 'percent');
    if (unit === 'percent') {
      $('percentInput').value = String(Math.max(1, Math.round(st.width / st.baseW * 100)));
      $('percentResult').textContent = `${st.width} × ${st.height} px`;
    }
  }

  function scheduleEstimate() {
    clearTimeout(st.estimateTimer);
    const seq = ++st.estimateSeq;
    if (!areaValid()) { $('estimateValue').textContent = '—'; return; }
    $('estimateValue').textContent = '计算中…';
    st.estimateTimer = setTimeout(async () => {
      try {
        const bytes = await invoke('save_workbench_estimate', {
          format: st.format, quality: Math.round(st.quality), width: st.width, height: st.height,
        });
        if (seq !== st.estimateSeq) return;
        $('estimateValue').textContent = formatBytes(bytes);
      } catch (e) {
        if (seq !== st.estimateSeq) return;
        $('estimateValue').textContent = '不可用';
        showFormError('体积预估失败：' + errMsg(e));
      }
    }, 160);
  }

  function updatePreviewBadge() {
    const b = $('previewBadge');
    if (st.previewMode === 'effect') {
      b.textContent = `导出效果 · ${st.width} × ${st.height} · ${labelOf(st.format)}`;
      $('footMode').textContent = '保存效果预览（应用美化与输出尺寸）';
    } else {
      b.textContent = `原图 ${st.origW} × ${st.origH}（含标注）`;
      $('footMode').textContent = '原始冻结截图与标注 · 不应用美化';
    }
    b.classList.remove('hidden');
  }
  async function setPreviewMode(mode) {
    if (mode !== 'original' && mode !== 'effect') return;
    st.previewMode = mode;
    $('modeOriginal').classList.toggle('active', mode === 'original');
    $('modeEffect').classList.toggle('active', mode === 'effect');
    $('previewLoading').classList.remove('hidden');
    $('previewError').classList.add('hidden');
    try {
      const buf = asArrayBuffer(await invoke('save_workbench_preview', { effect: mode === 'effect' }));
      if (st.previewMode !== mode) return;
      const blob = new Blob([buf], { type: 'image/png' });
      const url = URL.createObjectURL(blob);
      const old = st.previewUrl;
      st.previewUrl = url;
      $('previewImage').src = url;
      $('previewImage').classList.remove('hidden');
      if (old) setTimeout(() => URL.revokeObjectURL(old), 300);
      updatePreviewBadge();
    } catch (e) {
      $('previewImage').classList.add('hidden');
      $('previewError').textContent = '预览加载失败：' + errMsg(e);
      $('previewError').classList.remove('hidden');
      $('previewBadge').classList.add('hidden');
    } finally {
      $('previewLoading').classList.add('hidden');
    }
  }

  function syncFormatUi() {
    const info = FORMAT_INFO[st.format] || FORMAT_INFO.png;
    $('formatSelect').value = st.format;
    $('extLabel').textContent = info.ext;
    $('formatHint').textContent = info.hint;
    $('qualityGroup').classList.toggle('hidden', st.format === 'png');
    $('qualityRange').value = String(st.quality);
    $('qualityValue').textContent = String(st.quality);
    updatePreviewBadge();
    scheduleEstimate();
  }

  function setSaving(flag, text) {
    st.saving = flag;
    $('saveBtn').disabled = flag || !areaValid();
    $('systemDialogBtn').disabled = flag || !areaValid();
    $('cancelBtn').disabled = flag;
    $('saveBtn').querySelector('span').textContent = flag ? (text || '正在保存…') : '保存图像';
  }

  function askOverwrite(fileLabel) {
    return new Promise((resolve) => {
      st.overwriteResolve = resolve;
      $('overwriteText').textContent = `“${fileLabel}” 已经存在。覆盖原文件？此操作无法撤销。`;
      $('overwriteModal').classList.remove('hidden');
      $('overwriteCancel').focus();
    });
  }
  function closeOverwrite(answer) {
    if (!st.overwriteResolve) return;
    const resolve = st.overwriteResolve;
    st.overwriteResolve = null;
    $('overwriteModal').classList.add('hidden');
    resolve(answer);
  }

  function currentOptions() {
    const fmt = st.format;
    return {
      dir: st.dir.trim(), file_name: $('fileName').value.trim(), format: fmt,
      quality: Math.round(st.quality), width: st.width, height: st.height,
    };
  }
  function invokeOptions(opts) {
    return { dir: opts.dir, fileName: opts.file_name, format: opts.format, quality: opts.quality, width: opts.width, height: opts.height };
  }
  function validateBeforeSave(opts) {
    if (!opts.dir) return '请填写保存位置。';
    if (!opts.file_name) return '请填写文件名。';
    if (!dimsValid()) return `输出宽高需在 1–${MAX_DIM} px 之间。`;
    if (!areaValid()) return '输出像素总数过大（最多约 6400 万像素）。';
    return '';
  }

  async function doSave(overwrite) {
    if (st.saving) return;
    showFormError('');
    const opts = currentOptions();
    const bad = validateBeforeSave(opts);
    if (bad) { showFormError(bad); return; }
    setSaving(true, '正在保存…');
    try {
      const out = await invoke('save_workbench_save', { ...invokeOptions(opts), overwrite: !!overwrite });
      if (out.status === 'exists') {
        setSaving(false);
        const yes = await askOverwrite(`${opts.file_name}${extOf(opts.format)}`);
        if (yes) await doSave(true);
        return;
      }
      if (out.status === 'saved' && out.result) await handleSaved(out);
    } catch (e) {
      showFormError('保存失败：' + errMsg(e));
    } finally {
      if (!st.result) setSaving(false);
    }
  }

  async function doSystemSave() {
    if (st.saving) return;
    showFormError('');
    const opts = currentOptions();
    const bad = validateBeforeSave(opts);
    if (bad) { showFormError(bad); return; }
    setSaving(true, '正在打开…');
    try {
      const out = await invoke('save_workbench_system_dialog', invokeOptions(opts));
      if (out && out.status === 'saved' && out.result) await handleSaved(out);
    } catch (e) {
      showFormError('系统保存失败：' + errMsg(e));
    } finally {
      if (!st.result) setSaving(false, '保存图像');
    }
  }

  async function handleSaved(out) {
    st.result = out.result;
    st.showResult = out.showResult !== false;
    st.copied = out.copied === true;
    st.copyError = out.copyError || '';
    if (!st.showResult) {
      await invoke('save_workbench_done').catch(() => {});
      return;
    }
    renderSaved();
  }

  function renderSaved() {
    const r = st.result;
    if (!r) return;
    $('app').dataset.view = 'saved';
    $('editPanel').classList.add('hidden');
    $('savedPanel').classList.remove('hidden');
    $('savedName').textContent = r.fileName;
    $('savedDir').textContent = r.dir;
    $('savedMeta').textContent = `${r.width} × ${r.height} px · ${formatBytes(r.bytes)} · ${labelOf(r.format)}`;
    $('showResultCheck').checked = st.showResult;
    $('savedActionToast').textContent = '';
    if (st.copied) setActionToast('文件已保存，并已自动复制最终图像到剪贴板');
    else if (st.copyError) showToast('文件已保存，但自动复制失败：' + st.copyError, true);
    $('openFolderBtn').focus();
  }

  async function bindState() {
    const s = await invoke('get_save_workbench_state');
    st.origW = s.originalWidth; st.origH = s.originalHeight;
    st.baseW = s.baseWidth; st.baseH = s.baseHeight;
    st.width = s.baseWidth; st.height = s.baseHeight;
    st.defaultDir = s.defaultDir || ''; st.desktopDir = s.desktopDir || '';
    st.dir = st.defaultDir;
    st.name = s.defaultName || 'SnapCard';
    st.format = ['png', 'jpeg', 'webp'].includes(s.format) ? s.format : 'png';
    st.quality = clamp(Number(s.quality) || 90, 20, 100);
    st.showResult = s.showResult !== false;
    st.result = s.result || null;
    $('dirInput').value = st.dir;
    $('fileName').value = st.name;
    $('sourceDims').textContent = `${s.originalWidth} × ${s.originalHeight} px${s.beautyEnabled ? ` · 美化后基准 ${s.baseWidth} × ${s.baseHeight}` : ''}`;
    $('qualityRange').value = String(st.quality);
    $('qualityValue').textContent = String(st.quality);
    $('lockRatio').classList.toggle('active', st.lock);
    $('lockRatio').setAttribute('aria-pressed', 'true');
    $('percentInput').value = '100';
    syncDimInputs(false);
    syncFormatUi();
    setUnit('pixel');
    if (st.result) {
      renderSaved();
      await setPreviewMode('effect');
    } else {
      await setPreviewMode('original');
    }
  }

  function bindEvents() {
    $('browseDir').addEventListener('click', async () => {
      try {
        const picked = await invoke('pick_folder', { current: $('dirInput').value.trim() });
        if (picked) { st.dir = picked; $('dirInput').value = picked; showFormError(''); }
      } catch (e) { showFormError('选择文件夹失败：' + errMsg(e)); }
    });
    $('dirInput').addEventListener('input', (e) => { st.dir = e.target.value; showFormError(''); });
    $('dirPictures').addEventListener('click', () => { st.dir = st.defaultDir; $('dirInput').value = st.dir; showFormError(''); });
    $('dirDesktop').addEventListener('click', () => { st.dir = st.desktopDir; $('dirInput').value = st.dir; showFormError(''); });
    $('fileName').addEventListener('input', () => showFormError(''));

    $('formatSelect').addEventListener('change', (e) => {
      st.format = ['png', 'jpeg', 'webp'].includes(e.target.value) ? e.target.value : 'png';
      syncFormatUi();
    });
    $('qualityRange').addEventListener('input', (e) => {
      st.quality = clamp(intOr(e.target.value, 90), 20, 100);
      $('qualityValue').textContent = String(st.quality);
      scheduleEstimate();
    });

    $('modeOriginal').addEventListener('click', () => setPreviewMode('original'));
    $('modeEffect').addEventListener('click', () => setPreviewMode('effect'));

    $('unitPixel').addEventListener('click', () => setUnit('pixel'));
    $('unitPercent').addEventListener('click', () => setUnit('percent'));
    $('widthInput').addEventListener('input', (e) => setWidth(e.target.value, true));
    $('heightInput').addEventListener('input', (e) => setHeight(e.target.value, true));
    $('widthInput').addEventListener('change', (e) => setWidth(e.target.value, false));
    $('heightInput').addEventListener('change', (e) => setHeight(e.target.value, false));
    $('percentInput').addEventListener('input', (e) => {
      if (String(e.target.value).trim() === '') return;
      applyPercent(e.target.value);
    });
    $('percentInput').addEventListener('change', (e) => applyPercent(e.target.value));
    $('lockRatio').addEventListener('click', () => {
      st.lock = !st.lock;
      $('lockRatio').classList.toggle('active', st.lock);
      $('lockRatio').setAttribute('aria-pressed', st.lock ? 'true' : 'false');
      $('lockRatio').title = st.lock ? '宽高比已锁定' : '宽高比已解锁';
    });
    $('resetSize').addEventListener('click', resetSize);
    $('resetPercent').addEventListener('click', resetSize);
    $('sizePreset').addEventListener('change', (e) => {
      if (!e.target.value) return;
      applyPercent(e.target.value);
      $('sizePreset').value = '';
    });

    $('saveBtn').addEventListener('click', () => doSave(false));
    $('systemDialogBtn').addEventListener('click', doSystemSave);
    $('cancelBtn').addEventListener('click', () => invoke('save_workbench_done').catch(() => {}));

    $('overwriteCancel').addEventListener('click', () => closeOverwrite(false));
    $('overwriteConfirm').addEventListener('click', () => closeOverwrite(true));
    $('overwriteModal').addEventListener('mousedown', (e) => { if (e.target === $('overwriteModal')) closeOverwrite(false); });

    $('openFolderBtn').addEventListener('click', async () => {
      try { await invoke('save_workbench_open_folder'); setActionToast('已打开所在文件夹'); }
      catch (e) { setActionToast('打开失败：' + errMsg(e)); }
    });
    $('copyFileBtn').addEventListener('click', async () => {
      try { await invoke('save_workbench_copy_file'); setActionToast('已复制图像：可直接粘贴图像，也可在文件夹粘贴为文件'); }
      catch (e) { setActionToast('复制失败：' + errMsg(e)); }
    });
    $('copyPathBtn').addEventListener('click', async () => {
      try { await invoke('save_workbench_copy_path'); setActionToast('已复制文件路径'); }
      catch (e) { setActionToast('复制失败：' + errMsg(e)); }
    });
    $('showResultCheck').addEventListener('change', async (e) => {
      const next = !!e.target.checked;
      try {
        st.showResult = await invoke('save_workbench_set_show_result', { enabled: next });
      } catch (err) {
        e.target.checked = !next;
        setActionToast('设置保存失败：' + errMsg(err));
      }
    });
    $('doneBtn').addEventListener('click', () => invoke('save_workbench_done').catch(() => {}));

    window.addEventListener('keydown', (e) => {
      const modalOpen = !$('overwriteModal').classList.contains('hidden');
      if (e.key === 'Escape') {
        e.preventDefault();
        if (modalOpen) closeOverwrite(false);
        else if (st.saving) return;
        else invoke('save_workbench_done').catch(() => {});
        return;
      }
      if (e.key === 'Enter' && !e.isComposing && !modalOpen) {
        if ($('app').dataset.view === 'saved') {
          if (e.target && e.target.tagName !== 'BUTTON' && e.target.tagName !== 'INPUT') { e.preventDefault(); $('doneBtn').click(); }
          return;
        }
        if (e.target && e.target.tagName === 'BUTTON') return;
        e.preventDefault();
        doSave(false);
      }
    });
    window.addEventListener('beforeunload', () => { if (st.previewUrl) URL.revokeObjectURL(st.previewUrl); });
    const listen = window.__TAURI__ && window.__TAURI__.event && window.__TAURI__.event.listen;
    if (listen) listen('save-workbench-reset', () => window.location.reload()).catch(() => {});
  }

  bindEvents();
  bindState().catch((e) => {
    $('previewLoading').classList.add('hidden');
    $('previewError').textContent = '无法加载保存会话：' + errMsg(e);
    $('previewError').classList.remove('hidden');
    showFormError('无法加载保存会话：' + errMsg(e));
  });
})();
