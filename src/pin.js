/* SnapCard 贴图窗口：拖动移动、滚轮缩放、Ctrl+滚轮调透明度、右键菜单、双击关闭。 */
(() => {
  'use strict';

  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const logPin = (m) => invoke('frontend_log', { message: 'pin ' + m }).catch(() => {});
  const id = Number(new URLSearchParams(location.search).get('id') || 0);
  window.addEventListener('error', (e) => logPin(`error: ${e.message}`));
  window.addEventListener('unhandledrejection', (e) => logPin(`rejection: ${e.reason}`));

  const $ = (s) => document.getElementById(s);
  const wrap = $('wrap');
  const img = $('img');
  const placeholder = $('placeholder');
  const menu = $('menu');
  const tip = $('tip');

  const clamp = (v, a, b) => Math.min(Math.max(v, a), Math.max(a, b));
  const errMsg = (e) => (typeof e === 'string' ? e : (e && e.message) || String(e));

  let zoom = 1;
  let opacity = 1;
  let initialLogicalW = 0;
  let initialLogicalH = 0;
  let tipTimer = 0;
  const DEFAULT_PIN_SHORTCUTS = { 'pin.copy': 'Ctrl+C', 'pin.save': 'Ctrl+S' };
  let pinShortcuts = { ...DEFAULT_PIN_SHORTCUTS };

  function applyPinSettings(s) {
    if (!s || typeof s !== 'object') return;
    pinShortcuts = { ...DEFAULT_PIN_SHORTCUTS, ...((s.shortcuts) || {}) };
  }

  const PIN_KEY_BY_CODE = {
    Enter: 'Enter', NumpadEnter: 'Enter', Space: 'Space', Tab: 'Tab', Backspace: 'Backspace',
    Delete: 'Delete', Insert: 'Insert', Home: 'Home', End: 'End', PageUp: 'PageUp', PageDown: 'PageDown',
    Minus: 'Minus', Equal: 'Equal', BracketLeft: 'BracketLeft', BracketRight: 'BracketRight',
    Backslash: 'Backslash', Semicolon: 'Semicolon', Quote: 'Quote', Comma: 'Comma', Period: 'Period',
    Slash: 'Slash', Backquote: 'Backquote',
  };

  function pinComboFromEvent(e) {
    let key = '';
    const code = e.code || '';
    if (/^Key[A-Z]$/.test(code)) key = code.slice(3);
    else if (/^Digit[0-9]$/.test(code)) key = code.slice(5);
    else if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) key = code;
    else if (PIN_KEY_BY_CODE[code]) key = PIN_KEY_BY_CODE[code];
    else if (e.key === ' ' || e.key === 'Spacebar') key = 'Space';
    else if (e.key && e.key.length === 1 && /[A-Z0-9]/i.test(e.key)) key = e.key.toUpperCase();
    if (!key) return '';
    const mods = [];
    if (e.ctrlKey || e.metaKey) mods.push('Ctrl');
    if (e.altKey) mods.push('Alt');
    if (e.shiftKey) mods.push('Shift');
    return mods.concat(key).join('+');
  }

  function showTip(msg, ms = 1200) {
    tip.textContent = msg;
    tip.classList.remove('hidden');
    clearTimeout(tipTimer);
    tipTimer = setTimeout(() => tip.classList.add('hidden'), ms);
  }

  function hideMenu() {
    menu.classList.add('hidden');
  }

  function openMenu(x, y) {
    menu.style.left = '0px';
    menu.style.top = '0px';
    menu.classList.remove('hidden');
    const mw = menu.offsetWidth || 140;
    const mh = menu.offsetHeight || 150;
    menu.style.left = `${Math.round(clamp(x, 4, Math.max(4, window.innerWidth - mw - 4)))}px`;
    menu.style.top = `${Math.round(clamp(y, 4, Math.max(4, window.innerHeight - mh - 4)))}px`;
  }

  async function copyPin() {
    try {
      await invoke('copy_pin', { id });
      showTip('已复制到剪贴板');
    } catch (e) {
      showTip('复制失败：' + errMsg(e), 2400);
    }
  }

  async function savePin() {
    try {
      const saved = await invoke('save_pin', { id });
      if (saved) showTip('已保存');
    } catch (e) {
      showTip('保存失败：' + errMsg(e), 2600);
    }
  }

  async function closePin() {
    try {
      await invoke('close_pin', { id });
    } catch (e) {
      console.error('close_pin failed', e);
    }
  }

  (async () => {
    try {
      const buf = await invoke('get_pin', { id });
      const arr = buf instanceof ArrayBuffer ? buf : new Uint8Array(buf).buffer;
      const url = URL.createObjectURL(new Blob([arr], { type: 'image/png' }));
      img.addEventListener('load', () => {
        placeholder.classList.add('hidden');
        initialLogicalW = window.innerWidth;
        initialLogicalH = window.innerHeight;
      }, { once: true });
      img.addEventListener('error', () => {
        placeholder.textContent = '贴图加载失败';
        logPin('img element error');
      }, { once: true });
      img.src = url;
    } catch (e) {
      console.error('get_pin failed', e);
      placeholder.textContent = '贴图加载失败';
      logPin(`get_pin failed: ${errMsg(e)}`);
    }
  })();

  wrap.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    openMenu(e.clientX, e.clientY);
  });

  // 左键点在菜单外 → 关闭菜单（捕获阶段，早于拖拽逻辑）
  window.addEventListener('mousedown', (e) => {
    if (!menu.classList.contains('hidden') && !(e.target && e.target.closest && e.target.closest('#menu'))) {
      hideMenu();
    }
  }, true);

  menu.addEventListener('mousedown', (e) => e.stopPropagation());
  menu.addEventListener('click', (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    const act = b.dataset.act;
    hideMenu();
    if (act === 'copy') copyPin();
    else if (act === 'save') savePin();
    else if (act === 'reset') {
      zoom = 1;
      const w = initialLogicalW || 320;
      const h = initialLogicalH || 240;
      invoke('pin_set_size', { id, logicalWidth: w, logicalHeight: h }).catch(() => {});
      showTip('已重置为 100%');
    } else if (act === 'close') closePin();
  });

  wrap.addEventListener('dblclick', (e) => {
    if (e.target && e.target.closest && e.target.closest('#menu')) return;
    closePin();
  });

  // 滚轮：缩放；Ctrl+滚轮：透明度。
  window.addEventListener('wheel', (e) => {
    e.preventDefault();
    if (e.ctrlKey) {
      opacity = clamp(opacity - Math.sign(e.deltaY) * 0.08, 0.2, 1);
      img.style.opacity = String(opacity);
      showTip(`不透明度 ${Math.round(opacity * 100)}%`);
      return;
    }
    const factor = e.deltaY < 0 ? 1.1 : 1 / 1.1;
    zoom = clamp(zoom * factor, 0.1, 8);
    const nw = Math.max(24, window.innerWidth * factor);
    const nh = Math.max(24, window.innerHeight * factor);
    invoke('pin_set_size', { id, logicalWidth: nw, logicalHeight: nh }).catch(() => {});
    showTip(`缩放 ${Math.round(zoom * 100)}%`);
  }, { passive: false });

  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (!menu.classList.contains('hidden')) hideMenu();
      else showTip('右键菜单可关闭贴图 · 双击直接关闭');
      return;
    }
    const combo = pinComboFromEvent(e);
    if (combo && combo === pinShortcuts['pin.copy']) {
      e.preventDefault();
      copyPin();
    } else if (combo && combo === pinShortcuts['pin.save']) {
      e.preventDefault();
      savePin();
    }
  });

  invoke('get_settings').then(applyPinSettings).catch(() => {});
  listen('settings-changed', (event) => applyPinSettings(event && event.payload)).catch(() => {});
})();
