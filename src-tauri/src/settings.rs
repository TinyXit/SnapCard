//! 用户设置：持久化到 `%APPDATA%\SnapCard\settings.json`，缺失字段用默认值补齐。

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::data_dir;

pub const COLOR_PALETTE: [&str; 6] = [
    "#FF3B30", "#FFCC00", "#34C759", "#0A84FF", "#FFFFFF", "#111111",
];
pub const TEXT_SIZES: [u16; 4] = [16, 22, 30, 40];
pub const TRANSLATE_TARGETS: [&str; 5] = ["zh-CN", "zh-TW", "en", "ja", "ko"];
/// 可自定义的操作快捷键默认值（动作 ID, 默认组合）。顺序也是设置页分组顺序。
pub const SHORTCUT_DEFAULTS: [(&str, &str); 24] = [
    ("copy", "Enter"),
    ("save", "Ctrl+S"),
    ("pin", "Ctrl+T"),
    ("ocr", "O"),
    ("scan", "Q"),
    ("hints", "H"),
    ("full", "Ctrl+A"),
    ("pickColor", "C"),
    ("cycleColor", "Shift+C"),
    ("undo", "Ctrl+Z"),
    ("redo", "Ctrl+Y"),
    ("tool.rect", "R"),
    ("tool.ellipse", "E"),
    ("tool.arrow", "A"),
    ("tool.line", "L"),
    ("tool.pen", "P"),
    ("tool.marker", "M"),
    ("tool.text", "T"),
    ("tool.step", "N"),
    ("tool.mosaic", "B"),
    ("tool.blur", "U"),
    ("tool.eraser", "X"),
    ("pin.copy", "Ctrl+C"),
    ("pin.save", "Ctrl+S"),
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedRegion {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

const MOD_ALT: u32 = 0x0001;
const MOD_CTRL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;

pub fn default_shortcuts() -> BTreeMap<String, String> {
    SHORTCUT_DEFAULTS
        .iter()
        .map(|(action, combo)| (action.to_string(), combo.to_string()))
        .collect()
}

#[derive(Clone, Debug)]
struct ChordInfo {
    canonical: String,
    mods: u32,
    vk: u32,
    key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// 全局截图热键（任意合法组合，如 F1 / Print Screen / Ctrl+Alt+S / Ctrl+Shift+K）。
    pub hotkey: String,
    /// 开机自动启动（HKCU Run）。
    pub auto_start: bool,
    /// 托盘图标是否固定在任务栏右下角通知区域；false（默认）= 收进 ^ 小托盘的隐藏图标面板。
    pub tray_pinned: bool,
    /// 新截图默认标注颜色（COLOR_PALETTE 之一）。
    pub default_color: String,
    /// 默认线宽档位 0/1/2 → 3/6/10 CSS px。
    pub default_width: u8,
    /// 新文字默认字号 16/22/30/40 CSS px。
    pub text_size: u16,
    /// 是否显示像素放大镜与取色面板。
    pub show_magnifier: bool,
    /// 新截图是否默认显示左下角快捷键提示。
    pub show_hints: bool,
    /// 取色格式：0 RGB / 1 HEX / 2 HSL。
    pub color_format: u8,
    /// 默认保存目录（空字符串 = 每次弹出另存为对话框，从系统默认位置开始）。
    pub save_dir: String,
    /// Ctrl+S 直接保存到 save_dir（save_dir 为空时仍回退到另存为对话框）。
    pub auto_save: bool,
    /// Ctrl+S 打开带预览、尺寸调整与保存结果页的 SnapCard 保存工作台（默认关闭）。
    #[serde(default)]
    pub save_workbench: bool,
    /// 保存工作台成功后是否停留在「图像已保存」结果页（默认开启）。
    #[serde(default = "default_true")]
    pub save_workbench_show_result: bool,
    /// 保存成功后，把同一张最终导出图像自动写入剪贴板（默认开启，方便直接粘贴）。
    #[serde(default = "default_true")]
    pub copy_after_save: bool,
    /// 截图历史：是否自动保留最近截图（默认开启，本机存储）。
    pub history_enabled: bool,
    /// 截图历史保留张数（1–200）。
    pub history_limit: u32,
    /// 截图历史目录；非系统盘安装默认在安装盘同级 `SnapCard历史`，系统盘安装默认 `%APPDATA%\SnapCard\history`。
    pub history_dir: String,
    /// OCR 翻译目标语言：zh-CN / zh-TW / en / ja / ko。
    pub translate_target: String,
    /// OCR 完成后：window = 打开结果窗口；copy = 直接复制文字并保持覆盖层。
    #[serde(default = "default_ocr_mode")]
    pub ocr_mode: String,
    /// OCR 输出排版：text / table(TSV) / code(保留换行并按坐标估算缩进)。
    #[serde(default = "default_ocr_format")]
    pub ocr_format: String,
    /// 保存格式：png / jpeg / webp。复制到剪贴板始终为 PNG。
    #[serde(default = "default_image_format")]
    pub image_format: String,
    /// JPEG / WebP 有损压缩质量 20–100。
    #[serde(default = "default_image_quality")]
    pub image_quality: u8,
    /// 导出美化：渐变背景、留白、圆角、阴影、可选水印。
    #[serde(default)]
    pub beauty_enabled: bool,
    #[serde(default = "default_beauty_padding")]
    pub beauty_padding: u16,
    #[serde(default = "default_beauty_radius")]
    pub beauty_radius: u16,
    #[serde(default = "default_true")]
    pub beauty_shadow: bool,
    #[serde(default = "default_beauty_gradient")]
    pub beauty_gradient: String,
    #[serde(default = "default_true")]
    pub beauty_watermark: bool,
    /// 定时截图延时（秒）：0 / 3 / 5 / 10。
    #[serde(default)]
    pub screenshot_delay: u8,
    /// 重截上次区域全局热键。
    #[serde(default = "default_repeat_hotkey")]
    pub repeat_hotkey: String,
    /// 上一次成功复制/保存/贴图的选区（全局物理坐标）。
    #[serde(default)]
    pub last_region: Option<SavedRegion>,
    /// 截图/标注与贴图窗口内的操作快捷键（动作 ID → 组合键）。
    pub shortcuts: BTreeMap<String, String>,
}

fn default_true() -> bool { true }
fn default_ocr_mode() -> String { "window".into() }
fn default_ocr_format() -> String { "text".into() }
fn default_image_format() -> String { "png".into() }
fn default_image_quality() -> u8 { 90 }
fn default_beauty_padding() -> u16 { 32 }
fn default_beauty_radius() -> u16 { 16 }
fn default_beauty_gradient() -> String { "aurora".into() }
fn default_repeat_hotkey() -> String { "F3".into() }

/// 取出 Windows 盘符（如 `E:`）；UNC 或相对路径返回 `None`。
fn windows_drive_of(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("{}:", (bytes[0] as char).to_ascii_uppercase()))
    } else {
        None
    }
}

