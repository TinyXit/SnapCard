/* SnapCard 历史记录窗口：缩略图列表、预览、复制/另存/贴图/重新标注/删除。 */
(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const $ = (id) => document.getElementById(id);
  const errMsg = (e) => (typeof e === 'string' ? e : (e && e.message) || String(e));
  let items = [];
  let settings = { historyEnabled: true, historyLimit: 30, historyDir: '' };
  let selectedId = '';
  let thumbUrls = new Map();
  let previewUrl = '';
  let previewToken = 0;
  let actionBusy = false;
  let toastTimer = 0;

  function flash(msg, error = false) {
    const el = $('toast');
    el.textContent = msg;
    el.classList.toggle('err', error);
    el.classList.add('show');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove('show'), error ? 3600 : 2000);
  }

  function fmtTime(ms) {
    const d = new Date(ms);
    const p = (n) => String(n).padStart(2, '0');
    const today = new Date();
    const sameDay = d.getFullYear() === today.getFullYear() && d.getMonth() === today.getMonth() && d.getDate() === today.getDate();
    const date = sameDay ? '今天' : `${d.getMonth() + 1}月${d.getDate()}日`;
    return `${date} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
  }

  function fullTime(ms) {
    const d = new Date(ms);
    const p = (n) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
  }

  function revokeAllThumbs() {
    for (const url of thumbUrls.values()) { try { URL.revokeObjectURL(url); } catch (_) {} }
    thumbUrls = new Map();
  }

  function setPreview(src) {
    if (previewUrl && previewUrl !== src) {
      try { URL.revokeObjectURL(previewUrl); } catch (_) {}
    }
    previewUrl = src;
  }

  function selected() {
    return items.find((it) => it.id === selectedId) || null;
  }

  function updateButtons() {
    const has = !!selected();
    for (const id of ['copyBtn', 'saveBtn', 'pinBtn', 'reannotateBtn', 'deleteBtn']) $(id).disabled = !has || actionBusy;
    $('clearBtn').disabled = !items.length || actionBusy;
    $('refreshBtn').disabled = actionBusy;
  }

  function renderHeader() {
    const enabled = settings.historyEnabled !== false;
    $('policyPill').textContent = `最多保留 ${settings.historyLimit || 30} 张`;
    $('policyPill').className = 'pill ' + (enabled ? 'soft' : 'warn');
    $('countPill').innerHTML = `<i></i>${items.length} 张`;
    $('countPill').className = 'pill ' + (enabled ? '' : 'warn');
    const dir = String(settings.historyDir || '').trim();
    $('dirHint').textContent = dir || '默认历史目录';
    $('dirHint').title = dir || '默认历史目录';
    $('storageNote').textContent = enabled ? '截图历史只保存在本机' : '历史记录已关闭，不写入新截图';
  }

  function renderEmpty() {
    const enabled = settings.historyEnabled !== false;
    $('emptyState').hidden = false;
    $('previewImg').hidden = true;
    $('previewLoading').hidden = true;
    if (!items.length) {
      if (!enabled) {
        $('emptyTitle').textContent = '历史记录已关闭';
        $('emptyDesc').textContent = '可在设置 → 历史记录中开启「保存截图历史」。已有的历史文件没有被删除。';
      } else {
        $('emptyTitle').textContent = '还没有历史截图';
        $('emptyDesc').textContent = `按 ${settings.hotkey || 'F1'} 截图后，复制、另存或贴图时会自动保留在这里，最多 ${settings.historyLimit || 30} 张。`;
      }
    } else if (!selected()) {
      $('emptyTitle').textContent = '选择左侧一张截图';
      $('emptyDesc').textContent = '可用上下方向键切换，Enter 或按钮可复制、另存、贴图或重新标注。';
    } else {
      $('emptyTitle').textContent = '正在加载预览…';
      $('emptyDesc').textContent = '';
    }
  }

  function renderList() {
    const list = $('historyList');
    revokeAllThumbs();
    list.innerHTML = '';
    if (!items.length) {
      const div = document.createElement('div');
      div.className = 'list-empty';
      div.textContent = settings.historyEnabled === false ? '历史记录已关闭。\n右上方仍保留之前已保存的文件。' : '暂无历史截图。\n截图后复制 / 另存 / 贴图即自动记录。';
      div.style.whiteSpace = 'pre-line';
      list.appendChild(div);
      return;
    }
    for (const it of items) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'item' + (it.id === selectedId ? ' active' : '');
      btn.dataset.id = it.id;
      btn.setAttribute('role', 'option');
      btn.setAttribute('aria-selected', it.id === selectedId ? 'true' : 'false');
      btn.title = `${fullTime(it.createdAt)} · ${it.width} × ${it.height}`;
      const thumb = document.createElement('span');
      thumb.className = 'item-thumb';
      const img = document.createElement('img');
      img.alt = '';
      img.draggable = false;
      thumb.appendChild(img);
      const info = document.createElement('span');
      info.className = 'item-info';
      const t1 = document.createElement('div'); t1.className = 'item-date'; t1.textContent = fmtTime(it.createdAt);
      const t2 = document.createElement('div'); t2.className = 'item-meta'; t2.textContent = `${it.width} × ${it.height}`;
      const t3 = document.createElement('div'); t3.className = 'item-sub'; t3.textContent = 'PNG 截图';
      info.append(t1, t2, t3);
      btn.append(thumb, info);
      list.appendChild(btn);
      // 缩略图逐张异步加载；列表已渲染，不阻塞预览切换。
      thumbUrls.set(it.id, '');
      invoke('get_history_image', { id: it.id, thumb: true }).then((buf) => {
        if (!thumbUrls.has(it.id)) return;
        const bytes = buf instanceof ArrayBuffer ? buf : new Uint8Array(buf).buffer;
        const url = URL.createObjectURL(new Blob([bytes], { type: 'image/png' }));
        thumbUrls.set(it.id, url);
        img.src = url;
      }).catch(() => {
        const ph = document.createElement('span'); ph.className = 'noimg'; ph.textContent = '无缩略图';
        thumb.replaceChildren(ph);
      });
    }
  }

  async function renderPreview() {
    const it = selected();
    const token = ++previewToken;
    setPreview('');
    $('previewImg').hidden = true;
    $('previewImg').removeAttribute('src');
    $('stageTitle').textContent = it ? fullTime(it.createdAt) : '选择一张历史截图';
    $('stageDims').textContent = it ? `${it.width} × ${it.height} px` : '';
      $('stageNote').textContent = it ? `保存在 ${settings.historyDir || '默认历史目录'}` : '';
    updateButtons();
    if (!it) { $('previewLoading').hidden = true; renderEmpty(); return; }
    $('emptyState').hidden = true;
    $('previewLoading').hidden = false;
    try {
      const buf = await invoke('get_history_image', { id: it.id, thumb: false });
      if (token !== previewToken) return;
      const bytes = buf instanceof ArrayBuffer ? buf : new Uint8Array(buf).buffer;
      const url = URL.createObjectURL(new Blob([bytes], { type: 'image/png' }));
      setPreview(url);
      $('previewLoading').hidden = true;
      $('previewImg').src = url;
      $('previewImg').hidden = false;
    } catch (e) {
      if (token !== previewToken) return;
      $('previewLoading').hidden = true;
      $('emptyState').hidden = false;
      $('emptyTitle').textContent = '无法读取该历史文件';
      $('emptyDesc').textContent = errMsg(e);
      flash('读取历史图片失败：' + errMsg(e), true);
    }
  }

  async function refresh() {
    try {
      settings = await invoke('get_settings');
      const next = await invoke('list_history');
      items = Array.isArray(next) ? next : [];
      if (!items.some((it) => it.id === selectedId)) selectedId = items.length ? items[0].id : '';
      renderHeader();
      renderList();
      await renderPreview();
    } catch (e) {
      flash('加载历史记录失败：' + errMsg(e), true);
    }
  }

  function select(id, scroll = true) {
    if (id === selectedId) return;
    selectedId = id;
    for (const el of document.querySelectorAll('.item')) {
      const on = el.dataset.id === id;
      el.classList.toggle('active', on);
      el.setAttribute('aria-selected', on ? 'true' : 'false');
      if (on && scroll) el.scrollIntoView({ block: 'nearest' });
    }
    renderPreview();
  }

  async function withBusy(fn) {
    if (actionBusy) return;
    actionBusy = true;
    updateButtons();
    try { await fn(); } finally { actionBusy = false; updateButtons(); }
  }

  async function copySelected() {
    const it = selected();
    if (!it) return;
    await withBusy(async () => {
      try { await invoke('copy_history_item', { id: it.id }); flash(`已复制图片到剪贴板（${it.width} × ${it.height}）`); }
      catch (e) { flash('复制失败：' + errMsg(e), true); }
    });
  }

  async function saveSelected() {
    const it = selected();
    if (!it) return;
    await withBusy(async () => {
      try {
        const saved = await invoke('save_history_item', { id: it.id });
        if (saved) flash('已另存为 PNG');
      } catch (e) { flash('另存失败：' + errMsg(e), true); }
    });
  }

  async function pinSelected() {
    const it = selected();
    if (!it) return;
    await withBusy(async () => {
      try { const id = await invoke('pin_history_item', { id: it.id }); flash(`已置顶为贴图 #${id}`); }
      catch (e) { flash('置顶贴图失败：' + errMsg(e), true); }
    });
  }

  async function reannotateSelected() {
    const it = selected();
    if (!it) return;
    await withBusy(async () => {
      try { await invoke('reannotate_history', { id: it.id }); }
      catch (e) { flash('重新标注失败：' + errMsg(e), true); }
    });
  }

  async function deleteSelected() {
    const it = selected();
    if (!it) return;
    if (!window.confirm(`删除 ${fullTime(it.createdAt)} 的历史截图？\n对应 PNG 与缩略图会从历史目录移除，无法恢复。`)) return;
    await withBusy(async () => {
      try {
        await invoke('delete_history_item', { id: it.id });
        await refresh();
        flash('已删除这张历史截图');
      } catch (e) { flash('删除失败：' + errMsg(e), true); }
    });
  }

  async function clearAll() {
    if (!items.length) return;
    if (!window.confirm(`清空全部 ${items.length} 张历史截图？\n只删除历史目录中 SnapCard 记录的图片与缩略图，不影响其它文件。`)) return;
    await withBusy(async () => {
      try {
        const n = await invoke('clear_history');
        await refresh();
        flash(`已清空 ${n} 张历史截图`);
      } catch (e) { flash('清空失败：' + errMsg(e), true); }
    });
  }

  function bind() {
    $('historyList').addEventListener('click', (e) => {
      const item = e.target.closest('.item');
      if (item) select(item.dataset.id);
    });
    $('refreshBtn').addEventListener('click', refresh);
    $('openDirBtn').addEventListener('click', async () => {
      try { await invoke('open_history_dir'); } catch (e) { flash('打开历史目录失败：' + errMsg(e), true); }
    });
    $('clearBtn').addEventListener('click', clearAll);
    $('copyBtn').addEventListener('click', copySelected);
    $('saveBtn').addEventListener('click', saveSelected);
    $('pinBtn').addEventListener('click', pinSelected);
    $('reannotateBtn').addEventListener('click', reannotateSelected);
    $('deleteBtn').addEventListener('click', deleteSelected);
    const close = async () => { try { await invoke('close_history_window'); } catch (_) { try { window.close(); } catch (__) {} } };
    $('closeBtn').addEventListener('click', close);
    window.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') { e.preventDefault(); close(); return; }
      if (e.ctrlKey && (e.key === 'c' || e.key === 'C')) { e.preventDefault(); copySelected(); return; }
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        if (!items.length) return;
        e.preventDefault();
        const i = Math.max(0, items.findIndex((it) => it.id === selectedId));
        const next = e.key === 'ArrowDown' ? Math.min(items.length - 1, i + 1) : Math.max(0, i - 1);
        select(items[next].id);
        return;
      }
      if (e.key === 'Delete' && selected()) { e.preventDefault(); deleteSelected(); }
    });
  }

  async function init() {
    bind();
    try { await listen('history-refresh', () => refresh()); } catch (e) { console.error(e); }
    await refresh();
  }
  init();
})();
