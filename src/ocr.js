/* SnapCard OCR 结果窗口：可编辑原文、选词/全部复制、重新识别、原文/译文对照。 */
(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const $ = (id) => document.getElementById(id);
  const TARGETS = { 'zh-CN': '简体中文', 'zh-TW': '繁體中文', en: 'English', ja: '日本語', ko: '한국어' };
  let state = null;
  let busy = false;
  let editTimer = 0;
  let toastTimer = 0;

  const errMsg = (e) => (typeof e === 'string' ? e : (e && e.message) || String(e));
  const charCount = (s) => Array.from(String(s || '')).filter((c) => !/\s/.test(c)).length;

  function flash(msg, error = false) {
    const el = $('ocrToast');
    el.textContent = msg;
    el.classList.toggle('err', error);
    el.classList.add('show');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove('show'), error ? 3600 : 1900);
  }

  function updateMeta() {
    const src = $('sourceText').value;
    $('sourceMeta').textContent = `${src.length} 字符 · ${charCount(src)} 有效字`;
  }

  function updateControls() {
    $('reocrBtn').disabled = busy;
    $('translateBtn').disabled = busy;
    $('targetSelect').disabled = busy;
    $('translateLabel').textContent = busy ? '处理中…' : (state && state.translated ? '重新翻译' : '翻译');
  }

  function render(s) {
    state = s || {};
    const src = $('sourceText');
    const tgt = $('targetText');
    const text = state.text || '';
    if (document.activeElement !== src || !editTimer) src.value = text;
    tgt.value = state.translated || '';
    const targetValue = TARGETS[state.targetLang] ? state.targetLang : 'zh-CN';
    $('targetSelect').value = targetValue;
    updateMeta();
    if (state.translated) {
      const lang = TARGETS[state.translatedLang] || state.translatedLang || '';
      tgt.placeholder = '';
      $('targetMeta').textContent = `${lang ? lang + ' · ' : ''}${state.translated.length} 字符`;
    } else {
      $('targetMeta').textContent = '尚未翻译';
      if (state.translationError) {
        tgt.placeholder = `上次翻译失败：${state.translationError}\n\n请检查网络或稍后重试；原文仍可编辑与复制。`;
      } else if (state.error) {
        tgt.placeholder = 'OCR 未能完成，暂时没有可翻译的文本。\n可在原文框中手动输入文字后翻译，或点击「重新识别」。';
      } else {
        tgt.placeholder = '点击右上角「翻译」，译文会显示在这里，与左侧原文并排对照。';
      }
    }
    const banner = $('errorBanner');
    if (state.error) {
      $('errorText').textContent = `${state.ocrEngine || 'PP-OCRv6'}：${state.error}　可点击「重新识别」重试；OCR 模型与推理库随 SnapCard 分发，不依赖系统语言包。`;
      banner.hidden = false;
    } else {
      banner.hidden = true;
    }
    const info = $('statusInfo');
    if (state.translationError) {
      info.textContent = `翻译失败：${state.translationError}`;
      info.classList.add('err');
    } else if (state.translated) {
      const from = TARGETS[state.sourceLang] || state.sourceLang || '自动检测';
      const to = TARGETS[state.translatedLang] || state.translatedLang || targetValue;
      info.textContent = `译文已生成：${from} → ${to} · ${state.provider || 'MyMemory 免费在线翻译'}`;
      info.classList.remove('err');
    } else {
      info.textContent = `识别引擎：${state.ocrEngine || 'PP-OCRv6 small ONNX（本机离线）'} · 翻译服务：${state.provider || 'MyMemory 免费在线翻译'}（仅在点击翻译时联网）`;
      info.classList.remove('err');
    }
    updateControls();
  }

  async function refresh() {
    try {
      render(await invoke('get_ocr_state'));
      if (!busy) $('ocrToast').classList.remove('show');
    } catch (e) {
      $('statusInfo').textContent = '读取 OCR 状态失败：' + errMsg(e);
      $('statusInfo').classList.add('err');
    }
  }

  async function saveEditedText(text) {
    try {
      const s = await invoke('update_ocr_text', { text });
      state = s;
      $('targetText').value = s.translated || '';
      $('targetMeta').textContent = s.translated ? `${s.translated.length} 字符` : '尚未翻译';
      $('translateLabel').textContent = '翻译';
    } catch (e) {
      flash('保存编辑文本失败：' + errMsg(e), true);
    }
  }

  function onSourceInput() {
    clearTimeout(editTimer);
    updateMeta();
    $('statusInfo').classList.remove('err');
    $('statusInfo').textContent = '原文已修改：翻译时会使用修改后的文本，旧译文已失效。';
    const value = $('sourceText').value;
    editTimer = setTimeout(async () => {
      editTimer = 0;
      await saveEditedText(value);
      if (state && !state.translated) {
        $('targetText').value = '';
        $('targetMeta').textContent = '尚未翻译';
        $('translateLabel').textContent = '翻译';
      }
    }, 320);
  }

  async function reRecognize() {
    if (busy) return;
    clearTimeout(editTimer);
    editTimer = 0;
    busy = true;
    updateControls();
    $('statusInfo').classList.remove('err');
    $('statusInfo').textContent = '正在重新识别…（PP-OCRv6 small 本机离线推理）';
    try {
      const s = await invoke('ocr_recognize_again');
      busy = false;
      render(s);
      if (s.error) flash('重新识别失败：' + s.error, true);
      else if (!s.text) flash('未识别到文字：可放大选区后重试，或直接在原文框输入', true);
      else flash(`重新识别完成：${charCount(s.text)} 个有效字`);
    } catch (e) {
      busy = false;
      updateControls();
      flash('重新识别失败：' + errMsg(e), true);
      $('statusInfo').textContent = '重新识别失败：' + errMsg(e);
      $('statusInfo').classList.add('err');
    }
  }

  async function translate() {
    if (busy) return;
    clearTimeout(editTimer);
    editTimer = 0;
    busy = true;
    updateControls();
    const tgt = $('targetText');
    $('statusInfo').classList.remove('err');
    $('statusInfo').textContent = '正在请求翻译（MyMemory 免费在线接口，需要联网）…';
    tgt.value = '';
    tgt.placeholder = '正在翻译，请稍候…';
    $('targetMeta').textContent = '翻译中…';
    try {
      const s = await invoke('translate_ocr', { text: $('sourceText').value, target: $('targetSelect').value });
      busy = false;
      render(s);
      flash('翻译完成');
    } catch (e) {
      busy = false;
      const msg = errMsg(e).replace(/^翻译失败：/, '');
      try {
        const s = await invoke('get_ocr_state');
        state = s;
        render(s);
      } catch (_) { /* ignore */ }
      updateControls();
      $('statusInfo').textContent = '翻译失败：' + msg;
      $('statusInfo').classList.add('err');
      tgt.placeholder = `翻译失败：${msg}\n\n请检查网络后点「重新翻译」；原文仍可复制或继续编辑。`;
      flash('翻译失败：' + msg, true);
    }
  }

  async function persistTarget() {
    const value = $('targetSelect').value;
    if (state) state.targetLang = value;
    try {
      const settings = await invoke('get_settings');
      if (settings.translateTarget !== value) {
        await invoke('update_settings', { settings: { ...settings, translateTarget: value } });
      }
      flash(`翻译目标已设为 ${TARGETS[value] || value}`);
    } catch (e) {
      flash('保存翻译目标失败：' + errMsg(e), true);
    }
  }

  async function copyPane(pane, mode) {
    const ta = pane === 'target' ? $('targetText') : $('sourceText');
    let text = ta.value;
    let label = '';
    if (mode === 'selection') {
      const sel = text.slice(ta.selectionStart, ta.selectionEnd);
      if (!sel.trim()) {
        flash(`请先在${pane === 'target' ? '译文' : '原文'}框中拖选文字，再点「复制所选」`, true);
        return;
      }
      text = sel;
      label = pane === 'target' ? '译文所选' : '原文所选';
    } else {
      if (!text.trim()) {
        flash(`${pane === 'target' ? '译文' : '原文'}为空，没有可复制的内容`, true);
        return;
      }
      label = pane === 'target' ? '全部译文' : '全部原文';
    }
    try {
      await invoke('copy_text', { text });
      flash(`已复制${label}（${Array.from(text).length} 字符）`);
    } catch (e) {
      flash('复制失败：' + errMsg(e), true);
    }
  }

  async function closeWindow() {
    try { await invoke('close_ocr_result'); } catch (_) { try { window.close(); } catch (__) { /* ignore */ } }
  }

  function bind() {
    $('reocrBtn').addEventListener('click', reRecognize);
    $('translateBtn').addEventListener('click', translate);
    $('closeBtn').addEventListener('click', closeWindow);
    $('sourceText').addEventListener('input', onSourceInput);
    $('targetSelect').addEventListener('change', persistTarget);
    document.addEventListener('click', (e) => {
      const b = e.target.closest('.copy-btn');
      if (b) copyPane(b.dataset.pane, b.dataset.mode);
    });
    window.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') { e.preventDefault(); closeWindow(); return; }
      if (e.ctrlKey && e.key === 'Enter') {
        e.preventDefault();
        const pane = document.activeElement === $('targetText') ? 'target' : 'source';
        copyPane(pane, 'all');
      }
    });
  }

  async function init() {
    bind();
    try {
      await listen('ocr-state-changed', () => refresh());
    } catch (e) { console.error(e); }
    await refresh();
  }

  init();
})();