fn same_directory_text(a: &str, b: &str) -> bool {
    a.trim().trim_matches('"').trim_end_matches(['\\', '/']).eq_ignore_ascii_case(
        b.trim().trim_matches('"').trim_end_matches(['\\', '/']),
    )
}

/// 计算或校正默认保存目录（纯函数，便于单测）。
///
/// - 未配置或旧配置仍指向系统盘默认的 `%USERPROFILE%\Pictures`，且 SnapCard 安装在别的盘：
///   改到安装目录同级的 `SnapCard截图`，保证位于安装盘且不在安装目录内部（卸载不删图）。
/// - 安装在系统盘时，默认使用系统图片目录；用户主动选择的其它自定义目录保持不动。
pub fn install_save_dir_for(value: &str, exe: &Path, pictures: &str, system_drive: &str) -> String {
    let configured = value.trim().trim_matches('"');
    let system = system_drive.trim().trim_end_matches(['\\', '/']).to_ascii_uppercase();
    let install_drive = windows_drive_of(exe);
    let on_system_drive = install_drive.as_deref() == Some(system.as_str());
    let default_dir = if on_system_drive {
        pictures.to_string()
    } else if let Some(exe_dir) = exe.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        let base = exe_dir.parent().unwrap_or(exe_dir);
        base.join("SnapCard截图").to_string_lossy().to_string()
    } else {
        pictures.to_string()
    };
    if configured.is_empty() {
        return default_dir;
    }
    let pictures_drive = windows_drive_of(Path::new(pictures));
    let configured_drive = windows_drive_of(Path::new(configured));
    let legacy_default_on_other_drive = !on_system_drive
        && same_directory_text(configured, pictures)
        && configured_drive != install_drive
        && configured_drive == pictures_drive;
    if legacy_default_on_other_drive {
        default_dir
    } else {
        configured.to_string()
    }
}

