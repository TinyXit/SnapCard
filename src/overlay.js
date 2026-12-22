/* SnapCard 覆盖层：冻结帧显示、框选/窗口高亮、放大镜取色、标注、导出。
 * 所有几何量（选区、标注、线宽）一律使用显示器的物理像素；
 * 画布 CSS 尺寸为逻辑像素，DOM 覆盖物位置 = 物理 px / uiScale。
 */
(() => {
  'use strict';

  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  const MONITOR = Number(new URLSearchParams(location.search).get('m') || 0);

  const $ = (id) => document.getElementById(id);
  const stage = $('stage');
  const bgCanvas = $('bg');
  const maskCanvas = $('mask');
  const annoCanvas = $('anno');
  const toolbar = $('toolbar');
  const sizeLabel = $('size-label');
  const winTip = $('win-tip');
  const hints = $('hints');
  const sideRail = $('side-rail');
  const popover = $('popover');
  const magnifier = $('magnifier');
  const magCanvas = $('mag-canvas');
  const magInfo = $('mag-info');
  const emptyHint = $('empty-hint');
  const textInput = $('text-input');
  const toastEl = $('toast');
  const loadingEl = $('loading');

  const bgCtx = bgCanvas.getContext('2d', { willReadFrequently: true });
  const maskCtx = maskCanvas.getContext('2d');
  const annoCtx = annoCanvas.getContext('2d');
  const magCtx = magCanvas.getContext('2d');
  const tmpCanvas = document.createElement('canvas');
  const tmpCtx = tmpCanvas.getContext('2d', { willReadFrequently: true });

  // ───────────── 常量与状态 ─────────────

  const COLORS = ['#FF3B30', '#FFCC00', '#34C759', '#0A84FF', '#FFFFFF', '#111111'];
  const WIDTHS = [3, 6, 10]; // CSS px（保存时按 uiScale 换算为物理 px）
  const HANDLES = ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w'];
  const FONT_STACK = '"Microsoft YaHei UI", "Microsoft YaHei", "Segoe UI", sans-serif';
  const MAG_N = 11;           // 放大镜采样 11×11 物理像素（PixPin 风紧凑网格）
  const MAG_CELL = 10;        // 每格 10 px（画布内部 110×110）

  let frameW = 0;
  let frameH = 0;
  let uiScale = 1;            // 物理 px / CSS px
  let monX = 0;               // 当前显示器左上角的全局物理坐标
  let monY = 0;

  let sel = null;             // {x,y,w,h} 物理坐标
  let editBounds = null;      // 历史图片重新标注：原图在本帧中的物理范围 {x,y,width,height}
  let ops = [];               // 已提交标注操作
  let redoStack = [];
  let tool = null;            // rect/ellipse/arrow/pen/marker/text/mosaic/blur/step/null
  let color = COLORS[0];
  let widthIdx = 1;
  let textSize = 22;          // 文字字号（CSS px，按 uiScale 换算成物理 px）
  let colorFmt = 0;           // 取色器格式：0 rgb / 1 hex / 2 hsl
  let lastColorCopy = '';     // 最近一次取样的颜色文本（C 复制）
  let hintsVisible = true;
  let hintsTimer = 0;
  let toolbarDrag = null;     // 拖动工具栏手柄时的状态
  let toolbarOffset = { dx: 0, dy: 0 };
  let popoverOpenFor = null;  // 当前浮层对应的按钮
  let historyRecorded = false;
  const DEFAULT_SHORTCUTS = {
    copy: 'Enter', save: 'Ctrl+S', pin: 'Ctrl+T', ocr: 'O', hints: 'H', full: 'Ctrl+A',
    scan: 'Q',
    pickColor: 'C', cycleColor: 'Shift+C', undo: 'Ctrl+Z', redo: 'Ctrl+Y',
    'tool.rect': 'R', 'tool.ellipse': 'E', 'tool.arrow': 'A', 'tool.line': 'L', 'tool.pen': 'P',
    'tool.marker': 'M', 'tool.text': 'T', 'tool.step': 'N', 'tool.mosaic': 'B', 'tool.blur': 'U',
    'tool.eraser': 'X',
  };
  const TOOL_BY_ACTION = {
    'tool.rect': 'rect', 'tool.ellipse': 'ellipse', 'tool.arrow': 'arrow', 'tool.line': 'line',
    'tool.pen': 'pen', 'tool.marker': 'marker', 'tool.text': 'text', 'tool.step': 'step',
    'tool.mosaic': 'mosaic', 'tool.blur': 'blur', 'tool.eraser': 'eraser',
  };
  let appSettings = {
    hotkey: 'F1', autoStart: false, defaultColor: '#FF3B30', defaultWidth: 1, textSize: 22,
    showMagnifier: true, showHints: true, colorFormat: 0, saveDir: '', autoSave: false, saveWorkbench: false, saveWorkbenchShowResult: true, copyAfterSave: true,
    historyEnabled: true, translateTarget: 'zh-CN',
    ocrMode: 'window', ocrFormat: 'text', imageFormat: 'png', imageQuality: 90, beautyEnabled: false,
    screenshotDelay: 0,
    shortcuts: { ...DEFAULT_SHORTCUTS },
  };

  /** 把持久化设置应用到当前截图会话（新截图开始时调用；设置页改动时也会即时推送）。 */
  function applySettings(s) {
    if (!s || typeof s !== 'object') return;
    appSettings = {
      ...appSettings,
      ...s,
      shortcuts: { ...DEFAULT_SHORTCUTS, ...((s && s.shortcuts) || {}) },
    };
    color = COLORS.includes(appSettings.defaultColor) ? appSettings.defaultColor : COLORS[0];
    widthIdx = clamp(Number(appSettings.defaultWidth) || 0, 0, WIDTHS.length - 1);
    const ts = Number(appSettings.textSize);
    textSize = TEXT_SIZES.includes(ts) ? ts : 22;
    colorFmt = clamp(Number(appSettings.colorFormat) || 0, 0, 2);
    hintsVisible = !!appSettings.showHints;
    if (!appSettings.showMagnifier) hideMagnifier();
    updateHintsVisibility();
    refreshToolActive();
    updateSideRail();
    renderHints();
    refreshShortcutLabels();
    updatePostTooltipTexts();
  }
  let draft = null;
  let mode = 'idle';          // idle | select | resize | draw
  let dragStart = null;
  let resizeHandle = null;
  let origSel = null;
  let hover = { x: 0, y: 0, valid: false };
  let busy = false;
  let textCtx = null;         // { x, y, size, color }
  let clickCandidate = null;  // 鼠标按下时高亮的窗口（单击可截整窗）
  let hoverWin = null;        // 本地物理坐标 { x,y,w,h,title }
  let hoverSeq = 0;
  let hoverTimer = 0;
  let lastHoverQueryAt = 0;
  let loadingNow = false;
  let presentScheduled = false;

  // ───────────── 小工具 ─────────────

  const clamp = (v, a, b) => Math.min(Math.max(v, a), Math.max(a, b));
  const selValid = () => !!(sel && sel.w >= 1 && sel.h >= 1);
  const pointInRect = (p, r) => !!r && p.x >= r.x && p.x <= r.x + r.w && p.y >= r.y && p.y <= r.y + r.h;
  const pointInSel = (p) => selValid() && pointInRect(p, sel);
  const errMsg = (e) => {
    if (typeof e === 'string') return e;
    if (e && typeof e.message === 'string') return e.message;
    try { return JSON.stringify(e); } catch (_) { return String(e); }
  };

  // ───────────── 可配置快捷键（由设置 → 快捷键写入 settings.shortcuts） ─────────────
  const KEY_BY_CODE = {
    Enter: 'Enter', NumpadEnter: 'Enter', Space: 'Space', Tab: 'Tab', Backspace: 'Backspace',
    Delete: 'Delete', Insert: 'Insert', Home: 'Home', End: 'End', PageUp: 'PageUp', PageDown: 'PageDown',
    Escape: 'Esc', PrintScreen: 'PrintScreen', Minus: 'Minus', Equal: 'Equal',
    BracketLeft: 'BracketLeft', BracketRight: 'BracketRight', Backslash: 'Backslash',
    Semicolon: 'Semicolon', Quote: 'Quote', Comma: 'Comma', Period: 'Period', Slash: 'Slash',
    Backquote: 'Backquote', ArrowUp: 'Up', ArrowDown: 'Down', ArrowLeft: 'Left', ArrowRight: 'Right',
  };
  // 某些 Windows 输入法、注入式键盘和远程桌面会给出 code=""，只填 key。
  // 特殊键必须独立回退，否则真实按 Enter 永远匹配不到默认的"复制并完成"。
  const KEY_BY_NAME = {
    ' ': 'Space', Spacebar: 'Space', Escape: 'Esc', Esc: 'Esc',
    Enter: 'Enter', Tab: 'Tab', Backspace: 'Backspace', Delete: 'Delete', Insert: 'Insert',
    Home: 'Home', End: 'End', PageUp: 'PageUp', PageDown: 'PageDown',
    ArrowUp: 'Up', ArrowDown: 'Down', ArrowLeft: 'Left', ArrowRight: 'Right', PrintScreen: 'PrintScreen',
    '-': 'Minus', '=': 'Equal', '[': 'BracketLeft', ']': 'BracketRight', '\\': 'Backslash',
    ';': 'Semicolon', "'": 'Quote', ',': 'Comma', '.': 'Period', '/': 'Slash', '`': 'Backquote',
  };

  function shortcutFor(action) {
    const sc = (appSettings && appSettings.shortcuts) || {};
    return sc[action] || DEFAULT_SHORTCUTS[action] || '';
  }

  function shortcutKeyFromEvent(e) {
    const code = e.code || '';
    if (/^Key[A-Z]$/.test(code)) return code.slice(3);
    if (/^Digit[0-9]$/.test(code)) return code.slice(5);
    if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
    if (KEY_BY_CODE[code]) return KEY_BY_CODE[code];
    const key = e.key || '';
    if (Object.prototype.hasOwnProperty.call(KEY_BY_NAME, key)) return KEY_BY_NAME[key];
    if (/^F\d+$/.test(key)) return key.toUpperCase();
    if (key.length === 1) {
      const up = key.toUpperCase();
      if (/[A-Z0-9]/.test(up)) return up;
    }
    return '';
  }

  function shortcutComboFromEvent(e) {
    const key = shortcutKeyFromEvent(e);
    if (!key) return '';
    const mods = [];
    if (e.ctrlKey || e.metaKey) mods.push('Ctrl');
    if (e.altKey) mods.push('Alt');
    if (e.shiftKey) mods.push('Shift');
    return mods.concat(key).join('+');
  }

  function captureActionFor(combo) {
    if (!combo) return '';
    const sc = (appSettings && appSettings.shortcuts) || {};
    for (const action of Object.keys(DEFAULT_SHORTCUTS)) {
      if ((sc[action] || DEFAULT_SHORTCUTS[action]) === combo) return action;
    }
    return '';
  }

  function escOverlay(s) {
    return String(s).replace(/[&<>"']/g, (ch) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[ch]));
  }

  function comboKbd(combo) {
    return String(combo || '').split('+').filter(Boolean).map((p) => `<kbd>${escOverlay(p)}</kbd>`).join('');
  }

  function actionKbd(action) {
    return comboKbd(shortcutFor(action));
  }

  // ───────────── 截图历史与直接导出 ─────────────
  async function recordHistory(png) {
    if (historyRecorded) return;
    if (appSettings.historyEnabled === false) { historyRecorded = true; return; }
    try {
      const item = await invoke('record_history', png);
      historyRecorded = true;
      if (item) console.info('history recorded', item.id);
    } catch (e) {
      // 历史是辅助能力：写入失败只记日志，不影响已经完成的复制 / 保存 / 贴图。
      console.error('history record failed', e);
      invoke('frontend_log', { message: 'history record failed: ' + errMsg(e) }).catch(() => {});
    }
  }

  async function rememberRegion() {
    if (!selValid()) return;
    try {
      await invoke('remember_region', {
        x: monX + Math.round(sel.x), y: monY + Math.round(sel.y),
        width: Math.max(1, Math.round(sel.w)), height: Math.max(1, Math.round(sel.h)),
      });
    } catch (e) { console.error('remember_region failed', e); }
  }

  /** 直接保存成图；开启「保存成功后同时复制图像」时，仅在文件真正写盘成功后复制最终输出位图。 */
  async function saveCaptureToDisk(png) {
    const copyAfter = appSettings.copyAfterSave !== false;
    if (appSettings.saveWorkbench) {
      await invoke('prepare_save_workbench_copy', { autoCopy: copyAfter });
      await rememberRegion();
      await invoke('open_save_workbench', png);
      return true;
    }
    if (!copyAfter) {
      const saved = await invoke('save_image', png);
      if (saved) { await recordHistory(png); await rememberRegion(); }
      return saved;
    }
    let saved = false;
    try {
      saved = await invoke('save_image_keep', png);
    } catch (e) {
      throw new Error('保存失败：' + errMsg(e));
    }
    if (!saved) {
      toast('已取消保存，剪贴板未改动', 2400);
      return false;
    }
    try {
      await invoke('copy_saved_bitmap');
    } catch (e) {
      console.error('copy after save failed', e);
      invoke('frontend_log', { message: 'save: auto-copy failed: ' + errMsg(e) }).catch(() => {});
      toast('文件已保存，但复制成图失败：' + errMsg(e), 4200);
      await new Promise((resolve) => setTimeout(resolve, 1600));
    }
    await recordHistory(png);
    await rememberRegion();
    await invoke('complete_capture');
    return true;
  }

  async function pinCapturePng(png) {
    const id = await invoke('create_pin', png);
    await recordHistory(png);
    await rememberRegion();
    return id;
  }

  function updatePostTooltipTexts() {
    const btn = document.getElementById('btn-copy');
    if (btn) btn.title = `复制到剪贴板 (${shortcutFor('copy')})`;
    const save = document.getElementById('btn-save');
    if (save) save.title = `${appSettings.copyAfterSave !== false ? '保存并复制成图' : '另存为图像'} (${shortcutFor('save')})`;
  }

  function runCaptureAction(action) {
    switch (action) {
      case 'copy': confirmCopy(); return;
      case 'save': withExport(saveCaptureToDisk); return;
      case 'pin': withExport(pinCapturePng); return;
      case 'ocr': runOcr(); return;
      case 'scan': runScan(); return;
      case 'hints': toggleHints(); return;
      case 'full': selectAllScreen(); return;
      case 'pickColor': copyHoverColor(); return;
      case 'cycleColor': cycleColorFormat(); return;
      case 'undo': undo(); return;
      case 'redo': redo(); return;
      default: {
        const toolId = TOOL_BY_ACTION[action];
        if (toolId && selValid()) activateTool(toolId);
      }
    }
  }

  function isLightColor(hex) {
    const h = String(hex || '').replace('#', '');
    if (h.length < 6) return false;
    const r = parseInt(h.slice(0, 2), 16), g = parseInt(h.slice(2, 4), 16), b = parseInt(h.slice(4, 6), 16);
    return (0.299 * r + 0.587 * g + 0.114 * b) > 165;
  }

  function normalizeRect(a, b) {
    return { x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), w: Math.abs(a.x - b.x), h: Math.abs(a.y - b.y) };
  }

  function roundSel(s) {
    const x1 = clamp(Math.round(s.x), 0, frameW - 1);
    const y1 = clamp(Math.round(s.y), 0, frameH - 1);
    const x2 = clamp(Math.round(s.x + s.w), x1 + 1, frameW);
    const y2 = clamp(Math.round(s.y + s.h), y1 + 1, frameH);
    return { x: x1, y: y1, w: x2 - x1, h: y2 - y1 };
  }

  function clampToSel(p) {
    if (!selValid()) return p;
    return { x: clamp(p.x, sel.x, sel.x + sel.w), y: clamp(p.y, sel.y, sel.y + sel.h) };
  }

  // ───────────── 图标与工具栏 ─────────────

  const svg = (inner, extra = '') =>
    `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" ${extra}>${inner}</svg>`;

  const ICONS = {
    rect: svg('<rect x="4" y="6" width="16" height="12" rx="1.2"/>'),
    ellipse: svg('<ellipse cx="12" cy="12" rx="8.2" ry="6.2"/>'),
    arrow: svg('<path d="M5 19L19 5M11 5h8v8"/>'),
    pen: svg('<path d="M4 20l1-4.2L16.6 4.2l3.2 3.2L8.2 19 4 20zM14.6 6.2l3.2 3.2"/>'),
    marker: svg('<path d="M5 18l1.2-4L15 5.2l3.8 3.8L10 17.8 5 18zM13.6 6.6l3.8 3.8" fill="currentColor" fill-opacity="0.25"/>'),
    text: svg('<path d="M5 6h14M12 6v13M9 19h6"/>'),
    mosaic: svg('<rect x="4" y="4" width="7" height="7" rx="0.8"/><rect x="13" y="4" width="7" height="7" rx="0.8" fill="currentColor" stroke="none"/><rect x="4" y="13" width="7" height="7" rx="0.8" fill="currentColor" stroke="none"/><rect x="13" y="13" width="7" height="7" rx="0.8"/>'),
    blur: svg('<circle cx="9" cy="9" r="4.4"/><circle cx="15" cy="15" r="4.4"/><circle cx="16.5" cy="7.5" r="1.1" fill="currentColor" stroke="none"/>'),
    step: svg('<circle cx="12" cy="12" r="8.2"/><path d="M10.2 10.2l2-1.2v6M10 15.2h4"/>'),
    undo: svg('<path d="M9 7L4 12l5 5M4 12h10a5 5 0 010 10h-2"/>'),
    redo: svg('<path d="M15 7l5 5-5 5M20 12H10a5 5 0 000 10h2"/>'),
    pin: svg('<path d="M9 4h6l-1 6 4 3.2V15H6v-1.8L10 10 9 4zM12 15v5"/>'),
    save: svg('<path d="M12 4v11M8 11l4 4 4-4M5 19h14"/>'),
    check: svg('<path d="M5 12.5l4.5 4.5L20 7.5"/>'),
    close: svg('<path d="M6 6l12 12M18 6L6 18"/>'),
    line: svg('<path d="M5 19L19 5"/>'),
    eraser: svg('<path d="M8.2 19H19M4.8 14.5l7.6-8.2a1.6 1.6 0 012.3-.1l3.9 3.7a1.6 1.6 0 01.1 2.3l-6.8 7.3H8.6l-3.8-3.6a1.1 1.1 0 010-1.4zM9.6 9.8l5.9 5.6"/>'),
    copy: svg('<rect x="8.5" y="8.5" width="10" height="10" rx="1.8"/><path d="M15.5 8.5V7A1.5 1.5 0 0014 5.5H7A1.5 1.5 0 005.5 7v7A1.5 1.5 0 007 15.5h1.5"/>'),
    more: svg('<circle cx="5.5" cy="12" r="1.3" fill="currentColor" stroke="none"/><circle cx="12" cy="12" r="1.3" fill="currentColor" stroke="none"/><circle cx="18.5" cy="12" r="1.3" fill="currentColor" stroke="none"/>'),
    caret: svg('<path d="M6.5 9.2L12 14.8l5.5-5.6"/>'),
    grip: svg('<circle cx="8" cy="5.5" r="1.5" fill="currentColor" stroke="none"/><circle cx="16" cy="5.5" r="1.5" fill="currentColor" stroke="none"/><circle cx="8" cy="12" r="1.5" fill="currentColor" stroke="none"/><circle cx="16" cy="12" r="1.5" fill="currentColor" stroke="none"/><circle cx="8" cy="18.5" r="1.5" fill="currentColor" stroke="none"/><circle cx="16" cy="18.5" r="1.5" fill="currentColor" stroke="none"/>'),
    resetSel: svg('<rect x="4" y="4" width="16" height="16" rx="3.6" stroke-dasharray="3.3 3.3"/><path d="M12 8.6v6.8M8.6 12h6.8"/>'),
    full: svg('<path d="M9 4H4v5M15 4h5v5M9 20H4v-5M15 20h5v-5"/><rect x="9" y="9" width="6" height="6" rx="1"/>'),
    contrast: svg('<circle cx="12" cy="12" r="8.2"/><path d="M12 3.8a8.2 8.2 0 010 16.4z" fill="currentColor" stroke="none"/>'),
    clear: svg('<path d="M5 8a8 8 0 0113.2-2.2L20 8M20 4v4.2h-4.2M19 16a8 8 0 01-13.2 2.2L4 16M4 20v-4.2h4.2"/>'),
    ocr: svg('<path d="M4 8.5V4h4.5M15.5 4H20v4.5M20 15.5V20h-4.5M8.5 20H4v-4.5"/><path d="M9.2 16.2l2.8-8.4 2.8 8.4M10.25 13.5h3.5"/>'),
    scan: svg('<rect x="4" y="4" width="6" height="6" rx="0.8"/><rect x="14" y="4" width="6" height="6" rx="0.8"/><rect x="4" y="14" width="6" height="6" rx="0.8"/><path d="M14 14h2.5v2.5H14zM18.5 14H20M14 18.5V20M17.5 17.5l2.5 2.5"/>'),
    long: svg('<rect x="7" y="3" width="10" height="18" rx="2"/><path d="M12 7v9M9.5 13.5L12 16l2.5-2.5"/>'),
  };
  const widthIcon = (idx) => svg(`<circle cx="12" cy="12" r="${[2.4, 4.6, 6.8][idx]}" fill="currentColor" stroke="none"/>`);

  // PixPin 式工具栏：同组工具共用一个主按钮 + ▾ 浮层选择变体。
  const TOOL_META = {
    rect: { title: '矩形', key: 'R', icon: ICONS.rect },
    ellipse: { title: '椭圆', key: 'E', icon: ICONS.ellipse },
    pen: { title: '画笔', key: 'P', icon: ICONS.pen },
    marker: { title: '荧光笔', key: 'M', icon: ICONS.marker },
    arrow: { title: '箭头', key: 'A', icon: ICONS.arrow },
    line: { title: '直线', key: 'L', icon: ICONS.line },
    text: { title: '文字', key: 'T', icon: ICONS.text },
    step: { title: '序号', key: 'N', icon: ICONS.step },
    mosaic: { title: '马赛克', key: 'B', icon: ICONS.mosaic },
    blur: { title: '模糊', key: 'U', icon: ICONS.blur },
    eraser: { title: '橡皮擦', key: 'X', icon: ICONS.eraser },
  };
  const TOOL_GROUPS = [
    { id: 'shape', title: '形状', tools: ['rect', 'ellipse'] },
    { id: 'pen', title: '画笔', tools: ['pen', 'marker'] },
    { id: 'arrow', title: '箭头与线条', tools: ['arrow', 'line'] },
    { id: 'text', title: '文字', tools: ['text'], sizes: true },
    { id: 'step', title: '序号', tools: ['step'] },
    { id: 'mosaic', title: '马赛克与模糊', tools: ['mosaic', 'blur'] },
    { id: 'eraser', title: '橡皮擦', tools: ['eraser'] },
  ];
  const groupCurrent = { shape: 'rect', pen: 'pen', arrow: 'arrow', text: 'text', step: 'step', mosaic: 'mosaic', eraser: 'eraser' };
  const TEXT_SIZES = [16, 22, 30, 40];
  const RAIL_ACTIONS = [
    ['reset', '重新框选', ICONS.resetSel],
    ['full', '全屏选区 (Ctrl+A)', ICONS.full],
    ['color', '复制光标处颜色值 (C)', ICONS.contrast],
    ['clear', '清除全部标注', ICONS.clear],
  ];

  let toolbarBuilt = false;

  function menuTitle(id) {
    const m = TOOL_META[id];
    return `${m.title} (${shortcutFor('tool.' + id)}) · 点击启用/关闭`;
  }

  function railActionTitle(act, fallback) {
    if (act === 'full') return `全屏选区 (${shortcutFor('full')})`;
    if (act === 'color') return `复制光标处颜色值 (${shortcutFor('pickColor')})`;
    return fallback;
  }

  function refreshShortcutLabels() {
    const set = (id, text) => {
      const el = document.getElementById(id);
      if (el) el.title = text;
    };
    set('btn-undo', `撤销 (${shortcutFor('undo')})`);
    set('btn-redo', `重做 (${shortcutFor('redo')})`);
    set('btn-ocr', `识别选区文字（OCR）并打开结果窗口 (${shortcutFor('ocr')})`);
    set('btn-pin', `置顶贴图 (${shortcutFor('pin')})`);
    set('btn-save', `${appSettings.copyAfterSave !== false ? '保存并复制成图' : '另存为图像'} (${shortcutFor('save')})`);
    updatePostTooltipTexts();
    document.querySelectorAll('#toolbar .tool-main[data-tool]').forEach((btn) => {
      btn.title = menuTitle(btn.dataset.tool);
    });
    document.querySelectorAll('#side-rail button[data-act]').forEach((btn) => {
      const act = btn.dataset.act;
      const orig = RAIL_ACTIONS.find(([a]) => a === act);
      btn.title = railActionTitle(act, orig ? orig[1] : btn.title);
    });
  }

  function renderHints() {
    const or = '<span class="hint-or">/</span>';
    const rows = [
      [comboKbd('拖动'), '框选区域'],
      [comboKbd('单击'), '高亮窗口并截整窗'],
      [actionKbd('full'), '全屏选区'],
      [`${actionKbd('tool.rect')}${or}${actionKbd('tool.ellipse')}`, '矩形 / 椭圆'],
      [`${actionKbd('tool.pen')}${or}${actionKbd('tool.marker')}`, '画笔 / 荧光笔'],
      [`${actionKbd('tool.arrow')}${or}${actionKbd('tool.line')}`, '箭头 / 直线'],
      [`${actionKbd('tool.text')}${or}${actionKbd('tool.step')}${or}${actionKbd('tool.eraser')}`, '文字 / 序号 / 橡皮擦'],
      [`${actionKbd('tool.mosaic')}${or}${actionKbd('tool.blur')}`, '马赛克 / 模糊'],
      [actionKbd('copy'), '复制并完成'],
      [actionKbd('ocr'), '识别选区文字（OCR）'],
      [actionKbd('scan'), '识别二维码 / 条形码'],
      [actionKbd('save'), appSettings.copyAfterSave !== false ? '保存并复制成图' : '另存为图像'],
      [actionKbd('pin'), '置顶贴图'],
      [`${actionKbd('undo')}${or}${actionKbd('redo')}`, '撤销 / 重做'],
      [actionKbd('pickColor'), `复制颜色值 · ${escOverlay(shortcutFor('cycleColor').split('+').join(' + '))} 切换格式`],
      [`${comboKbd('Esc')}${or}${actionKbd('hints')}`, '取消截图 / 显示·隐藏提示'],
    ];
    hints.innerHTML = '<div class="hint-title">SnapCard · 快捷键</div>' + rows.map(([keysHtml, desc]) =>
      `<div class="hint-row"><span class="hint-keys">${keysHtml}</span><span class="hint-desc">${desc}</span></div>`
    ).join('');
  }

  function defaultToolbarPos(tw, th) {
    const vw = stage.clientWidth, vh = stage.clientHeight;
    const x = sel.x / uiScale, y = sel.y / uiScale, w = sel.w / uiScale, h = sel.h / uiScale;
    const gap = 12, pad = 8;
    const left = clamp(x + w / 2 - tw / 2, pad, Math.max(pad, vw - tw - pad));
    let top = y + h + gap;
    if (top + th > vh - pad) top = y - th - gap;
    if (top < pad) top = clamp(y + h - th - gap, pad, Math.max(pad, vh - th - pad));
    return { left, top };
  }

  /** 键盘/浮层选择工具：总是启用（不切换关闭）。 */
  function activateTool(id) {
    const g = TOOL_GROUPS.find((gr) => gr.tools.includes(id));
    if (!g) return;
    groupCurrent[g.id] = id;
    tool = id;
    closePopover();
    refreshToolActive();
  }

  /** 点击工具栏主按钮：同工具再点一次则取消激活。 */
  function setTool(id) {
    if (tool === id) {
      tool = null;
      closePopover();
      refreshToolActive();
      return;
    }
    activateTool(id);
  }

  function refreshHistoryButtons() {
    if (!toolbarBuilt) return;
    const u = toolbar.querySelector('#btn-undo');
    const r = toolbar.querySelector('#btn-redo');
    if (u) u.disabled = ops.length === 0;
    if (r) r.disabled = redoStack.length === 0;
  }

  function refreshToolActive() {
    if (!toolbarBuilt) return;
    for (const g of TOOL_GROUPS) {
      const cur = groupCurrent[g.id];
      const m = TOOL_META[cur];
      const main = toolbar.querySelector(`.tool-group[data-group="${g.id}"] .tool-main`);
      if (main) {
        main.dataset.tool = cur;
        main.title = menuTitle(cur);
        main.innerHTML = m.icon;
        main.classList.toggle('active', tool === cur);
      }
    }
    toolbar.querySelectorAll('button[data-color]').forEach((b) => b.classList.toggle('active', b.dataset.color === color));
    const wb = toolbar.querySelector('#btn-width');
    if (wb) wb.innerHTML = widthIcon(widthIdx);
    refreshHistoryButtons();
  }

  function closePopover() {
    if (popoverOpenFor) popoverOpenFor.classList.remove('open');
    popoverOpenFor = null;
    popover.classList.add('hidden');
    popover.innerHTML = '';
  }

  function openPopover(anchor, html) {
    if (popoverOpenFor) popoverOpenFor.classList.remove('open');
    popover.innerHTML = html;
    popover.classList.remove('hidden');
    popoverOpenFor = anchor;
    if (anchor) anchor.classList.add('open');
    const ar = anchor ? anchor.getBoundingClientRect() : { left: 100, bottom: 100, top: 80, width: 20 };
    const pr = popover.getBoundingClientRect();
    let left = ar.left + ar.width / 2 - pr.width / 2;
    let top = ar.bottom + 8;
    if (top + pr.height > window.innerHeight - 8) top = ar.top - pr.height - 8;
    left = clamp(left, 8, Math.max(8, window.innerWidth - pr.width - 8));
    top = clamp(top, 8, Math.max(8, window.innerHeight - pr.height - 8));
    popover.style.left = `${Math.round(left)}px`;
    popover.style.top = `${Math.round(top)}px`;
  }

  function toggleToolMenu(groupId, anchor) {
    if (popoverOpenFor === anchor && !popover.classList.contains('hidden')) {
      closePopover();
      return;
    }
    const g = TOOL_GROUPS.find((gr) => gr.id === groupId);
    if (!g) return;
    let html = '';
    if (g.sizes) {
      html += '<div class="pop-title">文字字号</div><div class="pop-sizes">';
      for (const s of TEXT_SIZES) {
        const px = Math.round(10 + (s - 16) * 0.5);
        html += `<button type="button" data-textsize="${s}" class="${textSize === s ? 'active' : ''}" title="字号 ${s}px" style="font-size:${px}px">A</button>`;
      }
      html += '</div><div class="pop-title" style="padding-top:6px">点击选区落字 · Enter 完成</div>';
    } else {
      html += `<div class="pop-title">${g.title}</div>`;
      for (const id of g.tools) {
        const m = TOOL_META[id];
        html += `<button type="button" data-variant="${id}" class="${tool === id ? 'active' : ''}">${m.icon}<span class="pop-label">${m.title}</span><span class="pop-key">${m.key}</span></button>`;
      }
    }
    openPopover(anchor, html);
  }

  function toggleMoreMenu(anchor) {
    if (popoverOpenFor === anchor && !popover.classList.contains('hidden')) {
      closePopover();
      return;
    }
    const items = [
      ['copy', '复制并完成', ICONS.copy, shortcutFor('copy')],
      ['ocr', '识别文字（OCR）', ICONS.ocr, shortcutFor('ocr')],
      ['scan', '识别二维码 / 条形码', ICONS.scan, shortcutFor('scan')],
      ['long', '滚动长截图（选区向下自动滚动）', ICONS.long, ''],
      ['repeat', '重截上次区域', ICONS.full, ''],
      ['pin', '置顶贴图', ICONS.pin, shortcutFor('pin')],
      ['save', appSettings.copyAfterSave !== false ? '保存并复制成图' : '另存为图像', ICONS.save, shortcutFor('save')],
      ['full', '全屏选区', ICONS.full, shortcutFor('full')],
      ['hints', '显示 / 隐藏快捷键提示', ICONS.text, shortcutFor('hints')],
      ['clear', '清除全部标注', ICONS.eraser, ''],
      ['cancel', '取消截图', ICONS.close, 'Esc'],
    ];
    let html = '<div class="pop-title">更多</div>';
    for (const [act, label, icon, key] of items) {
      html += `<button type="button" data-more="${act}" class="${act === 'cancel' ? 'danger' : ''}">${icon}<span class="pop-label">${label}</span>${key ? `<span class="pop-key">${key}</span>` : ''}</button>`;
    }
    openPopover(anchor, html);
  }

  function handleMore(act) {
    closePopover();
    switch (act) {
      case 'copy': confirmCopy(); break;
      case 'ocr': runOcr(); break;
      case 'scan': runScan(); break;
      case 'long': runLongCapture(); break;
      case 'repeat': repeatLastRegion(); break;
      case 'pin': withExport(pinCapturePng); break;
      case 'save': withExport(saveCaptureToDisk); break;
      case 'full': selectAllScreen(); break;
      case 'hints': toggleHints(); break;
      case 'clear': clearAnnotations(); break;
      case 'cancel': cancelCapture(); break;
      default: break;
    }
  }

  function clearAnnotations() {
    if (!ops.length && !redoStack.length) return;
    ops = [];
    redoStack = [];
    draft = null;
    redrawAnno();
    refreshToolActive();
    toast('已清除全部标注');
  }

  function updateHintsVisibility() {
    if (hintsVisible && frameW) hints.classList.remove('hidden');
    else hints.classList.add('hidden');
  }

  function toggleHints() {
    hintsVisible = !hintsVisible;
    updateHintsVisibility();
    if (hintsVisible) toast(`已显示快捷键提示（${shortcutFor('hints')} 隐藏）`, 1200);
  }

  function updateSideRail() {
    if (!selValid() || mode !== 'idle' || busy || textCtx) {
      sideRail.classList.add('hidden');
      return;
    }
    const vw = stage.clientWidth, vh = stage.clientHeight;
    const sx = sel.x / uiScale, sy = sel.y / uiScale, sw = sel.w / uiScale;
    const rw = 38, rh = sideRail.offsetHeight || (RAIL_ACTIONS.length * 38 + (RAIL_ACTIONS.length - 1) * 8);
    let left = sx + sw + 12;
    if (left + rw > vw - 8) left = sx - 12 - rw;
    left = clamp(left, 8, Math.max(8, vw - rw - 8));
    // 选区贴到屏幕顶端时，坐标药丸在左上角，按钮列下移避让。
    const minTop = sy < 46 ? 56 : 8;
    const top = clamp(sy + 14, minTop, Math.max(minTop, vh - rh - 8));
    sideRail.style.left = `${Math.round(left)}px`;
    sideRail.style.top = `${Math.round(top)}px`;
    sideRail.classList.remove('hidden');
  }

  function buildToolbar() {
    if (toolbarBuilt) return;
    toolbarBuilt = true;
    const parts = [];
    parts.push(`<span class="grip" id="toolbar-grip" title="按住拖动工具栏">${ICONS.grip}</span>`);
    for (const g of TOOL_GROUPS) {
      const cur = groupCurrent[g.id];
      const m = TOOL_META[cur];
      const hasMenu = g.tools.length > 1 || g.sizes;
      parts.push(`<span class="tool-group" data-group="${g.id}">`);
      parts.push(`<button type="button" class="tool-main" data-tool="${cur}" title="${menuTitle(cur)}">${m.icon}</button>`);
      if (hasMenu) parts.push(`<button type="button" class="chev" data-menu="${g.id}" title="${g.title}选项">${ICONS.caret}</button>`);
      parts.push('</span>');
    }
    parts.push('<span class="sep"></span>');
    parts.push(`<button type="button" id="btn-undo" title="撤销 (${shortcutFor('undo')})">${ICONS.undo}</button>`);
    parts.push(`<button type="button" id="btn-redo" title="重做 (${shortcutFor('redo')})">${ICONS.redo}</button>`);
    parts.push('<span class="sep"></span>');
    for (const c of COLORS) {
      parts.push(`<button type="button" class="swatch" data-color="${c}" title="颜色 ${c}" style="background:${c}"></button>`);
    }
    parts.push(`<button type="button" id="btn-width" title="线条粗细（点击切换）">${widthIcon(widthIdx)}</button>`);
    parts.push('<span class="sep"></span>');
    parts.push(`<button type="button" id="btn-ocr" title="识别选区文字（OCR）并打开结果窗口 (${shortcutFor('ocr')})">${ICONS.ocr}</button>`);
    parts.push(`<button type="button" id="btn-long" title="滚动长截图：隐藏覆盖层，在选区内自动向下滚动并拼接">${ICONS.long}</button>`);
    parts.push(`<button type="button" id="btn-pin" title="置顶贴图 (${shortcutFor('pin')})">${ICONS.pin}</button>`);
    parts.push(`<button type="button" id="btn-save" title="${appSettings.copyAfterSave !== false ? '保存并复制成图' : '另存为图像'} (${shortcutFor('save')})">${ICONS.save}</button>`);
    parts.push(`<button type="button" id="btn-close" class="danger" title="取消截图 (Esc)">${ICONS.close}</button>`);
    parts.push(`<button type="button" id="btn-copy" class="primary" title="复制到剪贴板 (${shortcutFor('copy')})">${ICONS.copy}</button>`);
    parts.push(`<button type="button" id="btn-more" title="更多操作">${ICONS.more}</button>`);
    toolbar.innerHTML = parts.join('');

    // 侧边快捷圆钮
    sideRail.innerHTML = RAIL_ACTIONS.map(([act, title, icon]) => `<button type="button" data-act="${act}" title="${railActionTitle(act, title)}">${icon}</button>`).join('');
    sideRail.addEventListener('mousedown', (e) => e.stopPropagation());
    sideRail.addEventListener('click', (e) => {
      const b = e.target.closest('button');
      if (!b) return;
      switch (b.dataset.act) {
        case 'reset': resetSelection(); break;
        case 'full': selectAllScreen(); break;
        case 'color': copyHoverColor(); break;
        case 'clear': clearAnnotations(); break;
        default: break;
      }
    });

    // 左下角快捷键提示面板（内容由 renderHints 按当前自定义快捷键生成）
    renderHints();

    popover.addEventListener('mousedown', (e) => e.stopPropagation());
    popover.addEventListener('click', (e) => {
      const b = e.target.closest('button');
      if (!b) return;
      if (b.dataset.variant) { activateTool(b.dataset.variant); return; }
      if (b.dataset.textsize) { textSize = Number(b.dataset.textsize); closePopover(); toast(`文字字号 ${textSize}px`, 1000); return; }
      if (b.dataset.more) handleMore(b.dataset.more);
    });

    toolbar.addEventListener('mousedown', (e) => {
      e.stopPropagation();
      const grip = e.target.closest('#toolbar-grip');
      if (!grip) return;
      e.preventDefault();
      closePopover();
      toolbarDrag = { startX: e.clientX, startY: e.clientY, startOffset: { ...toolbarOffset } };
    });
    toolbar.addEventListener('click', (e) => {
      const b = e.target.closest('button');
      if (!b || !toolbar.contains(b)) return;
      if (b.id === 'btn-more') { toggleMoreMenu(b); return; }
      if (b.dataset.menu) { toggleToolMenu(b.dataset.menu, b); return; }
      if (b.dataset.tool) { setTool(b.dataset.tool); return; }
      if (b.dataset.color) {
        color = b.dataset.color;
        closePopover();
        refreshToolActive();
        return;
      }
      closePopover();
      switch (b.id) {
        case 'btn-undo': undo(); break;
        case 'btn-redo': redo(); break;
        case 'btn-width': widthIdx = (widthIdx + 1) % WIDTHS.length; refreshToolActive(); break;
        case 'btn-pin': withExport(pinCapturePng); break;
        case 'btn-ocr': runOcr(); break;
        case 'btn-long': runLongCapture(); break;
        case 'btn-save': withExport(saveCaptureToDisk); break;
        case 'btn-copy': confirmCopy(); break;
        case 'btn-close': cancelCapture(); break;
        default: break;
      }
    });
    refreshToolActive();
  }

  // ───────────── toast / 标签 / 放大镜 ─────────────

  let toastTimer = 0;
  function toast(msg, ms = 1900) {
    toastEl.textContent = msg;
    toastEl.classList.remove('hidden');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => toastEl.classList.add('hidden'), ms);
  }
  function hideToast() {
    clearTimeout(toastTimer);
    toastEl.classList.add('hidden');
  }

  function hideMagnifier() {
    magnifier.classList.add('hidden');
  }

  function measureScale() {
    const r = stage.getBoundingClientRect();
    if (r.width > 0 && frameW > 0) uiScale = frameW / r.width;
  }

  function updateSizeLabel() {
    if (!sel || sel.w <= 2 || sel.h <= 2) {
      sizeLabel.classList.add('hidden');
      updateSideRail();
      return;
    }
    const gx = Math.round(sel.x) + monX;
    const gy = Math.round(sel.y) + monY;
    sizeLabel.textContent = `${gx},${gy}  ${Math.round(sel.w)} × ${Math.round(sel.h)} px`;
    sizeLabel.classList.remove('hidden');
    const pw = sizeLabel.offsetWidth || 190;
    const left = clamp(sel.x / uiScale, 6, Math.max(6, stage.clientWidth - pw - 6));
    let top = sel.y / uiScale - 34;
    if (top < 6) top = sel.y / uiScale + 8;
    sizeLabel.style.left = `${Math.round(left)}px`;
    sizeLabel.style.top = `${Math.round(top)}px`;
    updateSideRail();
  }

  function hideWinTip() {
    winTip.classList.add('hidden');
  }

  function updateWinTip() {
    if (!hoverWin || selValid() || mode !== 'idle') {
      hideWinTip();
      return;
    }
    const title = (hoverWin.title || '').trim();
    const label = title.length > 28 ? title.slice(0, 28) + '…' : title;
    winTip.textContent = `${label ? label + '  ·  ' : ''}${Math.round(hoverWin.w)} × ${Math.round(hoverWin.h)}`;
    winTip.classList.remove('hidden');
    const left = clamp(hoverWin.x / uiScale + 10, 8, Math.max(8, stage.clientWidth - 280));
    winTip.style.left = `${Math.round(left)}px`;
    winTip.style.top = `${Math.round(hoverWin.y / uiScale + 10)}px`;
  }

  function hideWinHover() {
    hoverSeq++;
    clearTimeout(hoverTimer);
    hoverTimer = 0;
    if (hoverWin) hoverWin = null;
    hideWinTip();
  }

  let lastSample = null; // { r, g, b, x, y }

  function hslString(r, g, b) {
    const rn = r / 255, gn = g / 255, bn = b / 255;
    const mx = Math.max(rn, gn, bn), mn = Math.min(rn, gn, bn);
    let h = 0, s = 0;
    const l = (mx + mn) / 2;
    if (mx !== mn) {
      const d = mx - mn;
      s = l > 0.5 ? d / (2 - mx - mn) : d / (mx + mn);
      if (mx === rn) h = ((gn - bn) / d + (gn < bn ? 6 : 0));
      else if (mx === gn) h = ((bn - rn) / d + 2);
      else h = ((rn - gn) / d + 4);
      h *= 60;
    }
    return `hsl(${Math.round(h)}, ${Math.round(s * 100)}%, ${Math.round(l * 100)}%)`;
  }

  function colorString(s) {
    if (!s) return '';
    if (colorFmt === 1) {
      return '#' + [s.r, s.g, s.b].map((v) => v.toString(16).padStart(2, '0')).join('').toUpperCase();
    }
    if (colorFmt === 2) return hslString(s.r, s.g, s.b);
    return `rgb(${s.r}, ${s.g}, ${s.b})`;
  }

  function refreshColorText() {
    lastColorCopy = colorString(lastSample);
    const el = $('mag-color-text');
    if (el) el.textContent = lastColorCopy;
  }

  function cycleColorFormat() {
    colorFmt = (colorFmt + 1) % 3;
    refreshColorText();
    const names = ['RGB', 'HEX', 'HSL'];
    if (lastSample) toast(`颜色格式：${names[colorFmt]} · ${lastColorCopy}`, 1200);
  }

  function copyHoverColor() {
    if (!lastSample) { toast('先在画面上移动鼠标取色'); return; }
    refreshColorText();
    invoke('copy_text', { text: lastColorCopy })
      .then(() => toast(`已复制颜色值 ${lastColorCopy}`))
      .catch((e) => toast('复制颜色失败：' + errMsg(e), 2600));
  }

  function updateMagnifier(e) {
    if (!frameW || busy || !hover.valid || textCtx) { hideMagnifier(); return; }
    if (!appSettings.showMagnifier) { hideMagnifier(); return; }
    const cx = clamp(Math.floor(hover.x), 0, frameW - 1);
    const cy = clamp(Math.floor(hover.y), 0, frameH - 1);
    const sx = clamp(cx - (MAG_N >> 1), 0, Math.max(0, frameW - MAG_N));
    const sy = clamp(cy - (MAG_N >> 1), 0, Math.max(0, frameH - MAG_N));
    let data;
    try { data = bgCtx.getImageData(sx, sy, MAG_N, MAG_N).data; } catch (_) { hideMagnifier(); return; }
    const cell = MAG_CELL;
    const cw = magCanvas.width, ch = magCanvas.height;
    magCtx.clearRect(0, 0, cw, ch);
    for (let j = 0; j < MAG_N; j++) {
      for (let i = 0; i < MAG_N; i++) {
        const o = (j * MAG_N + i) * 4;
        magCtx.fillStyle = `rgb(${data[o]},${data[o + 1]},${data[o + 2]})`;
        magCtx.fillRect(i * cell, j * cell, cell, cell);
      }
    }
    const ci = cx - sx, cj = cy - sy;
    // PixPin 风：蓝色十字线穿过当前像素中心 + 白色方框标出取样像素
    magCtx.save();
    magCtx.strokeStyle = 'rgba(64, 160, 255, 0.96)';
    magCtx.lineWidth = 1.5;
    const midX = (ci + 0.5) * cell + 0.5;
    const midY = (cj + 0.5) * cell + 0.5;
    magCtx.beginPath();
    magCtx.moveTo(midX, 0); magCtx.lineTo(midX, ch);
    magCtx.moveTo(0, midY); magCtx.lineTo(cw, midY);
    magCtx.stroke();
    magCtx.strokeStyle = '#ffffff';
    magCtx.lineWidth = 1.6;
    magCtx.strokeRect(ci * cell + 0.9, cj * cell + 0.9, cell - 1.8, cell - 1.8);
    magCtx.restore();
    const co = (cj * MAG_N + ci) * 4;
    const r = data[co], g = data[co + 1], b = data[co + 2];
    lastSample = { r, g, b, x: cx, y: cy };
    refreshColorText();
    const gx = cx + monX, gy = cy + monY;
    magInfo.innerHTML =
      `<div class="mag-coord">(${gx}, ${gy})</div>` +
      `<div class="mag-row"><span class="mag-dot" style="background:rgb(${r},${g},${b})"></span><span class="mag-color-text" id="mag-color-text">${lastColorCopy}</span></div>` +
      `<div class="mag-help"><b>${escOverlay(shortcutFor('cycleColor'))}</b> 切换颜色格式<br><b>${escOverlay(shortcutFor('pickColor'))}</b> 复制颜色值</div>`;
    magnifier.classList.remove('hidden');
    const mw = magnifier.offsetWidth || 172;
    const mh = magnifier.offsetHeight || 220;
    const vw = window.innerWidth, vh = window.innerHeight;
    // PixPin 风：放大镜始终动态跟随鼠标，默认贴在光标右下方（留 18px 间距）；
    // 右侧/下侧空间不足时只在该方向翻到光标左侧/上方，任何选区状态都不再钉在选区角或屏幕角落。
    const gap = 18;
    const cursorX = e && typeof e.clientX === 'number' ? e.clientX : hover.x / uiScale;
    const cursorY = e && typeof e.clientY === 'number' ? e.clientY : hover.y / uiScale;
    let left = cursorX + gap;
    let top = cursorY + gap;
    if (left + mw > vw - 8) left = cursorX - mw - gap;
    if (top + mh > vh - 8) top = cursorY - mh - gap;
    left = clamp(left, 8, Math.max(8, vw - mw - 8));
    top = clamp(top, 8, Math.max(8, vh - mh - 8));
    magnifier.style.left = `${Math.round(left)}px`;
    magnifier.style.top = `${Math.round(top)}px`;
  }

  // ───────────── 帧加载 ─────────────

  function requestFrameLoad() {
    // capture-ready 与 overlay_boot 可能同时到达；正在加载时忽略重复通知即可。
    if (loadingNow) return;
    loadFrame();
  }

  /** 首帧已写入 canvas：等浏览器完成绘制提交后再显示原生窗口，杜绝黑底空窗。 */
  function scheduleOverlayPresent() {
    if (presentScheduled) return;
    presentScheduled = true;
    let presented = false;
    const commit = () => {
      if (presented) return;
      presented = true;
      presentScheduled = false;
      invoke('overlay_present', { monitor: MONITOR }).catch((e) => {
        console.error('overlay_present failed', e);
      });
    };
    // 此时窗口已由后端以 0 透明度真实显示，rAF 正常驱动；多等两帧让合成器完成上传，
    // 再由 overlay_present 恢复不透明。250ms 仅作异常保底，正常不会走到。
    if (typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(commit)));
      setTimeout(commit, 250);
    } else {
      setTimeout(commit, 0);
    }
  }

  async function loadFrame() {
    loadingNow = true;
    hideMagnifier();
    hideToast();
    hideWinTip();
    toolbar.classList.add('hidden');
    sideRail.classList.add('hidden');
    hints.classList.add('hidden');
    closePopover();
    sizeLabel.classList.add('hidden');
    emptyHint.classList.add('hidden');
    if (textCtx) {
      textCtx = null;
      textInput.classList.add('hidden');
      textInput.value = '';
    }
    frameW = 0;
    frameH = 0;
    loadingEl.textContent = 'SnapCard · 正在抓取屏幕…';
    loadingEl.classList.remove('hidden');
    try {
      const buf = await invoke('get_frame', { monitor: MONITOR });
      const arr = buf instanceof ArrayBuffer
        ? buf
        : (buf && buf.buffer ? buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength) : new Uint8Array(buf).buffer);
      if (arr.byteLength < 16) throw new Error('冻结帧数据为空');
      const dv = new DataView(arr);
      const w = dv.getUint32(0, true);
      const h = dv.getUint32(4, true);
      monX = dv.getInt32(8, true);
      monY = dv.getInt32(12, true);
      if (!w || !h || arr.byteLength !== 16 + w * h * 4) {
        throw new Error(`帧数据尺寸不匹配：${w}x${h}，收到 ${arr.byteLength} 字节`);
      }
      frameW = w;
      frameH = h;
      for (const c of [bgCanvas, maskCanvas, annoCanvas]) {
        c.width = w;
        c.height = h;
      }
      const pixels = new Uint8ClampedArray(arr, 16, w * h * 4);
      const imageData = new ImageData(pixels, w, h);
      bgCtx.putImageData(imageData, 0, 0);
      measureScale();
      resetForCapture();
      try { editBounds = await invoke('get_capture_bounds'); } catch (_) { editBounds = null; }
      try {
        const pending = await invoke('get_pending_region');
        if (pending) applyPendingRegion(pending);
      } catch (_) { /* 普通截图没有待恢复选区 */ }
      loadingEl.classList.add('hidden');
      emptyHint.classList.remove('hidden');
    } catch (e) {
      console.error('loadFrame failed', e);
      loadingEl.textContent = '抓屏失败：' + errMsg(e);
      loadingEl.classList.remove('hidden');
    } finally {
      loadingNow = false;
      scheduleOverlayPresent();
    }
  }

  function resetForCapture() {
    historyRecorded = false;
    sel = null;
    ops = [];
    redoStack = [];
    draft = null;
    mode = 'idle';
    dragStart = null;
    resizeHandle = null;
    origSel = null;
    clickCandidate = null;
    tool = null;
    toolbarOffset = { dx: 0, dy: 0 };
    toolbarDrag = null;
    lastSample = null;
    lastColorCopy = '';
    applySettings(appSettings);
    closePopover();
    sideRail.classList.add('hidden');
    emptyHint.classList.remove('hidden');
    hover = { x: 0, y: 0, valid: false };
    hideWinHover();
    toolbar.classList.add('hidden');
    sizeLabel.classList.add('hidden');
    hideMagnifier();
    hideToast();
    redrawMask();
    redrawAnno();
    refreshToolActive();
    updateHintsVisibility();
    updateSideRail();
  }

  function applyPendingRegion(reg) {
    if (!frameW || !frameH || !reg) return;
    if (editBounds) return;
    const gx = Number(reg.x) - monX, gy = Number(reg.y) - monY;
    const x1 = clamp(gx, 0, frameW), y1 = clamp(gy, 0, frameH);
    const x2 = clamp(gx + Number(reg.width), 0, frameW), y2 = clamp(gy + Number(reg.height), 0, frameH);
    if (x2 - x1 < 1 || y2 - y1 < 1) return;
    sel = { x: x1, y: y1, w: x2 - x1, h: y2 - y1 };
    emptyHint.classList.add('hidden');
    redrawMask();
    redrawAnno();
    updateSizeLabel();
    updateSideRail();
    showToolbarPositioned();
    toast('已恢复上次选区 · 可直接 Enter 或重截', 1800);
  }

  // ───────────── 遮罩 / 选区 / 悬停窗口高亮 ─────────────

  function handlePos(s, name) {
    const cx = s.x + s.w / 2, cy = s.y + s.h / 2;
    switch (name) {
      case 'nw': return { x: s.x, y: s.y };
      case 'n': return { x: cx, y: s.y };
      case 'ne': return { x: s.x + s.w, y: s.y };
      case 'e': return { x: s.x + s.w, y: cy };
      case 'se': return { x: s.x + s.w, y: s.y + s.h };
      case 's': return { x: cx, y: s.y + s.h };
      case 'sw': return { x: s.x, y: s.y + s.h };
      case 'w': return { x: s.x, y: cy };
      default: return { x: cx, y: cy };
    }
  }

  function hitHandle(p) {
    if (!selValid()) return null;
    const rad = Math.max(8, 8 * uiScale);
    for (const name of HANDLES) {
      const hp = handlePos(sel, name);
      if (Math.abs(p.x - hp.x) <= rad && Math.abs(p.y - hp.y) <= rad) return name;
    }
    return null;
  }

  function fillOutside(ctx, r, style) {
    ctx.fillStyle = style;
    ctx.fillRect(0, 0, frameW, r.y);
    ctx.fillRect(0, r.y, r.x, r.h);
    ctx.fillRect(r.x + r.w, r.y, frameW - (r.x + r.w), r.h);
    ctx.fillRect(0, r.y + r.h, frameW, Math.max(0, frameH - (r.y + r.h)));
  }

  function redrawMask() {
    if (!frameW || !frameH) return;
    maskCtx.clearRect(0, 0, frameW, frameH);
    const BLUE = '#2f8cff';
    if (selValid()) {
      fillOutside(maskCtx, sel, 'rgba(0,0,0,0.45)');
      maskCtx.save();
      // PixPin 风：亮蓝描边 + 白底蓝环的圆形手柄（四角 + 四边中点）。
      maskCtx.strokeStyle = BLUE;
      maskCtx.lineWidth = Math.max(1.5, 2 * uiScale);
      maskCtx.strokeRect(sel.x, sel.y, sel.w, sel.h);
      if (mode === 'idle' || mode === 'resize') {
        const rad = Math.max(3.6, 4.6 * uiScale);
        for (const name of HANDLES) {
          const hp = handlePos(sel, name);
          maskCtx.beginPath();
          maskCtx.arc(hp.x, hp.y, rad, 0, Math.PI * 2);
          maskCtx.fillStyle = '#ffffff';
          maskCtx.fill();
          maskCtx.strokeStyle = BLUE;
          maskCtx.lineWidth = Math.max(1.2, 1.8 * uiScale);
          maskCtx.stroke();
        }
      }
      maskCtx.restore();
      return;
    }
    // 尚无选区：高亮鼠标下的窗口（单击即可截整窗）。
    if (hoverWin && mode === 'idle') {
      const hw = hoverWin;
      fillOutside(maskCtx, hw, 'rgba(0,0,0,0.22)');
      maskCtx.save();
      maskCtx.strokeStyle = BLUE;
      maskCtx.lineWidth = Math.max(1.5, 2 * uiScale);
      maskCtx.strokeRect(hw.x, hw.y, hw.w, hw.h);
      maskCtx.restore();
    }
  }

  // ───────────── 标注绘制 ─────────────

  function strokePath(ctx, pts, width) {
    if (!pts || pts.length < 2) return;
    ctx.lineWidth = width;
    ctx.beginPath();
    ctx.moveTo(pts[0][0], pts[0][1]);
    for (let i = 1; i < pts.length; i++) ctx.lineTo(pts[i][0], pts[i][1]);
    ctx.stroke();
  }

  function drawArrow(ctx, op) {
    const dx = op.x2 - op.x1, dy = op.y2 - op.y1;
    const len = Math.hypot(dx, dy);
    if (len < 0.5) return;
    const ang = Math.atan2(dy, dx);
    const head = Math.min(len * 0.55, Math.max(op.width * 4.6, 12 * uiScale));
    const baseX = op.x2 - head * 0.86 * Math.cos(ang);
    const baseY = op.y2 - head * 0.86 * Math.sin(ang);
    ctx.lineWidth = op.width;
    ctx.beginPath();
    ctx.moveTo(op.x1, op.y1);
    ctx.lineTo(baseX, baseY);
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(op.x2, op.y2);
    ctx.lineTo(op.x2 - head * Math.cos(ang - 0.42), op.y2 - head * Math.sin(ang - 0.42));
    ctx.lineTo(op.x2 - head * Math.cos(ang + 0.42), op.y2 - head * Math.sin(ang + 0.42));
    ctx.closePath();
    ctx.fill();
  }

  function drawText(ctx, op) {
    ctx.font = `600 ${op.size}px ${FONT_STACK}`;
    ctx.textAlign = 'left';
    ctx.textBaseline = 'top';
    ctx.fillStyle = op.color;
    const lines = String(op.text).split('\n');
    const lineH = op.size * 1.28;
    for (let i = 0; i < lines.length; i++) {
      if (lines[i].length) ctx.fillText(lines[i], op.x, op.y + i * lineH);
    }
  }

  function drawPixelate(ctx, op) {
    const fx = clamp(op.x, 0, frameW), fy = clamp(op.y, 0, frameH);
    const fw = Math.min(op.w, frameW - fx), fh = Math.min(op.h, frameH - fy);
    if (fw <= 0 || fh <= 0) return;
    const block = Math.max(2, op.block || 12);
    const tw = Math.max(1, Math.round(fw / block));
    const th = Math.max(1, Math.round(fh / block));
    tmpCanvas.width = tw;
    tmpCanvas.height = th;
    tmpCtx.imageSmoothingEnabled = true;
    tmpCtx.clearRect(0, 0, tw, th);
    tmpCtx.drawImage(bgCanvas, fx, fy, fw, fh, 0, 0, tw, th);
    ctx.save();
    ctx.imageSmoothingEnabled = false;
    ctx.drawImage(tmpCanvas, 0, 0, tw, th, op.x, op.y, op.w, op.h);
    ctx.restore();
  }

  function drawBlurOp(ctx, op) {
    // 极老内核不支持 ctx.filter 时，退化为马赛克（绝不能画出未打码的原图）。
    if (typeof ctx.filter !== 'string') {
      drawPixelate(ctx, { ...op, block: Math.max(8, op.block || 12) });
      return;
    }
    const fx = clamp(op.x, 0, frameW), fy = clamp(op.y, 0, frameH);
    const fw = Math.min(op.w, frameW - fx), fh = Math.min(op.h, frameH - fy);
    if (fw <= 0 || fh <= 0) return;
    const radius = Math.max(3, (op.block || 12) * 0.85);
    const over = radius * 2.5;
    ctx.save();
    ctx.beginPath();
    ctx.rect(op.x, op.y, op.w, op.h);
    ctx.clip();
    ctx.filter = `blur(${radius}px)`;
    ctx.imageSmoothingEnabled = true;
    ctx.drawImage(bgCanvas, fx - over, fy - over, fw + over * 2, fh + over * 2, fx - over, fy - over, fw + over * 2, fh + over * 2);
    ctx.restore();
  }

  function drawStep(ctx, op) {
    ctx.beginPath();
    ctx.arc(op.x, op.y, op.r, 0, Math.PI * 2);
    ctx.fillStyle = op.color;
    ctx.fill();
    ctx.lineWidth = Math.max(1.5, op.r * 0.13);
    ctx.strokeStyle = 'rgba(255,255,255,0.92)';
    ctx.stroke();
    ctx.fillStyle = isLightColor(op.color) ? '#111111' : '#ffffff';
    ctx.font = `700 ${op.size}px ${FONT_STACK}`;
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    ctx.fillText(String(op.n), op.x, op.y + op.size * 0.04);
  }

  function drawOp(ctx, op) {
    ctx.save();
    ctx.lineCap = 'round';
    ctx.lineJoin = 'round';
    ctx.strokeStyle = op.color || COLORS[0];
    ctx.fillStyle = op.color || COLORS[0];
    switch (op.type) {
      case 'rect':
        ctx.lineWidth = op.width;
        ctx.strokeRect(op.x, op.y, op.w, op.h);
        break;
      case 'ellipse':
        if (op.w > 0.5 && op.h > 0.5) {
          ctx.lineWidth = op.width;
          ctx.beginPath();
          ctx.ellipse(op.x + op.w / 2, op.y + op.h / 2, op.w / 2, op.h / 2, 0, 0, Math.PI * 2);
          ctx.stroke();
        }
        break;
      case 'arrow':
        drawArrow(ctx, op);
        break;
      case 'line':
        ctx.lineWidth = op.width;
        ctx.beginPath();
        ctx.moveTo(op.x1, op.y1);
        ctx.lineTo(op.x2, op.y2);
        ctx.stroke();
        break;
      case 'pen':
        strokePath(ctx, op.points, op.width);
        break;
      case 'marker':
        ctx.globalAlpha = 0.4;
        strokePath(ctx, op.points, op.width * 3.4);
        break;
      case 'text':
        drawText(ctx, op);
        break;
      case 'mosaic':
        drawPixelate(ctx, op);
        break;
      case 'blur':
        drawBlurOp(ctx, op);
        break;
      case 'step':
        drawStep(ctx, op);
        break;
      default:
        break;
    }
    ctx.restore();
  }

  /** 估算标注的物理像素包围盒（橡皮擦命中检测用）。 */
  function opBounds(op) {
    switch (op.type) {
      case 'rect':
      case 'ellipse':
      case 'mosaic':
      case 'blur':
        return { x: op.x, y: op.y, w: op.w, h: op.h };
      case 'arrow':
      case 'line': {
        const pad = (op.width || 2) * 2 + 8 * uiScale;
        return {
          x: Math.min(op.x1, op.x2) - pad, y: Math.min(op.y1, op.y2) - pad,
          w: Math.abs(op.x2 - op.x1) + pad * 2, h: Math.abs(op.y2 - op.y1) + pad * 2,
        };
      }
      case 'pen':
      case 'marker': {
        const pts = op.points || [];
        if (!pts.length) return { x: 0, y: 0, w: 0, h: 0 };
        let minX = pts[0].x, maxX = pts[0].x, minY = pts[0].y, maxY = pts[0].y;
        for (const p of pts) {
          if (p.x < minX) minX = p.x; if (p.x > maxX) maxX = p.x;
          if (p.y < minY) minY = p.y; if (p.y > maxY) maxY = p.y;
        }
        const pad = (op.width || 2) * (op.type === 'marker' ? 1.8 : 1.0) + 5 * uiScale;
        return { x: minX - pad, y: minY - pad, w: maxX - minX + pad * 2, h: maxY - minY + pad * 2 };
      }
      case 'step': {
        const r = (op.r || 13) + 6 * uiScale;
        return { x: op.x - r, y: op.y - r, w: r * 2, h: r * 2 };
      }
      case 'text': {
        const lines = String(op.text || '').split('\n');
        let maxLen = 1;
        for (const ln of lines) maxLen = Math.max(maxLen, ln.length);
        const size = op.size || 22 * uiScale;
        // 中文字宽接近 1em，英文约 0.6em；取 0.82em 做宽松估算。
        return { x: op.x - 4, y: op.y - 4, w: maxLen * size * 0.82 + 8, h: Math.max(1, lines.length) * size * 1.3 + 6 };
      }
      default:
        return { x: 0, y: 0, w: 0, h: 0 };
    }
  }

  /** 橡皮擦：删除笔刷半径内碰到的整条标注。 */
  function eraseAt(p) {
    const rad = 8 * uiScale;
    const before = ops.length;
    ops = ops.filter((op) => {
      const b = opBounds(op);
      if (p.x >= b.x - rad && p.x <= b.x + b.w + rad && p.y >= b.y - rad && p.y <= b.y + b.h + rad) return false;
      return true;
    });
    if (ops.length !== before) {
      redoStack = [];
      redrawAnno();
      refreshHistoryButtons();
    }
  }

  function redrawAnno() {
    if (!frameW || !frameH) return;
    annoCtx.clearRect(0, 0, frameW, frameH);
    for (const op of ops) drawOp(annoCtx, op);
    if (draft) drawOp(annoCtx, draft);
  }

  // ───────────── 撤销 / 重做 / 序号 ─────────────

  function undo() {
    if (!ops.length) return;
    redoStack.push(ops.pop());
    redrawAnno();
    refreshHistoryButtons();
  }

  function redo() {
    if (!redoStack.length) return;
    ops.push(redoStack.pop());
    redrawAnno();
    refreshHistoryButtons();
  }

  function pushOp(op) {
    ops.push(op);
    redoStack = [];
    redrawAnno();
    refreshHistoryButtons();
  }

  function nextStepNumber() {
    let max = 0;
    for (const op of ops) if (op.type === 'step' && op.n > max) max = op.n;
    return max + 1;
  }

  function addStep(p) {
    const q = clampToSel(p);
    pushOp({
      type: 'step', x: q.x, y: q.y, n: nextStepNumber(), color,
      r: 13 * uiScale, size: 15 * uiScale,
    });
  }

  // ───────────── 文字输入 ─────────────

  function openTextEditor(p) {
    if (textCtx) commitText();
    const size = Math.round(textSize * uiScale); // 物理 px（字号来自工具浮层）
    const paddedSize = Math.max(size, 12);
    const x = clamp(p.x, sel.x, Math.max(sel.x, sel.x + sel.w - paddedSize * 2));
    const y = clamp(p.y, sel.y, Math.max(sel.y, sel.y + sel.h - paddedSize));
    textCtx = { x, y, size, color };
    textInput.value = '';
    textInput.style.left = `${x / uiScale}px`;
    textInput.style.top = `${y / uiScale}px`;
    textInput.style.fontSize = `${size / uiScale}px`;
    textInput.style.color = color;
    const maxW = Math.max(96, (sel.x + sel.w - x) / uiScale - 2);
    textInput.style.width = `${Math.min(280, maxW)}px`;
    textInput.style.height = `${Math.ceil(size * 1.35 / uiScale)}px`;
    textInput.classList.remove('hidden');
    hideMagnifier();
    hideToast();
    sideRail.classList.add('hidden');
    requestAnimationFrame(() => {
      textInput.focus();
      autoGrowText();
    });
  }

  function autoGrowText() {
    textInput.style.height = 'auto';
    textInput.style.height = `${Math.max(26, textInput.scrollHeight)}px`;
  }

  function commitText() {
    if (!textCtx) return;
    const ctx = textCtx;
    const value = textInput.value.replace(/\r/g, '');
    textCtx = null;
    textInput.classList.add('hidden');
    textInput.value = '';
    if (value.trim().length) {
      pushOp({ type: 'text', x: ctx.x, y: ctx.y, text: value, color: ctx.color, size: ctx.size });
    }
    if (selValid()) showToolbarPositioned();
  }

  function cancelText() {
    if (!textCtx) return;
    textCtx = null;
    textInput.classList.add('hidden');
    textInput.value = '';
    hideMagnifier();
    updateSideRail();
  }

  textInput.addEventListener('mousedown', (e) => e.stopPropagation());
  textInput.addEventListener('input', autoGrowText);
  textInput.addEventListener('blur', () => { if (textCtx) commitText(); });
  textInput.addEventListener('keydown', (e) => {
    e.stopPropagation();
    if (e.key === 'Escape') {
      e.preventDefault();
      cancelText();
    } else if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      commitText();
    }
  });

  // ───────────── 工具栏定位 ─────────────

  function hideToolbar() {
    toolbar.classList.add('hidden');
    closePopover();
    updateSideRail();
  }

  function showToolbarPositioned() {
    if (!selValid()) {
      hideToolbar();
      return;
    }
    toolbar.classList.remove('hidden');
    positionToolbar();
    refreshToolActive();
    updateSideRail();
  }

  function positionToolbar() {
    if (toolbar.classList.contains('hidden') || !selValid()) return;
    const vw = stage.clientWidth, vh = stage.clientHeight;
    const tw = toolbar.offsetWidth, th = toolbar.offsetHeight || 44;
    const base = defaultToolbarPos(tw, th);
    const left = clamp(base.left + toolbarOffset.dx, 8, Math.max(8, vw - tw - 8));
    const top = clamp(base.top + toolbarOffset.dy, 8, Math.max(8, vh - th - 8));
    toolbar.style.left = `${Math.round(left)}px`;
    toolbar.style.top = `${Math.round(top)}px`;
  }

  // ───────────── 鼠标 / 指针交互 ─────────────

  function toPhysical(e) {
    const r = stage.getBoundingClientRect();
    const sx = frameW / Math.max(1, r.width);
    const sy = frameH / Math.max(1, r.height);
    uiScale = sx;
    let x = clamp((e.clientX - r.left) * sx, 0, frameW);
    let y = clamp((e.clientY - r.top) * sy, 0, frameH);
    if (editBounds) {
      x = clamp(x, editBounds.x, editBounds.x + editBounds.width);
      y = clamp(y, editBounds.y, editBounds.y + editBounds.height);
    }
    return { x, y };
  }

  /** 侧边栏「重新框选」：清空当前选区与标注，回到等待拖选状态。 */
  function resetSelection() {
    if (!frameW) return;
    if (textCtx) cancelText();
    closePopover();
    sel = null;
    ops = [];
    redoStack = [];
    draft = null;
    mode = 'idle';
    dragStart = null;
    resizeHandle = null;
    origSel = null;
    clickCandidate = null;
    hoverWin = null;
    tool = null;
    toolbarOffset = { dx: 0, dy: 0 };
    hideToolbar();
    hideMagnifier();
    hideWinTip();
    sizeLabel.classList.add('hidden');
    sideRail.classList.add('hidden');
    emptyHint.classList.remove('hidden');
    redrawMask();
    redrawAnno();
    refreshToolActive();
    toast('拖动鼠标重新框选 · 单击窗口截整窗', 1500);
  }

  function selectAllScreen() {
    if (!frameW) return;
    if (editBounds && editBounds.width > 0 && editBounds.height > 0) {
      sel = {
        x: clamp(editBounds.x, 0, frameW),
        y: clamp(editBounds.y, 0, frameH),
        w: clamp(editBounds.width, 0, frameW),
        h: clamp(editBounds.height, 0, frameH),
      };
    } else {
      sel = { x: 0, y: 0, w: frameW, h: frameH };
    }
    ops = [];
    redoStack = [];
    draft = null;
    mode = 'idle';
    dragStart = null;
    clickCandidate = null;
    toolbarOffset = { dx: 0, dy: 0 };
    closePopover();
    hideWinHover();
    emptyHint.classList.add('hidden');
    redrawMask();
    redrawAnno();
    updateSizeLabel();
    showToolbarPositioned();
  }

  function ensureSelection() {
    if (selValid()) return true;
    if (!frameW || !frameH) return false;
    selectAllScreen();
    return true;
  }

  function startNewSelection(p) {
    if (editBounds) {
      p = {
        x: clamp(p.x, editBounds.x, editBounds.x + editBounds.width),
        y: clamp(p.y, editBounds.y, editBounds.y + editBounds.height),
      };
    }
    commitText();
    ops = [];
    redoStack = [];
    draft = null;
    clickCandidate = hoverWin ? { ...hoverWin } : null;
    hoverSeq++;
    clearTimeout(hoverTimer);
    hoverTimer = 0;
    hoverWin = null;
    hideWinTip();
    sel = { x: p.x, y: p.y, w: 0, h: 0 };
    dragStart = p;
    mode = 'select';
    toolbarOffset = { dx: 0, dy: 0 };
    closePopover();
    hideToolbar();
    hideMagnifier();
    sizeLabel.classList.add('hidden');
    emptyHint.classList.add('hidden');
    redrawMask();
    redrawAnno();
  }

  function onPointerDown(e) {
    if (e.button !== 0 || !frameW || busy) return;
    if (!popover.classList.contains('hidden')) {
      closePopover();
      return;
    }
    if (textCtx) {
      commitText();
      return;
    }
    const p = toPhysical(e);
    hideToast();
    if (selValid()) {
      const hName = hitHandle(p);
      if (hName) {
        mode = 'resize';
        resizeHandle = hName;
        origSel = { ...sel };
        dragStart = p;
        hideToolbar();
        hideMagnifier();
        redrawMask();
        return;
      }
      if (pointInSel(p)) {
        if (tool === 'text') {
          openTextEditor(p);
          return;
        }
        if (tool === 'step') {
          addStep(p);
          return;
        }
        if (tool === 'eraser') {
          mode = 'erase';
          dragStart = p;
          hideToolbar();
          hideMagnifier();
          eraseAt(p);
          redrawMask();
          return;
        }
        if (tool) {
          draft = makeDraft(tool, p);
          if (!draft) return;
          dragStart = p;
          mode = 'draw';
          hideToolbar();
          hideMagnifier();
          redrawMask();
          redrawAnno();
          return;
        }
        return; // 选区内、未选工具：不动作
      }
    }
    startNewSelection(p);
  }

  function makeDraft(type, p) {
    const q = clampToSel(p);
    const width = WIDTHS[widthIdx] * uiScale;
    switch (type) {
      case 'rect':
      case 'ellipse':
        return { type, x: q.x, y: q.y, w: 0, h: 0, color, width };
      case 'mosaic':
      case 'blur':
        return {
          type, x: q.x, y: q.y, w: 0, h: 0, color, width,
          block: Math.max(6, Math.round([8, 14, 22][widthIdx] * uiScale)),
        };
      case 'arrow':
      case 'line':
        return { type, x1: q.x, y1: q.y, x2: q.x, y2: q.y, color, width };
      case 'pen':
      case 'marker':
        return { type, points: [[q.x, q.y]], color, width };
      default:
        return null;
    }
  }

  function updateDraft(p) {
    if (!draft) return;
    const q = clampToSel(p);
    if (draft.type === 'arrow' || draft.type === 'line') {
      draft.x2 = q.x;
      draft.y2 = q.y;
    } else if (draft.points) {
      const last = draft.points[draft.points.length - 1];
      if (Math.hypot(q.x - last[0], q.y - last[1]) >= Math.max(1, uiScale * 0.7)) draft.points.push([q.x, q.y]);
    } else {
      const r = normalizeRect(dragStart, q);
      draft.x = r.x;
      draft.y = r.y;
      draft.w = r.w;
      draft.h = r.h;
    }
  }

  function finalizeDraft(d) {
    if (!d) return null;
    switch (d.type) {
      case 'rect':
      case 'ellipse':
        if (d.w < 2 || d.h < 2) return null;
        return { ...d };
      case 'mosaic':
      case 'blur':
        if (d.w < 4 || d.h < 4) return null;
        return {
          ...d,
          x: Math.round(d.x), y: Math.round(d.y),
          w: Math.max(1, Math.round(d.w)), h: Math.max(1, Math.round(d.h)),
        };
      case 'arrow':
      case 'line': {
        if (Math.hypot(d.x2 - d.x1, d.y2 - d.y1) < 3 * uiScale) return null;
        return { ...d };
      }
      case 'pen':
      case 'marker':
        if (!d.points || d.points.length < 2) return null;
        return { ...d, points: d.points.slice() };
      default:
        return null;
    }
  }

  function onPointerMove(e) {
    if (!frameW || busy) return;
    if (toolbarDrag) {
      toolbarOffset = {
        dx: toolbarDrag.startOffset.dx + (e.clientX - toolbarDrag.startX),
        dy: toolbarDrag.startOffset.dy + (e.clientY - toolbarDrag.startY),
      };
      positionToolbar();
      return;
    }
    if (e.target && e.target.closest && (e.target.closest('#toolbar') || e.target.closest('#popover') || e.target.closest('#side-rail'))) {
      hover.valid = false;
      hideMagnifier();
      return;
    }
    const p = toPhysical(e);
    hover = { x: p.x, y: p.y, valid: true };
    if (mode === 'select' && dragStart) {
      sel = normalizeRect(dragStart, p);
      redrawMask();
      updateSizeLabel();
    } else if (mode === 'resize' && dragStart) {
      applyResize(p);
      redrawMask();
      updateSizeLabel();
    } else if (mode === 'erase' && dragStart) {
      eraseAt(p);
    } else if (mode === 'draw' && draft) {
      updateDraft(p);
      redrawAnno();
    }
    updateMagnifier(e);

    if (mode === 'idle' && !selValid()) {
      if (hoverWin && !pointInRect(p, hoverWin)) {
        hoverWin = null;
        hideWinTip();
        redrawMask();
      }
      scheduleHoverQuery(p);
    }
  }

  function applyResize(p) {
    const s = origSel;
    let l = s.x, t = s.y, r = s.x + s.w, b = s.y + s.h;
    const h = resizeHandle || '';
    if (h.includes('w')) l = p.x;
    if (h.includes('e')) r = p.x;
    if (h.includes('n')) t = p.y;
    if (h.includes('s')) b = p.y;
    l = clamp(l, 0, frameW); r = clamp(r, 0, frameW);
    t = clamp(t, 0, frameH); b = clamp(b, 0, frameH);
    sel = { x: Math.min(l, r), y: Math.min(t, b), w: Math.abs(r - l), h: Math.abs(b - t) };
  }

  function scheduleHoverQuery(p) {
    const now = performance.now();
    if (now - lastHoverQueryAt >= 70) {
      runHoverQuery(p);
    } else if (!hoverTimer) {
      hoverTimer = setTimeout(() => {
        hoverTimer = 0;
        if (hover.valid && frameW && mode === 'idle' && !selValid() && !busy) {
          runHoverQuery({ x: hover.x, y: hover.y });
        }
      }, Math.max(16, 75 - (now - lastHoverQueryAt)));
    }
  }

  async function runHoverQuery(p) {
    lastHoverQueryAt = performance.now();
    const seq = ++hoverSeq;
    const gx = Math.round(p.x) + monX;
    const gy = Math.round(p.y) + monY;
    try {
      const hit = await invoke('window_at', { x: gx, y: gy });
      if (seq !== hoverSeq || mode !== 'idle' || selValid() || !frameW || busy) return;
      if (!hit) {
        if (hoverWin) { hoverWin = null; hideWinTip(); redrawMask(); }
        return;
      }
      const x = Math.max(0, hit.x - monX);
      const y = Math.max(0, hit.y - monY);
      const x2 = Math.min(frameW, hit.x - monX + hit.width);
      const y2 = Math.min(frameH, hit.y - monY + hit.height);
      if (x2 - x < 4 || y2 - y < 4) {
        hoverWin = null; hideWinTip(); redrawMask();
        return;
      }
      hoverWin = { x, y, w: x2 - x, h: y2 - y, title: hit.title || '' };
      redrawMask();
      updateWinTip();
    } catch (_) {
      /* 悬停识别失败不影响框选 */
    }
  }

  function onPointerUp(e) {
    if (toolbarDrag) {
      toolbarDrag = null;
      return;
    }
    if (e.button !== 0 || !frameW) return;
    if (mode === 'select') {
      const big = sel && (sel.w >= 3 || sel.h >= 3);
      if (big && sel && sel.w >= 3 && sel.h >= 3) {
        sel = roundSel(sel);
        mode = 'idle';
        dragStart = null;
        clickCandidate = null;
        emptyHint.classList.add('hidden');
        redrawMask();
        updateSizeLabel();
        showToolbarPositioned();
      } else if (clickCandidate && dragStart && pointInRect(dragStart, clickCandidate)) {
        // 单击（未拖动）→ 截鼠标下高亮的整个窗口
        sel = roundSel(clickCandidate);
        ops = [];
        redoStack = [];
        clickCandidate = null;
        dragStart = null;
        mode = 'idle';
        hideWinHover();
        emptyHint.classList.add('hidden');
        redrawMask();
        redrawAnno();
        updateSizeLabel();
        showToolbarPositioned();
      } else {
        sel = null;
        dragStart = null;
        clickCandidate = null;
        mode = 'idle';
        redrawMask();
        sizeLabel.classList.add('hidden');
        emptyHint.classList.remove('hidden');
      }
    } else if (mode === 'resize') {
      if (sel && sel.w >= 2 && sel.h >= 2) {
        sel = roundSel(sel);
      } else if (origSel) {
        sel = origSel;
      }
      mode = 'idle';
      dragStart = null;
      resizeHandle = null;
      origSel = null;
      redrawMask();
      redrawAnno();
      updateSizeLabel();
      showToolbarPositioned();
    } else if (mode === 'erase') {
      mode = 'idle';
      dragStart = null;
      redrawMask();
      showToolbarPositioned();
    } else if (mode === 'draw') {
      const op = finalizeDraft(draft);
      draft = null;
      dragStart = null;
      mode = 'idle';
      if (op) pushOp(op);
      redrawMask();
      redrawAnno();
      showToolbarPositioned();
    }
  }

  // ───────────── 导出 ─────────────

  async function buildPng(includeAnnotations = true) {
    const sx = Math.round(sel.x), sy = Math.round(sel.y);
    const sw = Math.max(1, Math.round(sel.w)), sh = Math.max(1, Math.round(sel.h));
    const out = document.createElement('canvas');
    out.width = sw;
    out.height = sh;
    const c = out.getContext('2d');
    c.drawImage(bgCanvas, sx, sy, sw, sh, 0, 0, sw, sh);
    if (includeAnnotations) {
      c.save();
      c.translate(-sx, -sy);
      for (const op of ops) drawOp(c, op);
      c.restore();
    }
    const blob = await new Promise((resolve, reject) => {
      out.toBlob((b) => (b ? resolve(b) : reject(new Error('生成 PNG 失败'))), 'image/png');
    });
    return new Uint8Array(await blob.arrayBuffer());
  }

  async function withExport(action) {
    if (busy || !frameW) return;
    if (textCtx) commitText();
    if (!ensureSelection()) return;
    busy = true;
    closePopover();
    sideRail.classList.add('hidden');
    hideMagnifier();
    hideToast();
    try {
      const png = await buildPng();
      await action(png);
    } catch (e) {
      console.error('export failed', e);
      toast('操作失败：' + errMsg(e), 2800);
    } finally {
      busy = false;
      updateSideRail();
    }
  }

  // 注意：这里刻意不绑定裸 Ctrl+C 作为复制快捷键。
  // 本机若同时运行带全局划词钩子的工具（如 SelectionCard），它会在任意拖拽结束后注入 Ctrl+C，
  // 若监听 Ctrl+C，用户刚框完就会被第三方注入事件“自动复制并关闭”。Enter 与工具栏按钮是显式意图。
  function confirmCopy() {
    if (busy || !frameW) return;
    return withExport(async (png) => {
      await invoke('copy_image', png);
      await rememberRegion();
      await invoke('complete_capture');
      await recordHistory(png);
    });
  }

  /** 旧版 OCR 结果兼容：合并相邻汉字间的空白，保留英文单词间隔（v0.6 起由 Rust 统一清洗）。 */
  function compactOcr(s) {
    let out = s;
    let prev;
    do {
      prev = out;
      out = out.replace(/([\u3400-\u9fff])[ \t]+([\u3400-\u9fff])/g, '$1$2');
    } while (out !== prev);
    out = out.replace(/([\u3400-\u9fff])[ \t]+([，。！？；：、）】》」』])/g, '$1$2');
    out = out.replace(/([，。！？；：、（【《「『])[ \t]+([\u3400-\u9fff])/g, '$1$2');
    return out;
  }

  /** 识别选区内的原始画面文字（不含标注层），打开可编辑/翻译的独立结果窗口。 */
  async function runOcr() {
    if (busy || !frameW) return;
    if (textCtx) commitText();
    if (!selValid()) { toast('请先框选要识别文字的区域'); return; }
    busy = true;
    closePopover();
    sideRail.classList.add('hidden');
    hideMagnifier();
    hideToast();
    try {
      const png = await buildPng(false);
      const state = await invoke('ocr_prepare', png);
      if (appSettings.ocrMode === 'copy' && state && !state.error && String(state.text || '').trim()) {
        await invoke('copy_text', { text: String(state.text).trim() });
        toast(`已复制 ${String(state.text).trim().length} 个字符 · 识别排版：${({ text: '普通文本', table: '表格 TSV', code: '代码' }[appSettings.ocrFormat] || '普通文本')}`, 1800);
        return;
      }
      await invoke('ocr_show');
      if (state && state.error) toast('OCR 失败：' + state.error, 3200);
      else if (!state || !String(state.text || '').trim()) toast('未识别到文字：可在 OCR 结果窗口重新识别或手动输入', 2800);
    } catch (e) {
      console.error('ocr failed', e);
      toast('打开 OCR 结果失败：' + errMsg(e), 3400);
    } finally {
      busy = false;
      updateSideRail();
    }
  }

  function scanFormatLabel(fmt) {
    return ({ QR_CODE: 'QR 二维码', DATA_MATRIX: 'Data Matrix', AZTEC: 'Aztec', PDF_417: 'PDF417', EAN_13: 'EAN-13', EAN_8: 'EAN-8', UPC_A: 'UPC-A', UPC_E: 'UPC-E', CODE_128: 'Code 128', CODE_39: 'Code 39', CODABAR: 'Codabar', ITF: 'ITF' })[fmt] || fmt;
  }

  async function runScan() {
    if (busy || !frameW) return;
    if (textCtx) commitText();
    if (!selValid()) { toast('请先框选包含二维码或条形码的区域'); return; }
    busy = true;
    closePopover();
    hideMagnifier();
    hideToast();
    try {
      const png = await buildPng(false);
      const codes = await invoke('scan_codes', png);
      if (!Array.isArray(codes) || !codes.length) {
        toast('未识别到二维码或条形码（可缩小选区后重试）', 2600);
        return;
      }
      const text = codes.map((c) => c.text).join('\n');
      await invoke('copy_text', { text });
      const first = codes[0];
      const preview = String(first.text).replace(/\s+/g, ' ').slice(0, 46);
      toast(`已复制 ${scanFormatLabel(first.format)}${codes.length > 1 ? ` 等 ${codes.length} 个码` : ''}：${preview}${String(first.text).length > 46 ? '…' : ''}`, 3200);
    } catch (e) {
      console.error('scan failed', e);
      toast('扫码失败：' + errMsg(e), 3000);
    } finally {
      busy = false;
      updateSideRail();
    }
  }

  async function runLongCapture() {
    if (busy || !frameW) return;
    if (textCtx) commitText();
    if (!selValid()) { toast('请先框选要向下滚动截取的区域（建议包含完整一屏内容）'); return; }
    const x = monX + Math.round(sel.x), y = monY + Math.round(sel.y);
    const width = Math.max(1, Math.round(sel.w)), height = Math.max(1, Math.round(sel.h));
    busy = true;
    closePopover();
    sideRail.classList.add('hidden');
    hideMagnifier();
    hideToast();
    let result = null;
    try {
      toast('准备滚动长截图：请勿移动或操作选区内页面…', 1800);
      const buf = await invoke('long_capture', { x, y, width, height });
      const arr = buf instanceof ArrayBuffer ? buf : (buf && buf.buffer ? buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength) : new Uint8Array(buf).buffer);
      result = new Uint8Array(arr);
    } catch (e) {
      console.error('long capture failed', e);
      busy = false;
      updateSideRail();
      toast('滚动长截图失败：' + errMsg(e), 3800);
      return;
    }
    try {
      historyRecorded = false;
      await recordHistory(result);
      try { await invoke('copy_image', result); } catch (e) { console.error('long copy failed', e); }
      await invoke('frontend_log', { message: `longshot: result ${result.length} PNG bytes saved to history` }).catch(() => {});
      await invoke('open_history_window');
    } catch (e) {
      console.error('long result handling failed', e);
    } finally {
      busy = false;
    }
  }

  async function repeatLastRegion() {
    if (busy || !frameW) return;
    if (!appSettings.lastRegion) { toast('还没有可重复的选区，请先复制、保存或贴图一次'); return; }
    busy = true;
    closePopover();
    hideMagnifier();
    try {
      await invoke('cancel_capture');
      await new Promise((r) => setTimeout(r, 260));
      await invoke('repeat_last_region');
    } catch (e) {
      console.error('repeat last failed', e);
      toast('无法重截上次区域：' + errMsg(e), 2600);
      await invoke('restore_capture_overlay').catch(() => {});
    } finally {
      busy = false;
    }
  }

  let cancelPending = false;
  async function cancelCapture() {
    if (cancelPending) return;
    cancelPending = true;
    try {
      await invoke('cancel_capture');
    } catch (e) {
      console.error('cancel failed', e);
    } finally {
      cancelPending = false;
    }
  }

  // ───────────── 键盘 ─────────────

  function moveSelection(dx, dy) {
    let nx = clamp(sel.x + dx, 0, frameW - sel.w);
    let ny = clamp(sel.y + dy, 0, frameH - sel.h);
    const ax = nx - sel.x, ay = ny - sel.y;
    if (!ax && !ay) return;
    sel = { ...sel, x: nx, y: ny };
    for (const op of ops) shiftOp(op, ax, ay);
    if (hoverWin) hoverWin = null;
    redrawMask();
    redrawAnno();
    updateSizeLabel();
    positionToolbar();
  }

  function resizeSelectionByKey(key) {
    let { x, y, w, h } = sel;
    const x2 = x + w, y2 = y + h;
    const s = 1;
    if (key === 'ArrowRight') w = Math.min(frameW - x, w + s);
    else if (key === 'ArrowLeft') w = Math.max(2, w - s);
    else if (key === 'ArrowDown') h = Math.min(frameH - y, h + s);
    else if (key === 'ArrowUp') h = Math.max(2, h - s);
    void x2; void y2;
    sel = { x, y, w, h };
    redrawMask();
    updateSizeLabel();
    positionToolbar();
  }

  function shiftOp(op, dx, dy) {
    switch (op.type) {
      case 'arrow':
      case 'line':
        op.x1 += dx; op.x2 += dx; op.y1 += dy; op.y2 += dy;
        break;
      case 'pen':
      case 'marker':
        for (const pt of op.points) { pt[0] += dx; pt[1] += dy; }
        break;
      default:
        if (typeof op.x === 'number') op.x += dx;
        if (typeof op.y === 'number') op.y += dy;
        break;
    }
  }

  function onKeyDown(e) {
    if (textCtx) return;
    if (e.isComposing) return;
    if (busy) {
      if (e.key === 'Escape') e.preventDefault();
      return;
    }

    // Esc 固定用于关闭浮层 / 取消截图，不参与自定义快捷键。
    if (e.key === 'Escape' || e.key === 'Esc') {
      e.preventDefault();
      if (!popover.classList.contains('hidden')) {
        closePopover();
        return;
      }
      cancelCapture();
      return;
    }

    const combo = shortcutComboFromEvent(e);
    // 裸 Ctrl+C 仍不绑定：兼容会注入 Ctrl+C 的全局划词工具。复制默认用 Enter / 工具栏。
    if (combo === 'Ctrl+C') return;
    const action = captureActionFor(combo);
    if (action) {
      e.preventDefault();
      runCaptureAction(action);
      return;
    }

    const key = e.key;
    if (typeof key === 'string' && key.startsWith('Arrow') && selValid()) {
      e.preventDefault();
      if (e.shiftKey) resizeSelectionByKey(key);
      else moveSelection(
        key === 'ArrowRight' ? 1 : key === 'ArrowLeft' ? -1 : 0,
        key === 'ArrowDown' ? 1 : key === 'ArrowUp' ? -1 : 0
      );
    }
  }

  // ───────────── 事件绑定与启动 ─────────────

  stage.addEventListener('mousedown', onPointerDown);
  window.addEventListener('mousemove', onPointerMove);
  window.addEventListener('mouseup', onPointerUp);
  window.addEventListener('keydown', onKeyDown);
  document.addEventListener('mouseleave', () => { hover.valid = false; hideMagnifier(); });
  stage.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    if (!frameW || busy) return;
    if (!popover.classList.contains('hidden')) { closePopover(); return; }
    if (textCtx) { cancelText(); return; }
    cancelCapture();
  });
  window.addEventListener('resize', () => {
    if (!frameW) return;
    measureScale();
    redrawMask();
    redrawAnno();
    updateSizeLabel();
    positionToolbar();
    updateWinTip();
  });

  (async () => {
    buildToolbar();
    try {
      applySettings(await invoke('get_settings'));
    } catch (e) {
      console.error('get_settings failed', e);
    }
    try {
      await listen('settings-changed', (event) => applySettings(event.payload));
    } catch (e) {
      console.error('listen settings-changed failed', e);
    }
    try {
      await listen('capture-ready', () => requestFrameLoad());
    } catch (e) {
      console.error('listen failed', e);
    }
    try {
      const active = await invoke('overlay_boot');
      if (active) requestFrameLoad();
    } catch (e) {
      console.error('overlay_boot failed', e);
    }
  })();
})();
