/* SnapCard 设置页：读取/保存 settings.json；每次修改立即调用 Rust 命令并即时生效。 */
(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  const $ = (id) => document.getElementById(id);
  const $$ = (sel) => Array.from(document.querySelectorAll(sel));

  const PAGES = {
    general: ['通用', '启动方式与托盘图标位置'],
    hotkeys: ['快捷键', '全局截图热键与截图 / 贴图操作快捷键'],
    capture: ['截图与取色', '放大镜、快捷键提示与默认取色格式'],
    annotate: ['标注默认值', '新截图开始时使用的颜色、线宽与文字字号'],
    save: ['保存与导出', '默认保存目录与自动保存行为'],
    history: ['历史记录', '最近截图的本机保留数量、目录与管理'],
  ocr: ['OCR 与翻译', 'PP-OCRv6 本机离线识别、OCR 结果窗口与翻译目标语言'],
    about: ['关于', '版本信息、数据目录与默认设置'],
  };

  // 动作 ID、显示名、说明必须与 Rust settings.rs 的 SHORTCUT_DEFAULTS 对齐。
  const SHORTCUT_GROUPS = [
    {
      id: 'capture',
      title: '截图操作',
      subtitle: '截图覆盖层激活时生效；与下方标注工具共用一个按键池，同一按键只能绑定一个动作',
      items: [
        ['copy', '复制并完成', '把选区与标注合成为 PNG 并复制到剪贴板'],
        ['save', '另存为 PNG / 自动保存', '开启自动保存且设了目录时直接写文件，否则弹出另存为窗口'],
        ['pin', '置顶贴图', '把合成图贴到屏幕上'],
        ['ocr', '识别选区文字（OCR）', '离线识别原始选区文字并打开结果窗口（可编辑、复制所选、重新识别与翻译）'],
        ['scan', '识别二维码 / 条形码', '离线解码选区内的 QR、Data Matrix、EAN/UPC、Code128 等；结果写入剪贴板'],
        ['hints', '显示 / 隐藏快捷键提示', '切换左下角快捷键提示面板'],
        ['full', '全屏选区', '选中整个屏幕'],
        ['pickColor', '复制光标处颜色值', '在放大镜取色时复制当前颜色文本'],
        ['cycleColor', '切换取色格式', '在 RGB / HEX / HSL 之间循环'],
        ['undo', '撤销', '撤销上一条标注操作'],
        ['redo', '重做', '重做刚撤销的标注操作'],
      ],
    },
    {
      id: 'tools',
      title: '标注工具',
      subtitle: '按对应按键直接切换到该工具（需要已有选区）；与上方截图操作共用按键池，不能重复',
      items: [
        ['tool.rect', '矩形', ''],
        ['tool.ellipse', '椭圆', ''],
        ['tool.arrow', '箭头', ''],
        ['tool.line', '直线', ''],
        ['tool.pen', '画笔', ''],
        ['tool.marker', '荧光笔', ''],
        ['tool.text', '文字', ''],
        ['tool.step', '序号', ''],
        ['tool.mosaic', '马赛克', ''],
        ['tool.blur', '模糊', ''],
        ['tool.eraser', '橡皮擦', ''],
      ],
    },
    {
      id: 'pin',
      title: '贴图窗口',
      subtitle: '仅当置顶贴图窗口获得焦点时生效，单独校验；可与截图快捷键相同（如 Ctrl+S）。Esc 与滚轮缩放保持固定',
      items: [
        ['pin.copy', '复制贴图图片', '把当前贴图窗口图像复制到剪贴板'],
        ['pin.save', '贴图另存为 PNG', '保存当前贴图窗口图像'],
      ],
    },
  ];

  const DEFAULTS = {
    copy: 'Enter', save: 'Ctrl+S', pin: 'Ctrl+T', ocr: 'O', scan: 'Q', hints: 'H', full: 'Ctrl+A',
    pickColor: 'C', cycleColor: 'Shift+C', undo: 'Ctrl+Z', redo: 'Ctrl+Y',
    'tool.rect': 'R', 'tool.ellipse': 'E', 'tool.arrow': 'A', 'tool.line': 'L', 'tool.pen': 'P',
    'tool.marker': 'M', 'tool.text': 'T', 'tool.step': 'N', 'tool.mosaic': 'B', 'tool.blur': 'U',
    'tool.eraser': 'X', 'pin.copy': 'Ctrl+C', 'pin.save': 'Ctrl+S',
  };
  const ACTION_LABELS = {};
  for (const g of SHORTCUT_GROUPS) for (const [action, label] of g.items) ACTION_LABELS[action] = label;
  ACTION_LABELS.__hotkey = '全局截图快捷键';
  ACTION_LABELS.__repeat = '重截上次区域';

  const GLOBAL_RESERVED = new Set([
    'Alt+Tab', 'Alt+F4', 'Ctrl+Esc', 'Ctrl+Shift+Esc', 'Ctrl+Alt+Delete',
    'Win+L', 'Win+D', 'Win+E', 'Win+I', 'Win+R', 'Win+X', 'Win+Tab', 'Win+A', 'Win+S', 'Win+P',
    'Win+PrintScreen', 'Shift+Win+S',
  ]);
  const MODIFIER_CODES = new Set([
    'ControlLeft', 'ControlRight', 'AltLeft', 'AltRight', 'ShiftLeft', 'ShiftRight',
    'MetaLeft', 'MetaRight', 'OSLeft', 'OSRight',
  ]);
  const CODE_KEYS = {
    Enter: 'Enter', NumpadEnter: 'Enter', Space: 'Space', Tab: 'Tab', Backspace: 'Backspace',
    Delete: 'Delete', Insert: 'Insert', Home: 'Home', End: 'End', PageUp: 'PageUp', PageDown: 'PageDown',
    Escape: 'Esc', PrintScreen: 'PrintScreen', Minus: 'Minus', Equal: 'Equal',
    BracketLeft: 'BracketLeft', BracketRight: 'BracketRight', Backslash: 'Backslash',
    Semicolon: 'Semicolon', Quote: 'Quote', Comma: 'Comma', Period: 'Period', Slash: 'Slash',
    Backquote: 'Backquote', ArrowUp: 'Up', ArrowDown: 'Down', ArrowLeft: 'Left', ArrowRight: 'Right',
  };
  const RESET_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 4v6h6"/><path d="M5.5 15a7.5 7.5 0 1 0 .6-6.8L4 10"/></svg>';

  let settings = null;
  let chain = Promise.resolve();
  let toastTimer = 0;
  let recording = null; // { scope: 'global' | 'action', action?: string, preview?: string, conflict?: boolean }

  function toast(msg, isError = false) {
    const el = $('toast');
    el.textContent = msg;
    el.classList.toggle('err', isError);
    el.classList.add('show');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove('show'), isError ? 3600 : 2200);
  }

  function setStatus(text, kind = 'ok') {
    $('statusText').textContent = text;
    const el = $('saveStatus');
    el.classList.remove('ok', 'busy', 'err');
    el.classList.add(kind);
  }

  function escapeHtml(s) {
    return String(s).replace(/[&<>"']/g, (ch) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[ch]));
  }

  function pretty(combo) {
    return String(combo || '').split('+').filter(Boolean).join(' + ');
  }

  function chordHtml(combo) {
    const parts = String(combo || '').split('+').filter(Boolean);
    if (!parts.length) return '<span class="rec-state">未设置</span>';
    return `<span class="chord">${parts.map((p, i) => `${i ? '<i>+</i>' : ''}<kbd${p.length > 1 ? ' class="wide"' : ''}>${escapeHtml(p)}</kbd>`).join('')}</span>`;
  }

  function shortcutsFor() {
    return { ...DEFAULTS, ...((settings && settings.shortcuts) || {}) };
  }

  function currentCombo(scope, action) {
    if (scope === 'global') return settings ? settings.hotkey : 'F1';
    return shortcutsFor()[action] || '';
  }

  // ───────── 录制与校验（与后端 settings.rs 规则一致） ─────────
  function keyFromCode(e) {
    const code = e.code || '';
    if (/^Key[A-Z]$/.test(code)) return code.slice(3);
    if (/^Digit[0-9]$/.test(code)) return code.slice(5);
    if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
    if (CODE_KEYS[code]) return CODE_KEYS[code];
    const key = e.key || '';
    if (key === ' ' || key === 'Spacebar') return 'Space';
    if (key === 'Escape') return 'Esc';
    if (/^F\d+$/.test(key)) return key.toUpperCase();
    if (key.length === 1) {
      const up = key.toUpperCase();
      if (/[A-Z0-9]/.test(up)) return up;
    }
    return '';
  }

  function comboFromEvent(e) {
    if (MODIFIER_CODES.has(e.code)) return '';
    const key = keyFromCode(e);
    if (!key) return '';
    const mods = [];
    if (e.ctrlKey) mods.push('Ctrl');
    if (e.altKey) mods.push('Alt');
    if (e.shiftKey) mods.push('Shift');
    if (e.metaKey) mods.push('Win');
    return mods.concat(key).join('+');
  }

  function modifierPreview(e) {
    const mods = [];
    if (e.ctrlKey) mods.push('Ctrl');
    if (e.altKey) mods.push('Alt');
    if (e.shiftKey) mods.push('Shift');
    if (e.metaKey) mods.push('Win');
    return mods.length ? `${mods.join(' + ')} + …` : '按下新组合键…';
  }

  function parseCombo(combo) {
    const parts = String(combo || '').split('+').filter(Boolean);
    const mods = { ctrl: false, alt: false, shift: false, win: false };
    let key = '';
    for (const part of parts) {
      switch (part.toLowerCase()) {
        case 'ctrl': mods.ctrl = true; break;
        case 'alt': mods.alt = true; break;
        case 'shift': mods.shift = true; break;
        case 'win': mods.win = true; break;
        default:
          if (key) return null;
          key = part;
      }
    }
    if (!key) return null;
    return { mods, key, upper: key.toUpperCase() };
  }

  function isFunctionOrPrint(upper) {
    if (upper === 'PRINTSCREEN') return true;
    const m = /^F(\d+)$/.exec(upper);
    return !!m && Number(m[1]) >= 1 && Number(m[1]) <= 24;
  }

  function isGlobalValid(combo) {
    const p = parseCombo(combo);
    if (!p || GLOBAL_RESERVED.has(combo)) return false;
    if (isFunctionOrPrint(p.upper)) return true;
    const count = [p.mods.ctrl, p.mods.alt, p.mods.shift, p.mods.win].filter(Boolean).length;
    return count >= 2 && (p.mods.ctrl || p.mods.alt || p.mods.win);
  }

  function isActionValid(action, combo) {
    const p = parseCombo(combo);
    if (!p || p.mods.win) return false;
    if (['ESC', 'TAB', 'UP', 'DOWN', 'LEFT', 'RIGHT'].includes(p.upper)) return false;
    if (!action.startsWith('pin.') && combo === 'Ctrl+C') return false;
    return true;
  }

  function globalInvalidReason(combo) {
    const p = parseCombo(combo);
    if (!p) return '无法识别这个组合键，请重试。';
    if (GLOBAL_RESERVED.has(combo)) return `${pretty(combo)} 是系统保留组合，不能作为全局截图热键。`;
    return `不能使用 ${pretty(combo)}：全局截图热键须为 F1–F24 / Print Screen，或带 Ctrl / Alt / Win 的至少两个修饰键的组合。`;
  }

  function actionInvalidReason(action, combo) {
    const p = parseCombo(combo);
    if (!p) return '无法识别这个组合键，请重试。';
    if (p.mods.win) return '动作快捷键不支持 Win 键（页面内收不到可靠的 Win 组合键）。';
    if (p.upper === 'ESC') return 'Esc 固定用于取消截图 / 关闭浮层，不能改绑。';
    if (p.upper === 'TAB') return 'Tab 保留用于界面焦点切换，不能作为动作快捷键。';
    if (['UP', 'DOWN', 'LEFT', 'RIGHT'].includes(p.upper)) return '方向键固定用于移动 / 调整选区（Shift 调整大小），不能改绑。';
    if (!action.startsWith('pin.') && combo === 'Ctrl+C') {
      return '截图层刻意保留 Ctrl+C 不绑定，避免与全局划词工具注入的 Ctrl+C 串扰；贴图窗口的 Ctrl+C 可单独设置。';
    }
    return '这个组合键不能用于当前动作，请换一个。';
  }

  function conflictForAction(action, combo) {
    const sc = shortcutsFor();
    const pinScope = action.startsWith('pin.');
    for (const a of Object.keys(DEFAULTS)) {
      if (a === action || a.startsWith('pin.') !== pinScope) continue;
      if ((sc[a] ?? DEFAULTS[a]) === combo) return a;
    }
    return '';
  }

  function conflictForGlobal(combo, field = 'hotkey') {
    if (field !== 'hotkey' && settings.hotkey === combo) return '__hotkey';
    if (field !== 'repeat' && settings.repeatHotkey === combo) return '__repeat';
    const sc = shortcutsFor();
    for (const a of Object.keys(DEFAULTS)) {
      if ((sc[a] ?? DEFAULTS[a]) === combo) return a;
    }
    return '';
  }

  function setShortcutFeedback(msg = '', kind = '') {
    const el = $('shortcutFeedback');
    el.textContent = msg;
    el.className = 'shortcut-message-foot' + (kind ? ' ' + kind : '');
  }

  // ───────── 快捷键页渲染 ─────────
  function buildShortcutGroups() {
    $('shortcutGroups').innerHTML = SHORTCUT_GROUPS.map((g) => `
      <div class="card shortcut-group" data-group="${g.id}">
        <div class="shortcut-group-head">
          <div>
            <div class="shortcut-group-title">${g.title}</div>
            <div class="shortcut-group-sub">${g.subtitle}</div>
          </div>
        </div>
        <div class="shortcut-rows">
          ${g.items.map(([action, label, hint]) => `
            <div class="shortcut-row" data-row="${action}">
              <div class="kr-text">
                <div class="kr-label">${label}</div>
                ${hint ? `<div class="kr-hint">${hint}</div>` : ''}
              </div>
              <div class="kr-actions">
                <button type="button" class="key-recorder" data-action="${action}" title="点击修改「${label}」的快捷键"></button>
                <button type="button" class="key-reset" data-reset-action="${action}" title="恢复默认 ${escapeHtml(pretty(DEFAULTS[action]))}">${RESET_ICON}</button>
              </div>
            </div>`).join('')}
        </div>
      </div>`).join('');
  }

  function activeRecorderButton() {
    if (!recording) return null;
    if (recording.scope === 'global') return $('globalHotkeyBtn');
    if (recording.scope === 'repeat') return $('repeatHotkeyBtn');
    return document.querySelector(`#shortcutGroups .key-recorder[data-action="${recording.action}"]`);
  }

  function paintRecorder(btn, recordingHere) {
    if (recordingHere) {
      btn.classList.add('recording');
      btn.classList.toggle('conflict', !!recording.conflict);
      btn.innerHTML = `<span class="rec-state">${escapeHtml(recording.preview || '按下新组合键…')}</span>`;
    } else {
      btn.classList.remove('recording', 'conflict');
    }
  }

  function renderShortcuts() {
    if (!settings) return;
    const sc = shortcutsFor();

    const gb = $('globalHotkeyBtn');
    const globalRecording = !!(recording && recording.scope === 'global');
    if (globalRecording) {
      paintRecorder(gb, true);
    } else {
      paintRecorder(gb, false);
      gb.innerHTML = `${chordHtml(settings.hotkey)}<span class="rec-state">点击修改</span>`;
      gb.title = '点击后按下新的全局截图快捷键';
    }
    $('globalHotkeyReset').disabled = settings.hotkey === 'F1';
    $('sideHotkey').textContent = settings.hotkey || 'F1';
    const rb = $('repeatHotkeyBtn');
    const repeatRecording = !!(recording && recording.scope === 'repeat');
    if (rb) {
      if (repeatRecording) paintRecorder(rb, true);
      else {
        paintRecorder(rb, false);
        rb.innerHTML = `${chordHtml(settings.repeatHotkey || '')}<span class="rec-state">点击修改</span>`;
        rb.title = '点击后按下新的重截上次区域快捷键';
        $('repeatHotkeyReset').disabled = settings.repeatHotkey === 'F3';
      }
    }

    $$('#shortcutGroups .key-recorder').forEach((btn) => {
      const action = btn.dataset.action;
      const recHere = !!(recording && recording.scope === 'action' && recording.action === action);
      if (recHere) {
        paintRecorder(btn, true);
      } else {
        paintRecorder(btn, false);
        const combo = sc[action] || '';
        btn.innerHTML = chordHtml(combo);
        btn.title = `点击修改「${ACTION_LABELS[action]}」的快捷键`;
      }
      const reset = document.querySelector(`#shortcutGroups .key-reset[data-reset-action="${action}"]`);
      if (reset) reset.disabled = (sc[action] || '') === DEFAULTS[action];
    });
  }

  function startRecording(scope, action) {
    recording = { scope, action: action || null, preview: '', conflict: false };
    const label = scope === 'global' ? '全局截图快捷键' : scope === 'repeat' ? '「重截上次区域」' : `「${ACTION_LABELS[action]}」`;
    setShortcutFeedback(`正在录制${label}：请直接按下新组合键，按 Esc 取消。`);
    renderShortcuts();
    const btn = activeRecorderButton();
    if (btn) btn.focus({ preventScroll: true });
  }

  function stopRecording() {
    recording = null;
  }

  function onRecorderKeyDown(e) {
    if (!recording) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.stopImmediatePropagation) e.stopImmediatePropagation();
    if (e.repeat) return;

    if (e.code === 'Escape' || e.key === 'Escape' || e.key === 'Esc') {
      stopRecording();
      setShortcutFeedback('已取消录制。');
      renderShortcuts();
      return;
    }

    if (MODIFIER_CODES.has(e.code)) {
      recording.preview = modifierPreview(e);
      recording.conflict = false;
      const btn = activeRecorderButton();
      if (btn) paintRecorder(btn, true);
      return;
    }

    const combo = comboFromEvent(e);
    const btn = activeRecorderButton();
    if (!combo) {
      recording.preview = '不支持的按键，请重试';
      recording.conflict = true;
      if (btn) paintRecorder(btn, true);
      return;
    }

    if (recording.scope === 'global' || recording.scope === 'repeat') {
      if (!isGlobalValid(combo)) {
        const msg = globalInvalidReason(combo);
        recording.preview = '无效组合，请重试';
        recording.conflict = true;
        if (btn) paintRecorder(btn, true);
        setShortcutFeedback(msg, 'err');
        return;
      }
      const conflict = conflictForGlobal(combo, recording.scope);
      if (conflict) {
        const msg = `${pretty(combo)} 已被「${ACTION_LABELS[conflict]}」占用，请换一个组合。`;
        recording.preview = '已被占用，请重试';
        recording.conflict = true;
        if (btn) paintRecorder(btn, true);
        setShortcutFeedback(msg, 'err');
        return;
      }
      const next = combo;
      const isRepeat = recording.scope === 'repeat';
      stopRecording();
      setShortcutFeedback(`${isRepeat ? '重截上次区域快捷键' : '全局截图快捷键'}已改为 ${pretty(next)}。`, 'ok');
      renderShortcuts();
      queuePersist(isRepeat ? { repeatHotkey: next } : { hotkey: next });
      toast(`${isRepeat ? '重截上次区域' : '截图'}快捷键已改为 ${pretty(next)}`);
      return;
    }

    const action = recording.action;
    if (!isActionValid(action, combo)) {
      const msg = actionInvalidReason(action, combo);
      recording.preview = '无效组合，请重试';
      recording.conflict = true;
      if (btn) paintRecorder(btn, true);
      setShortcutFeedback(msg, 'err');
      return;
    }
    const conflict = conflictForAction(action, combo);
    if (conflict) {
      const msg = `${pretty(combo)} 已被「${ACTION_LABELS[conflict]}」占用，请换一个组合。`;
      recording.preview = '已被占用，请重试';
      recording.conflict = true;
      if (btn) paintRecorder(btn, true);
      setShortcutFeedback(msg, 'err');
      return;
    }
    const next = { ...shortcutsFor(), [action]: combo };
    stopRecording();
    setShortcutFeedback(`「${ACTION_LABELS[action]}」的快捷键已改为 ${pretty(combo)}。`, 'ok');
    renderShortcuts();
    queuePersist({ shortcuts: next });
    toast(`「${ACTION_LABELS[action]}」已改为 ${pretty(combo)}`);
  }

  function resetShortcut(scope, action) {
    stopRecording();
    const def = scope === 'global' ? 'F1' : scope === 'repeat' ? 'F3' : DEFAULTS[action];
    const conflict = scope === 'global' || scope === 'repeat' ? conflictForGlobal(def, scope) : conflictForAction(action, def);
    if (conflict) {
      const msg = `默认 ${pretty(def)} 目前被「${ACTION_LABELS[conflict]}」占用，请先修改或恢复该动作。`;
      setShortcutFeedback(msg, 'err');
      renderShortcuts();
      toast(msg, true);
      return;
    }
    renderShortcuts();
    if (scope === 'global') {
      if (settings.hotkey === 'F1') return;
      setShortcutFeedback('全局截图快捷键已恢复为 F1。', 'ok');
      queuePersist({ hotkey: 'F1' });
     toast('已恢复默认：F1');
    } else if (scope === 'repeat') {
      if (settings.repeatHotkey === 'F3') return;
      setShortcutFeedback('重截上次区域快捷键已恢复为 F3。', 'ok');
      queuePersist({ repeatHotkey: 'F3' });
      toast('已恢复默认：F3');
    } else {
      if ((shortcutsFor()[action] || '') === def) return;
      setShortcutFeedback(`「${ACTION_LABELS[action]}」已恢复为 ${pretty(def)}。`, 'ok');
      queuePersist({ shortcuts: { ...shortcutsFor(), [action]: def } });
      toast(`已恢复默认：${pretty(def)}`);
    }
  }

  // ───────── 常规设置渲染与保存 ─────────
  let historyCount = null;
  let historyCountSeq = 0;

  async function refreshHistoryCount() {
    const seq = ++historyCountSeq;
    try {
      const items = await invoke('list_history');
      if (seq !== historyCountSeq) return;
      historyCount = Array.isArray(items) ? items.length : 0;
    } catch (_) {
      if (seq === historyCountSeq) historyCount = null;
    }
    const countEl = $('historyCount');
    if (countEl) countEl.textContent = historyCount === null ? '—' : String(historyCount);
    const clearBtn = $('clearHistoryBtn');
    if (clearBtn) clearBtn.disabled = !historyCount;
  }

  function renderHistorySettings() {
    $('historyEnabled').checked = settings.historyEnabled !== false;
    $('historyLimit').value = String(settings.historyLimit || 30);
    const dir = String(settings.historyDir || '').trim();
    const el = $('historyDir');
    el.textContent = dir || '默认历史目录';
    el.title = dir || '默认历史目录';
    el.classList.toggle('empty', !dir);
    $('clearHistoryDir').disabled = false;
    $('historyCount').textContent = historyCount === null ? '—' : String(historyCount);
    $('clearHistoryBtn').disabled = !historyCount;
  }

  function render() {
    if (!settings) return;
    $('autoStart').checked = !!settings.autoStart;
    $('trayPinned').checked = !!settings.trayPinned;

    $('showMagnifier').checked = !!settings.showMagnifier;
    $('showHints').checked = !!settings.showHints;
    $('colorFormat').value = String(settings.colorFormat);

    $$('#swatches .swatch').forEach((b) => {
      const on = b.dataset.color.toUpperCase() === String(settings.defaultColor).toUpperCase();
      b.classList.toggle('active', on);
      b.setAttribute('aria-pressed', on ? 'true' : 'false');
    });
    $$('#widthSeg button').forEach((b) => {
      const on = Number(b.dataset.width) === Number(settings.defaultWidth);
      b.classList.toggle('active', on);
      b.setAttribute('aria-pressed', on ? 'true' : 'false');
    });
    $$('#sizeSeg button').forEach((b) => {
      const on = Number(b.dataset.size) === Number(settings.textSize);
      b.classList.toggle('active', on);
      b.setAttribute('aria-pressed', on ? 'true' : 'false');
    });

    const dir = settings.saveDir || '';
    const dirEl = $('saveDir');
    dirEl.textContent = dir || '未设置（每次弹出另存为窗口）';
    dirEl.title = dir;
    dirEl.classList.toggle('empty', !dir);
    $('clearDir').disabled = false;
    $('autoSave').checked = !!settings.autoSave;
    $('translateTarget').value = settings.translateTarget || 'zh-CN';
    $('saveWorkbench').checked = !!settings.saveWorkbench;
    $('saveWorkbenchShowResult').checked = settings.saveWorkbenchShowResult !== false;
    $('copyAfterSave').checked = settings.copyAfterSave !== false;
    $('screenshotDelay').value = String([0, 3, 5, 10].includes(Number(settings.screenshotDelay)) ? Number(settings.screenshotDelay) : 0);
    $('imageFormat').value = ['png', 'jpeg', 'webp'].includes(settings.imageFormat) ? settings.imageFormat : 'png';
    $('imageQuality').value = String(settings.imageQuality || 90);
    $('beautyEnabled').checked = !!settings.beautyEnabled;
    $('beautyPadding').value = String(settings.beautyPadding || 32);
    $('beautyRadius').value = String(settings.beautyRadius ?? 16);
    $('beautyShadow').checked = settings.beautyShadow !== false;
    $('beautyGradient').value = settings.beautyGradient || 'aurora';
    $('beautyWatermark').checked = settings.beautyWatermark !== false;
    $('ocrMode').value = settings.ocrMode === 'copy' ? 'copy' : 'window';
    $('ocrFormat').value = ['text', 'table', 'code'].includes(settings.ocrFormat) ? settings.ocrFormat : 'text';
    renderHistorySettings();

    const note = $('autoSaveText');
    const saveKey = pretty(shortcutsFor().save || 'Ctrl+S');
    const copyNote = settings.copyAfterSave !== false ? ' 保存成功后会同时把最终成图复制到剪贴板，可直接粘贴。' : '';
    if (settings.saveWorkbench) {
      note.innerHTML = `保存工作台已开启：按 <b>${escapeHtml(saveKey)}</b> 打开带预览、尺寸与体积预估的保存窗口；保存成功后${settings.saveWorkbenchShowResult !== false ? '显示完成页' : '自动关闭并完成'}。${settings.autoSave ? '静默保存设置保留但不覆盖工作台。' : ''}${copyNote}`;
    } else if (settings.autoSave && dir) {
      note.innerHTML = `自动保存已开启：按 <b>${escapeHtml(saveKey)}</b> 会直接写入默认目录，不再弹出保存窗口；重名文件自动追加序号。${copyNote}`;
    } else if (settings.autoSave && !dir) {
      note.innerHTML = `自动保存已开启，但还没有选择目录：<b>${escapeHtml(saveKey)}</b> 会回退到另存为窗口；先点「选择目录…」即可生效。${copyNote}`;
    } else {
      note.innerHTML = `未开启自动保存：<b>${escapeHtml(saveKey)}</b> 会弹出另存为窗口（若设置了目录，则从该目录开始）。${copyNote}`;
    }

    renderShortcuts();
  }

  function queuePersist(patch) {
    settings = { ...settings, ...patch };
    render();
    chain = chain.then(async () => {
      setStatus('正在保存…', 'busy');
      try {
        const saved = await invoke('update_settings', { settings });
        settings = saved;
        render();
        setStatus('已自动保存', 'ok');
        if ('historyLimit' in patch || 'historyDir' in patch || 'historyEnabled' in patch) {
          await refreshHistoryCount();
        }
      } catch (err) {
        setStatus('保存失败', 'err');
        toast('保存失败：' + (err && err.message ? err.message : String(err)), true);
        try {
          settings = await invoke('get_settings');
          render();
        } catch (_) { /* ignore */ }
      }
    });
    return chain;
  }

  function bindTabs() {
    $$('.nav-item').forEach((btn) => {
      btn.addEventListener('click', () => {
        const tab = btn.dataset.tab;
        if (recording) {
          stopRecording();
          setShortcutFeedback('');
        }
        $$('.nav-item').forEach((b) => b.classList.toggle('active', b === btn));
        $$('.panel').forEach((p) => { p.hidden = p.dataset.panel !== tab; });
        const [title, desc] = PAGES[tab] || PAGES.general;
        $('pageTitle').textContent = title;
        $('pageDesc').textContent = desc;
        $('content').scrollTop = 0;
        if (tab === 'history') refreshHistoryCount();
      });
    });
  }

  function bindControls() {
    $('autoStart').addEventListener('change', (e) => queuePersist({ autoStart: e.target.checked }));
    $('trayPinned').addEventListener('change', (e) => queuePersist({ trayPinned: e.target.checked }));
    $('showMagnifier').addEventListener('change', (e) => queuePersist({ showMagnifier: e.target.checked }));
    $('showHints').addEventListener('change', (e) => queuePersist({ showHints: e.target.checked }));
    $('colorFormat').addEventListener('change', (e) => queuePersist({ colorFormat: Number(e.target.value) }));
    $('autoSave').addEventListener('change', (e) => queuePersist({ autoSave: e.target.checked }));
    $('saveWorkbench').addEventListener('change', (e) => queuePersist({ saveWorkbench: e.target.checked }));
    $('saveWorkbenchShowResult').addEventListener('change', (e) => queuePersist({ saveWorkbenchShowResult: e.target.checked }));
    $('copyAfterSave').addEventListener('change', (e) => queuePersist({ copyAfterSave: e.target.checked }));
    $('translateTarget').addEventListener('change', (e) => queuePersist({ translateTarget: e.target.value }));
    $('screenshotDelay').addEventListener('change', (e) => queuePersist({ screenshotDelay: Number(e.target.value) }));
    $('imageFormat').addEventListener('change', (e) => queuePersist({ imageFormat: e.target.value }));
    $('ocrMode').addEventListener('change', (e) => queuePersist({ ocrMode: e.target.value }));
    $('ocrFormat').addEventListener('change', (e) => queuePersist({ ocrFormat: e.target.value }));
    $('beautyEnabled').addEventListener('change', (e) => queuePersist({ beautyEnabled: e.target.checked }));
    $('beautyShadow').addEventListener('change', (e) => queuePersist({ beautyShadow: e.target.checked }));
    $('beautyGradient').addEventListener('change', (e) => queuePersist({ beautyGradient: e.target.value }));
    $('beautyWatermark').addEventListener('change', (e) => queuePersist({ beautyWatermark: e.target.checked }));
    const numberBinding = (id, key, min, max, fallback) => {
      $(id).addEventListener('change', (e) => {
        let n = Number.parseInt(e.target.value, 10);
        if (!Number.isFinite(n)) n = fallback;
        n = Math.min(max, Math.max(min, n));
        e.target.value = String(n);
        queuePersist({ [key]: n });
      });
    };
    numberBinding('imageQuality', 'imageQuality', 20, 100, 90);
    numberBinding('beautyPadding', 'beautyPadding', 8, 96, 32);
    numberBinding('beautyRadius', 'beautyRadius', 0, 64, 16);
    $('repeatNowBtn').addEventListener('click', async () => {
      try { await invoke('repeat_last_capture'); window.close(); }
      catch (e) { toast('无法重截：' + (e && e.message ? e.message : String(e)), true); }
    });
    $('historyEnabled').addEventListener('change', (e) => queuePersist({ historyEnabled: e.target.checked }));
    $('historyLimit').addEventListener('change', (e) => {
      let n = Number.parseInt(e.target.value, 10);
      if (!Number.isFinite(n)) n = 30;
      n = Math.min(200, Math.max(1, n));
      e.target.value = String(n);
      queuePersist({ historyLimit: n });
    });
    $('pickHistoryDir').addEventListener('click', async () => {
      try {
        const picked = await invoke('pick_history_folder', { current: settings.historyDir || '' });
        if (picked) {
          await queuePersist({ historyDir: picked });
          await refreshHistoryCount();
          toast('历史保存目录已更新');
        }
      } catch (err) {
        toast('选择历史目录失败：' + String(err), true);
      }
    });
    $('clearHistoryDir').addEventListener('click', async () => {
      await queuePersist({ historyDir: '' });
      await refreshHistoryCount();
      toast('历史目录已恢复默认位置');
    });
    $('openHistoryBtn').addEventListener('click', async () => {
      try { await invoke('open_history_window'); } catch (err) { toast('打开历史记录失败：' + String(err), true); }
    });
    $('openHistoryDirBtn').addEventListener('click', async () => {
      try { await invoke('open_history_dir'); } catch (err) { toast('打开历史目录失败：' + String(err), true); }
    });
    $('clearHistoryBtn').addEventListener('click', async () => {
      if (!historyCount) return;
      if (!window.confirm(`清空全部 ${historyCount} 张历史截图？\n只删除历史索引中记录的 PNG 和缩略图，无法恢复；不会动目录里的其它文件。`)) return;
      try {
        const n = await invoke('clear_history');
        await refreshHistoryCount();
        toast(`已清空 ${n} 张历史截图`);
      } catch (err) {
        toast('清空历史记录失败：' + String(err), true);
      }
    });

    $$('#swatches .swatch').forEach((b) => {
      b.addEventListener('click', () => queuePersist({ defaultColor: b.dataset.color }));
    });
    $$('#widthSeg button').forEach((b) => {
      b.addEventListener('click', () => queuePersist({ defaultWidth: Number(b.dataset.width) }));
    });
    $$('#sizeSeg button').forEach((b) => {
      b.addEventListener('click', () => queuePersist({ textSize: Number(b.dataset.size) }));
    });

    // 快捷键页：全局录制按钮 / 动作录制按钮 / 恢复默认
    $('globalHotkeyBtn').addEventListener('click', () => {
      if (recording && recording.scope === 'global') {
        stopRecording();
        setShortcutFeedback('已取消录制。');
        renderShortcuts();
      } else {
        startRecording('global');
      }
    });
    $('globalHotkeyReset').addEventListener('click', () => resetShortcut('global'));
    $('repeatHotkeyBtn').addEventListener('click', () => {
      if (recording && recording.scope === 'repeat') {
        stopRecording(); setShortcutFeedback('已取消录制。'); renderShortcuts();
      } else { startRecording('repeat'); }
    });
    $('repeatHotkeyReset').addEventListener('click', () => resetShortcut('repeat'));
    $('shortcutGroups').addEventListener('click', (e) => {
      const rec = e.target.closest('button.key-recorder[data-action]');
      if (rec) {
        const action = rec.dataset.action;
        if (recording && recording.scope === 'action' && recording.action === action) {
          stopRecording();
          setShortcutFeedback('已取消录制。');
          renderShortcuts();
        } else {
          startRecording('action', action);
        }
        return;
      }
      const reset = e.target.closest('button.key-reset[data-reset-action]');
      if (reset) resetShortcut('action', reset.dataset.resetAction);
    });
    window.addEventListener('keydown', onRecorderKeyDown, true);
    window.addEventListener('blur', () => {
      if (!recording) return;
      stopRecording();
      setShortcutFeedback('录制已取消（窗口失去焦点）。');
      renderShortcuts();
    });

    $('pickDir').addEventListener('click', async () => {
      try {
        const picked = await invoke('pick_folder', { current: settings.saveDir || '' });
        if (picked) {
          await queuePersist({ saveDir: picked });
          toast('默认保存目录已更新');
        }
      } catch (err) {
        toast('选择目录失败：' + String(err), true);
      }
    });
    $('clearDir').addEventListener('click', () => {
      queuePersist({ saveDir: '' });
      toast('已恢复到安装盘默认保存目录');
    });

    $('openDataDir').addEventListener('click', async () => {
      try { await invoke('open_data_dir'); } catch (err) { toast('打开数据目录失败：' + String(err), true); }
    });

    $('resetAll').addEventListener('click', () => {
      if (recording) {
        stopRecording();
      }
      setShortcutFeedback('');
      chain = chain.then(async () => {
        setStatus('正在恢复…', 'busy');
        try {
          settings = await invoke('reset_settings');
          render();
          setStatus('已自动保存', 'ok');
          await refreshHistoryCount();
          toast('已恢复默认设置');
        } catch (err) {
          setStatus('保存失败', 'err');
          toast('恢复默认失败：' + String(err), true);
        }
      });
    });

    const close = async () => {
      try { await invoke('close_settings'); } catch (_) { try { window.close(); } catch (__) { /* ignore */ } }
    };
    $('closeBtn').addEventListener('click', close);
    window.addEventListener('keydown', (e) => {
      if (recording) return; // 录制时 Esc 只取消录制，不关闭设置窗口
      if (e.key === 'Escape') close();
    });
  }

  let updateBusy = false;
  let lastUpdateStatus = null;

  function renderUpdateStatus(st) {
    lastUpdateStatus = st || null;
    const status = $('updateStatus');
    const meta = $('updateMeta');
    const notes = $('updateNotes');
    const actions = $('updateActions');
    const download = $('downloadUpdateBtn');
    const install = $('installUpdateBtn');
    const verified = $('updateVerified');
    if (!status) return;
    status.className = 'update-status';
    meta.textContent = '';
    notes.hidden = true;
    notes.textContent = '';
    actions.hidden = true;
    download.hidden = false;
    install.hidden = true;
    verified.hidden = true;
    download.disabled = updateBusy;
    $('checkUpdateBtn').disabled = updateBusy;
    if (!st) {
      status.textContent = '尚未检查更新';
      return;
    }
    const parts = [`当前 v${st.current_version || ''}`];
    if (st.checked_at) parts.push(`检查于 ${new Date(st.checked_at).toLocaleTimeString()}`);
    if (st.published_at) parts.push(`发布 ${st.published_at}`);
    if (st.sha256) parts.push(`SHA-256 ${st.sha256.slice(0, 16)}…`);
    meta.textContent = parts.join(' · ');
    if (st.error) {
      status.className = 'update-status error';
      status.textContent = st.error;
    } else if (st.available) {
      status.className = 'update-status available';
      status.textContent = `发现新版本 v${st.latest_version}（当前 v${st.current_version}）${st.force_update ? ' · 重要更新' : ''}`;
    } else {
      status.textContent = `已是最新版本 v${st.current_version}`;
    }
    if (!st.available) return;
    notes.hidden = !st.notes;
    notes.textContent = st.notes || '';
    actions.hidden = false;
    download.hidden = !!st.download_ready;
    download.textContent = st.error ? '重新下载' : '下载更新';
    install.hidden = !st.download_ready;
    download.disabled = updateBusy;
    install.disabled = updateBusy;
    verified.hidden = !st.download_ready;
    if (st.download_ready) {
      verified.textContent = `更新包 SHA-256 校验通过${st.asset_name ? ` · ${st.asset_name}` : ''}`;
      meta.textContent = `${parts.join(' · ')} · 已下载`;
    }
  }

  async function refreshUpdateStatus() {
    try {
      renderUpdateStatus(await invoke('get_update_status'));
    } catch (e) {
      renderUpdateStatus(null);
    }
  }

  function setUpdateBusy(message, detail) {
    updateBusy = true;
    const status = $('updateStatus');
    status.className = 'update-status busy';
    status.textContent = message;
    $('updateMeta').textContent = detail || '';
    $('checkUpdateBtn').disabled = true;
    $('downloadUpdateBtn').disabled = true;
    $('installUpdateBtn').disabled = true;
  }

  function bindUpdateControls() {
    $('checkUpdateBtn').addEventListener('click', async () => {
      if (updateBusy) return;
      setUpdateBusy('正在检查更新…', '正在访问 BumpAPI，并验证 ECDSA P-256 签名与版本清单…');
      try {
        const st = await invoke('check_for_update');
        updateBusy = false;
        renderUpdateStatus(st);
      } catch (err) {
        updateBusy = false;
        await refreshUpdateStatus();
        if (!lastUpdateStatus || !lastUpdateStatus.error) toast('检查更新失败：' + String(err), true);
      }
    });
    $('downloadUpdateBtn').addEventListener('click', async () => {
      if (updateBusy || !lastUpdateStatus || !lastUpdateStatus.available) return;
      setUpdateBusy('正在下载并校验更新包…', '下载完成后会核对已签名清单中的 SHA-256；校验通过前不会允许安装。');
      try {
        const st = await invoke('download_update');
        updateBusy = false;
        renderUpdateStatus(st);
        if (st.download_ready) toast('更新包下载完成，SHA-256 校验通过');
      } catch (err) {
        updateBusy = false;
        await refreshUpdateStatus();
        toast('下载更新失败：' + String(err), true);
      }
    });
    $('installUpdateBtn').addEventListener('click', async () => {
      if (updateBusy || !lastUpdateStatus || !lastUpdateStatus.download_ready) return;
      const ver = lastUpdateStatus.latest_version || '';
      if (!window.confirm(`更新到 v${ver}？\n\nSnapCard 会退出，等待安装器静默升级后重新启动。`)) return;
      setUpdateBusy('即将退出并安装更新…', `更新到 v${ver}，完成后会自动启动 SnapCard。`);
      try {
        await invoke('install_downloaded_update');
      } catch (err) {
        updateBusy = false;
        await refreshUpdateStatus();
        toast('安装更新失败：' + String(err), true);
      }
    });
  }

  async function init() {
    buildShortcutGroups();
    bindTabs();
    bindControls();
    bindUpdateControls();
    await refreshUpdateStatus();
    try {
      await listen('update-status', (event) => {
        if (updateBusy) return;
        if (event && event.payload) renderUpdateStatus(event.payload);
      });
    } catch (e) {
      console.error('update status listen failed', e);
    }
    try {
      settings = await invoke('get_settings');
      render();
      setStatus('已自动保存', 'ok');
    } catch (err) {
      setStatus('加载失败', 'err');
      toast('读取设置失败：' + String(err), true);
      settings = {
        hotkey: 'F1', autoStart: false, trayPinned: false, defaultColor: '#FF3B30', defaultWidth: 1, textSize: 22,
        showMagnifier: true, showHints: true, colorFormat: 0, saveDir: '', autoSave: false, saveWorkbench: false, saveWorkbenchShowResult: true, copyAfterSave: true,
        historyEnabled: true, historyLimit: 30, historyDir: '',
        translateTarget: 'zh-CN', shortcuts: { ...DEFAULTS },
      };
      render();
    }
    await refreshHistoryCount();
    try {
      await listen('settings-changed', (event) => {
        if (event && event.payload) {
          settings = event.payload;
          render();
        }
      });
    } catch (e) {
      console.error('settings listen failed', e);
    }
  }

  init();
})();