pub fn default_install_save_dir() -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    let pictures = crate::pictures_dir();
    let system_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    install_save_dir_for("", &exe, &pictures, &system_drive)
}

/// 历史原图/缩略图的保存目录：非系统盘安装时与「SnapCard截图」并列放到安装盘上的「SnapCard历史」，
/// 不混进用户截图目录，也不默认占用 C 盘 APPDATA；系统盘安装保持原 APPDATA 位置。显式自定义目录保留。
pub fn install_history_dir_for(value: &str, exe: &Path, legacy_appdata: &str, system_drive: &str) -> String {
    let configured = value.trim().trim_matches('"');
    let system = system_drive.trim().trim_end_matches(['\\', '/']).to_ascii_uppercase();
    let install_drive = windows_drive_of(exe);
    let on_system_drive = install_drive.as_deref() == Some(system.as_str());
    let default_dir = if on_system_drive {
        legacy_appdata.to_string()
    } else if let Some(exe_dir) = exe.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        let base = exe_dir.parent().unwrap_or(exe_dir);
        base.join("SnapCard历史").to_string_lossy().to_string()
    } else {
        legacy_appdata.to_string()
    };
    if configured.is_empty() || (!on_system_drive && same_directory_text(configured, legacy_appdata)) {
        default_dir
    } else {
        configured.to_string()
    }
}

pub fn default_install_history_dir() -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    let legacy = crate::data_dir().join("history").to_string_lossy().to_string();
    let system_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    install_history_dir_for("", &exe, &legacy, &system_drive)
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: "F1".into(),
            auto_start: false,
            tray_pinned: false,
            default_color: "#FF3B30".into(),
            default_width: 1,
            text_size: 22,
            show_magnifier: true,
            show_hints: true,
            color_format: 0,
            save_dir: default_install_save_dir(),
            auto_save: false,
            save_workbench: false,
            save_workbench_show_result: true,
            copy_after_save: true,
            history_enabled: true,
            history_limit: 30,
            history_dir: default_install_history_dir(),
            translate_target: "zh-CN".into(),
            ocr_mode: "window".into(),
            ocr_format: "text".into(),
            image_format: "png".into(),
            image_quality: 90,
            beauty_enabled: false,
            beauty_padding: 32,
            beauty_radius: 16,
            beauty_shadow: true,
            beauty_gradient: "aurora".into(),
            beauty_watermark: true,
            screenshot_delay: 0,
            repeat_hotkey: "F3".into(),
            last_region: None,
            shortcuts: default_shortcuts(),
        }
    }
}

fn key_info(token: &str) -> Option<(String, u32)> {
    let up = token.to_ascii_uppercase();
    let compact = up.replace(' ', "");
    if compact.len() == 1 {
        let ch = compact.chars().next()?;
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            return Some((ch.to_string(), ch as u32));
        }
    }
    if let Some(n) = compact.strip_prefix('F').and_then(|s| s.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some((format!("F{n}"), 0x70 + n - 1));
        }
    }
    let (name, vk) = match compact.as_str() {
        "RETURN" | "ENTER" => ("Enter", 0x0D),
        "TAB" => ("Tab", 0x09),
        "SPACE" | "SPACEBAR" => ("Space", 0x20),
        "BACKSPACE" | "BACK" => ("Backspace", 0x08),
        "DELETE" | "DEL" => ("Delete", 0x2E),
        "INSERT" | "INS" => ("Insert", 0x2D),
        "HOME" => ("Home", 0x24),
        "END" => ("End", 0x23),
        "PAGEUP" | "PGUP" => ("PageUp", 0x21),
        "PAGEDOWN" | "PGDN" => ("PageDown", 0x22),
        "UP" | "ARROWUP" => ("Up", 0x26),
        "DOWN" | "ARROWDOWN" => ("Down", 0x28),
        "LEFT" | "ARROWLEFT" => ("Left", 0x25),
        "RIGHT" | "ARROWRIGHT" => ("Right", 0x27),
        "ESC" | "ESCAPE" => ("Esc", 0x1B),
        "PRINTSCREEN" | "PRTSC" | "PRINT" => ("PrintScreen", 0x2C),
        "COMMA" => ("Comma", 0xBC),
        "PERIOD" | "DOT" => ("Period", 0xBE),
        "SLASH" => ("Slash", 0xBF),
        "SEMICOLON" => ("Semicolon", 0xBA),
        "QUOTE" => ("Quote", 0xDE),
        "BRACKETLEFT" | "LBRACKET" => ("BracketLeft", 0xDB),
        "BRACKETRIGHT" | "RBRACKET" => ("BracketRight", 0xDD),
        "BACKSLASH" => ("Backslash", 0xDC),
        "BACKQUOTE" | "GRAVE" => ("Backquote", 0xC0),
        "MINUS" => ("Minus", 0xBD),
        "EQUAL" => ("Equal", 0xBB),
        _ => return None,
    };
    Some((name.to_string(), vk))
}

/// 规范化组合键：修饰键按 Ctrl → Alt → Shift → Win 排序，主键用统一名称。
/// 例如 `control + shift + k` → `Ctrl+Shift+K`，`esc` → `Esc`。
fn canonical_chord(raw: &str) -> Option<ChordInfo> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let mut mods = 0u32;
    let mut key: Option<(String, u32)> = None;
    for part in raw.split('+') {
        let t = part.trim();
        if t.is_empty() {
            return None;
        }
        let lower = t.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => mods |= MOD_CTRL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "windows" | "meta" | "super" => mods |= MOD_WIN,
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(key_info(t)?);
            }
        }
    }
    let (key, vk) = key?;
    let mut pieces: Vec<&str> = Vec::new();
    if mods & MOD_CTRL != 0 {
        pieces.push("Ctrl");
    }
    if mods & MOD_ALT != 0 {
        pieces.push("Alt");
    }
    if mods & MOD_SHIFT != 0 {
        pieces.push("Shift");
    }
    if mods & MOD_WIN != 0 {
        pieces.push("Win");
    }
    pieces.push(&key);
    Some(ChordInfo {
        canonical: pieces.join("+"),
        mods,
        vk,
        key,
    })
}

fn is_function_or_print(key: &str) -> bool {
    key == "PrintScreen"
        || key
            .strip_prefix('F')
            .and_then(|n| n.parse::<u32>().ok())
            .map(|n| (1..=24).contains(&n))
            .unwrap_or(false)
}

fn is_reserved_global(c: &ChordInfo) -> bool {
    matches!(
        c.canonical.as_str(),
        "Alt+Tab"
            | "Alt+F4"
            | "Ctrl+Esc"
            | "Ctrl+Shift+Esc"
            | "Ctrl+Alt+Delete"
            | "Win+L"
            | "Win+D"
            | "Win+E"
            | "Win+I"
            | "Win+R"
            | "Win+X"
            | "Win+Tab"
            | "Win+A"
            | "Win+S"
            | "Win+P"
            | "Win+PrintScreen"
            | "Shift+Win+S"
    )
}

/// 全局截图热键规则：F1–F24 / Print Screen 可直接用（可带修饰键）；
/// 其他按键必须带至少两个修饰键且包含 Ctrl/Alt/Win，避免抢占普通输入和单修饰快捷键。
fn valid_global_hotkey(c: &ChordInfo) -> bool {
    if is_reserved_global(c) {
        return false;
    }
    if is_function_or_print(&c.key) {
        return true;
    }
    let count = [MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN]
        .iter()
        .filter(|m| c.mods & **m != 0)
        .count();
    count >= 2 && (c.mods & (MOD_ALT | MOD_CTRL | MOD_WIN)) != 0
}

/// 截图/贴图窗口内动作快捷键规则。
fn valid_action_combo(action: &str, c: &ChordInfo) -> bool {
    // WebView 页面内收不到可靠的 Win 组合键，不让录制进动作快捷键。
    if c.mods & MOD_WIN != 0 {
        return false;
    }
    if matches!(c.key.as_str(), "Esc" | "Tab" | "Up" | "Down" | "Left" | "Right") {
        return false;
    }
    // 截图覆盖层保留 Ctrl+C 不绑定：避免与全局划词工具注入的 Ctrl+C 串扰。
    // 贴图窗口的 Ctrl+C 属于独立作用域，可以正常使用。
    if !action.starts_with("pin.") && c.canonical == "Ctrl+C" {
        return false;
    }
    true
}

impl Settings {
    pub fn sanitize(mut self) -> Self {
        // 1) 规范化并去重每个作用域内的动作快捷键；非法/冲突项回退到默认。
        let incoming = std::mem::take(&mut self.shortcuts);
        let mut out: BTreeMap<String, String> = BTreeMap::new();
        let mut capture_used: HashSet<String> = HashSet::new();
        let mut pin_used: HashSet<String> = HashSet::new();
        for (action, def) in SHORTCUT_DEFAULTS {
            let incoming_canon = incoming
                .get(action)
                .and_then(|raw| canonical_chord(raw))
                .filter(|c| valid_action_combo(action, c))
                .map(|c| c.canonical);
            let mut chosen = incoming_canon.unwrap_or_else(|| def.to_string());
            let used = if action.starts_with("pin.") {
                &mut pin_used
            } else {
                &mut capture_used
            };
            if used.contains(&chosen) {
                chosen = def.to_string();
            }
            if used.contains(&chosen) {
                // 连默认值都被同作用域其它动作占用：此动作暂不绑定（空字符串）。
                chosen.clear();
            }
            if !chosen.is_empty() {
                used.insert(chosen.clone());
            }
            out.insert(action.to_string(), chosen);
        }
        self.shortcuts = out;

        // 2) 全局热键：任意合法组合；不得与动作快捷键重复。
        let action_combos: HashSet<String> = self
            .shortcuts
            .values()
            .filter(|v| !v.is_empty())
            .cloned()
            .collect();
        let chosen_global = canonical_chord(&self.hotkey)
            .filter(valid_global_hotkey)
            .map(|c| c.canonical)
            .filter(|c| !action_combos.contains(c));
        self.hotkey = chosen_global.unwrap_or_else(|| {
            // 回退到第一个未被动作快捷键占用的 F 键。
            (1..=12)
                .map(|n| format!("F{n}"))
                .find(|c| !action_combos.contains(c))
                .unwrap_or_else(|| "F1".into())
        });

        let upper = self.default_color.to_ascii_uppercase();
        self.default_color = COLOR_PALETTE
            .iter()
            .find(|c| **c == upper)
            .map(|c| c.to_string())
            .unwrap_or_else(|| "#FF3B30".into());
        self.default_width = self.default_width.min(2);
        if !TEXT_SIZES.contains(&self.text_size) {
            self.text_size = 22;
        }
        self.color_format = self.color_format.min(2);
        let save_dir = self.save_dir.trim().trim_matches('"').to_string();
        self.save_dir = if save_dir.is_empty() { default_install_save_dir() } else { save_dir };
        self.history_limit = self.history_limit.clamp(1, 200);
        let history_dir = self.history_dir.trim().trim_matches('"').to_string();
        self.history_dir = if history_dir.is_empty() { default_install_history_dir() } else { history_dir };
        let target = self.translate_target.trim();
        self.translate_target = if TRANSLATE_TARGETS.contains(&target) {
            target.to_string()
        } else {
            "zh-CN".into()
        };
        self.ocr_mode = if self.ocr_mode == "copy" { "copy".into() } else { "window".into() };
        self.ocr_format = match self.ocr_format.as_str() {
            "table" | "code" => self.ocr_format.clone(),
            _ => "text".into(),
        };
        self.image_format = match self.image_format.as_str() {
            "jpeg" | "webp" => self.image_format.clone(),
            _ => "png".into(),
        };
        self.image_quality = self.image_quality.clamp(20, 100);
        self.beauty_padding = self.beauty_padding.clamp(8, 96);
        self.beauty_radius = self.beauty_radius.min(64).min(self.beauty_padding / 2);
        if !["aurora", "ocean", "sunset", "forest", "slate"].contains(&self.beauty_gradient.as_str()) {
            self.beauty_gradient = "aurora".into();
        }
        if ![0, 3, 5, 10].contains(&self.screenshot_delay) { self.screenshot_delay = 0; }
        let chosen_repeat = canonical_chord(&self.repeat_hotkey)
            .filter(valid_global_hotkey)
            .map(|c| c.canonical)
            .filter(|c| !action_combos.contains(c) && c != &self.hotkey);
        self.repeat_hotkey = chosen_repeat.unwrap_or_else(|| {
            (2..=12).map(|n| format!("F{n}")).find(|c| c != &self.hotkey && !action_combos.contains(c)).unwrap_or_else(|| "F3".into())
        });
        if self.repeat_hotkey == self.hotkey {
            self.repeat_hotkey.clear();
        }
        if let Some(r) = &self.last_region {
            if r.width == 0 || r.height == 0 || r.width > 32768 || r.height > 32768 {
                self.last_region = None;
            }
        }
        self
    }

    fn path() -> PathBuf {
        data_dir().join("settings.json")
    }

    pub fn load() -> Self {
        let p = Self::path();
        match std::fs::read_to_string(&p) {
            Ok(text) => match serde_json::from_str::<Settings>(&text) {
                Ok(s) => {
                    let mut clean = s.sanitize();
                    let exe = std::env::current_exe().unwrap_or_default();
                    let pictures = crate::pictures_dir();
                    let system_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
                    let resolved = install_save_dir_for(&clean.save_dir, &exe, &pictures, &system_drive);
                    if resolved != clean.save_dir {
                        crate::debug_log(format!(
                            "settings: save_dir moved from legacy system drive default {:?} to install-drive directory {:?}",
                            clean.save_dir, resolved
                        ));
                        clean.save_dir = resolved;
                    }
                    let legacy_history = crate::data_dir().join("history").to_string_lossy().to_string();
                    let resolved_history = install_history_dir_for(&clean.history_dir, &exe, &legacy_history, &system_drive);
                    if resolved_history != clean.history_dir {
                        crate::debug_log(format!(
                            "settings: history_dir moved from legacy appdata default {:?} to install-drive directory {:?}",
                            clean.history_dir, resolved_history
                        ));
                        clean.history_dir = resolved_history;
                    }
                    clean
                }
                Err(e) => {
                    crate::debug_log(format!("settings: parse failed ({e}), using defaults"));
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    pub fn store(&self) -> Result<(), String> {
        let p = Self::path();
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| format!("序列化设置失败: {e}"))?;
        std::fs::write(&p, text).map_err(|e| format!("写入设置失败 ({}): {e}", p.display()))
    }
}

/// 解析全局热键等组合键 → (修饰键位, 虚拟键码)。仅接受通过全局热键规则的组合。
pub fn parse_hotkey(name: &str) -> Option<(u32, u32)> {
    let chord = canonical_chord(name)?;
    if !valid_global_hotkey(&chord) {
        return None;
    }
    Some((chord.mods, chord.vk))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_hotkey_accepts_fkeys_and_modified_combos() {
        assert_eq!(parse_hotkey("F1"), Some((0, 0x70)));
        assert_eq!(parse_hotkey("Print Screen"), Some((0, 0x2C)));
        assert_eq!(parse_hotkey("control + alt + s"), Some((MOD_CTRL | MOD_ALT, 0x53)));
        assert_eq!(parse_hotkey("Shift+Win+S"), None, "OS screenshot shortcut reserved");
        assert_eq!(parse_hotkey("Ctrl+S"), None, "single Ctrl combo is too broad for a global hotkey");
        assert_eq!(parse_hotkey("A"), None, "bare letter is not a global hotkey");
    }

    #[test]
    fn sanitize_keeps_custom_shortcuts_and_rejects_conflicts() {
        let mut s = Settings::default();
        s.hotkey = "Ctrl+Alt+K".into();
        s.shortcuts.insert("copy".into(), "Ctrl+Enter".into());
        s.shortcuts.insert("save".into(), "Ctrl+Enter".into()); // conflicts with copy
        s.shortcuts.insert("ocr".into(), "Ctrl+C".into()); // reserved in capture scope
        s.shortcuts.insert("pin.copy".into(), "Ctrl+C".into()); // valid in pin scope
        let clean = s.sanitize();
        assert_eq!(clean.hotkey, "Ctrl+Alt+K");
        assert_eq!(clean.shortcuts["copy"], "Ctrl+Enter");
        assert_eq!(clean.shortcuts["save"], "Ctrl+S", "duplicate falls back to default");
        assert_eq!(clean.shortcuts["ocr"], "O", "reserved combo falls back");
        assert_eq!(clean.shortcuts["pin.copy"], "Ctrl+C");
    }

    #[test]
    fn sanitize_rejects_global_equal_to_action() {
        let mut s = Settings::default();
        s.hotkey = "Ctrl+S".into(); // invalid anyway; check F1 scenario below
        let clean = s.clone().sanitize();
        assert_eq!(clean.hotkey, "F1");
        s.hotkey = "Ctrl+Alt+K".into();
        s.shortcuts.insert("save".into(), "Ctrl+Alt+K".into());
        let clean = s.sanitize();
        assert_ne!(clean.hotkey, "Ctrl+Alt+K");
        assert_eq!(clean.hotkey, "F1");
    }

    #[test]
    fn sanitize_history_and_translate_target() {
        let mut s = Settings::default();
        s.history_limit = 0;
        s.history_dir = "  \"C:\\Pics\\hist\"  ".into();
        s.translate_target = "fr".into();
        let clean = s.sanitize();
        assert_eq!(clean.history_limit, 1);
        assert_eq!(clean.history_dir, "C:\\Pics\\hist");
        assert_eq!(clean.translate_target, "zh-CN");
        let mut s = Settings::default();
        s.history_limit = 9999;
        s.translate_target = "ja".into();
        let clean = s.sanitize();
        assert_eq!(clean.history_limit, 200);
        assert_eq!(clean.translate_target, "ja");
        assert!(clean.history_enabled);
    }

    #[test]
    fn sanitizes_export_beauty_delay_and_repeat_hotkey() {
        let mut s = Settings::default();
        s.ocr_mode = "copy".into();
        s.ocr_format = "table".into();
        s.image_format = "webp".into();
        s.image_quality = 255;
        s.beauty_padding = 500;
        s.beauty_radius = 64;
        s.beauty_gradient = "invalid".into();
        s.screenshot_delay = 7;
        s.repeat_hotkey = "F1".into();
        let clean = s.sanitize();
        assert_eq!(clean.ocr_mode, "copy");
        assert_eq!(clean.ocr_format, "table");
        assert_eq!(clean.image_format, "webp");
        assert_eq!(clean.image_quality, 100);
        assert_eq!(clean.beauty_padding, 96);
        assert_eq!(clean.beauty_radius, 48);
        assert_eq!(clean.beauty_gradient, "aurora");
        assert_eq!(clean.screenshot_delay, 0);
        assert_ne!(clean.repeat_hotkey, "F1");
        assert_eq!(clean.shortcuts["scan"], "Q");
        assert!(!clean.save_workbench);
        assert!(clean.save_workbench_show_result);
    }

    #[test]
    fn removed_workflow_fields_are_ignored_and_copy_after_save_defaults_true() {
        let old = r#"{
          "saveDir": "C:\\Pics",
          "postActionsEnabled": true,
          "postActions": ["copy", "save"],
          "postFinish": false,
          "workflowSchema": 1,
          "workflows": [{"id":"old","name":"旧工作流","steps":[{"action":"save","condition":"always"}],"finish":true}],
          "workflowBindings": {"finish":"old","save":"old"}
        }"#;
        let mut s: Settings = serde_json::from_str(old).unwrap();
        assert!(s.copy_after_save, "v0.8 / v0.9 配置缺省时内置保存后复制开启");
        s = s.sanitize();
        assert_eq!(s.save_dir, "C:\\Pics");
        assert!(s.copy_after_save);
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("workflow"));
        assert!(!json.contains("postActions"));
        assert!(json.contains("\"copyAfterSave\":true"));
        s.copy_after_save = false;
        let clean = s.sanitize();
        assert!(!clean.copy_after_save);
        let roundtrip: Settings = serde_json::from_str(&serde_json::to_string(&clean).unwrap()).unwrap();
        assert!(!roundtrip.sanitize().copy_after_save);
    }

    #[test]
    fn save_dir_follows_install_drive_without_overriding_custom_choice() {
        let pictures = r"C:\Users\Alice\Pictures";
        let installed_e = Path::new(r"E:\截图\SnapCard\snapcard.exe");
        let expected_e = r"E:\截图\SnapCard截图";
        assert_eq!(install_save_dir_for("", installed_e, pictures, "C:"), expected_e);
        assert_eq!(
            install_save_dir_for(pictures, installed_e, pictures, "C:"),
            expected_e,
            "旧默认 C:\\Users\\...\\Pictures 在 E: 安装时迁到安装盘"
        );
        assert_eq!(
            install_save_dir_for(expected_e, installed_e, pictures, "C:"),
            expected_e
        );
        assert_eq!(
            install_save_dir_for(r"C:\MyShots", installed_e, pictures, "C:"),
            r"C:\MyShots",
            "不是旧默认图片目录的自选路径保持不动"
        );
        let installed_d = Path::new(r"D:\Apps\SnapCard\snapcard.exe");
        assert_eq!(
            install_save_dir_for("", installed_d, pictures, "C:"),
            r"D:\Apps\SnapCard截图"
        );
        let installed_c = Path::new(r"C:\Users\Alice\AppData\Local\SnapCard\snapcard.exe");
        assert_eq!(install_save_dir_for("", installed_c, pictures, "C:"), pictures);

        let legacy_history = r"C:\Users\Alice\AppData\Roaming\SnapCard\history";
        assert_eq!(
            install_history_dir_for("", installed_e, legacy_history, "C:"),
            r"E:\截图\SnapCard历史"
        );
        assert_eq!(
            install_history_dir_for(legacy_history, installed_e, legacy_history, "C:"),
            r"E:\截图\SnapCard历史",
            "旧 APPDATA 默认历史目录随安装盘迁移"
        );
        assert_eq!(
            install_history_dir_for(r"D:\MyHistory", installed_e, legacy_history, "C:"),
            r"D:\MyHistory",
            "显式自选历史目录保持不动"
        );
        assert_eq!(
            install_history_dir_for("", installed_c, legacy_history, "C:"),
            legacy_history,
            "安装在系统盘时历史沿用 APPDATA"
        );
    }
}
