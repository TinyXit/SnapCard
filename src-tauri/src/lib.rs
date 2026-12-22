//! SnapCard —— 截图优先的 Windows 桌面截图与贴图工具（v0.1 核心链路）。
//!
//! 线程模型：
//! - 主线程：Tauri 事件循环，负责窗口创建/显隐/聚焦与命令分发。
//! - 热键线程：RegisterHotKey(F1) + 消息循环，收到 WM_HOTKEY 后另起线程触发抓屏。
//! - 命令线程：导出相关的解码/剪贴板/文件对话框等阻塞操作放在异步或后台线程。

mod capture;
mod clipboard;
mod history;
mod imaging;
mod longshot;
mod ocr;
mod scan;
mod settings;
mod translation;
mod updater;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use settings::{SavedRegion, Settings};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, Position, Size, State,
    WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

// ───────────────────────────── 基础工具 ─────────────────────────────

fn data_dir() -> std::path::PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("SnapCard");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 简单文件日志：GUI 无控制台，排障靠 `%APPDATA%\\SnapCard\\snapcard.log`。
pub fn debug_log(msg: impl AsRef<str>) {
    use std::io::Write;
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[{secs}] {}", msg.as_ref());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir().join("snapcard.log"))
    {
        let _ = writeln!(f, "{line}");
    }
    #[cfg(debug_assertions)]
    eprintln!("{line}");
}

/// 公历日期换算（Howard Hinnant 算法），避免为一个文件名引入时间库。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

/// 形如 `20261220_092345` 的本地时间戳（固定 UTC+8，用于默认文件名）。
fn timestamp_for_filename() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + 8 * 3600;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}{m:02}{d:02}_{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn overlay_label(index: usize) -> String {
    format!("overlay-{index}")
}

fn pin_label(id: u32) -> String {
    format!("pin-{id}")
}

fn overlay_index_from_label(label: &str) -> Option<usize> {
    label.strip_prefix("overlay-").and_then(|s| s.parse().ok())
}

#[derive(Clone, Debug, Serialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowHit {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub title: String,
}

// ───────────────────────────── 应用状态 ─────────────────────────────

pub struct AppState {
    /// 当前冻结帧（原始虚拟桌面 RGBA）。
    capture: Mutex<Option<capture::Capture>>,
    /// 本次截图涉及的各显示器物理矩形。
    monitors: Mutex<Vec<MonitorInfo>>,
    /// 覆盖层是否处于活动状态（从开始抓屏到完成/取消）。
    overlays_visible: AtomicBool,
    active_monitor: AtomicUsize,
    /// 贴图 id → PNG 字节。
    pins: Mutex<HashMap<u32, Vec<u8>>>,
    next_pin_id: AtomicU32,
    /// 本次截图前是否隐藏了贴图，结束时需要恢复显示。
    pins_hidden: AtomicBool,
    /// 用户设置（settings.json），由设置页读写。
    settings: Mutex<Settings>,
    /// 最近一次 OCR 会话（原图、可编辑文本、译文），供独立结果窗口与 OCR 命令共享。
    ocr: Mutex<Option<OcrSession>>,
    /// 历史图片重新标注时，原图在合成舞台中的物理像素范围（默认整帧）。
    edit_bounds: Mutex<Option<EditBounds>>,
    /// 本次抓屏前临时隐藏的 SnapCard 附属窗口标签（OCR 结果 / 历史 / 设置），结束或取消时恢复。
    aux_hidden: Mutex<Vec<String>>,
    /// 重截上次区域时传给覆盖层的预选矩形；普通截图清空。
    pending_region: Mutex<Option<SavedRegion>>,
    /// 定时截图倒计时进行中，防止重复触发。
    delay_pending: AtomicBool,
    /// 保存工作台的本次原图与保存结果（仅当前工作台窗口存活期间有效）。
    save_session: Mutex<Option<SaveSession>>,
    /// 下一次打开保存工作台时，是否在文件保存成功后自动复制最终成图。
    workbench_auto_copy: AtomicBool,
    /// 最近一次保存实际写盘的编码字节（含格式、画质、美化结果），供保存后复制使用。
    last_saved_bytes: Mutex<Option<Vec<u8>>>,
}

impl AppState {
    fn new() -> Self {
        Self {
            capture: Mutex::new(None),
            monitors: Mutex::new(Vec::new()),
            overlays_visible: AtomicBool::new(false),
            active_monitor: AtomicUsize::new(0),
            pins: Mutex::new(HashMap::new()),
            next_pin_id: AtomicU32::new(1),
            pins_hidden: AtomicBool::new(false),
            settings: Mutex::new(Settings::load()),
            ocr: Mutex::new(None),
            edit_bounds: Mutex::new(None),
            aux_hidden: Mutex::new(Vec::new()),
            pending_region: Mutex::new(None),
            delay_pending: AtomicBool::new(false),
            save_session: Mutex::new(None),
            workbench_auto_copy: AtomicBool::new(false),
            last_saved_bytes: Mutex::new(None),
        }
    }
}

#[derive(Clone)]
struct SaveSession {
    source: Arc<Vec<u8>>,
    result: Option<WorkbenchResult>,
    auto_copy: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkbenchResult {
    path: String,
    dir: String,
    file_name: String,
    bytes: u64,
    width: u32,
    height: u32,
    format: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveOutcome {
    status: String,
    result: Option<WorkbenchResult>,
    show_result: bool,
    copied: bool,
    copy_error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct EditBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Clone, Debug)]
struct OcrSession {
    png: Vec<u8>,
    width: u32,
    height: u32,
    text: String,
    error: String,
    translated: String,
    translation_error: String,
    source_lang: String,
    target_lang: String,
    translated_lang: String,
    provider: String,
}

impl OcrSession {
    fn snapshot(&self, fallback_target: &str) -> OcrSnapshot {
        OcrSnapshot {
            text: self.text.clone(),
            error: self.error.clone(),
            translated: self.translated.clone(),
            translation_error: self.translation_error.clone(),
            source_lang: self.source_lang.clone(),
            target_lang: if self.target_lang.is_empty() {
                fallback_target.to_string()
            } else {
                self.target_lang.clone()
            },
            translated_lang: self.translated_lang.clone(),
            provider: if self.provider.is_empty() {
                translation::PROVIDER.to_string()
            } else {
                self.provider.clone()
            },
            ocr_engine: ocr::ENGINE_LABEL.to_string(),
            width: self.width,
            height: self.height,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OcrSnapshot {
    text: String,
    error: String,
    translated: String,
    translation_error: String,
    source_lang: String,
    target_lang: String,
    translated_lang: String,
    provider: String,
    ocr_engine: String,
    width: u32,
    height: u32,
}

// ───────────────────────────── 显示器 / 窗口信息 ─────────────────────────────

fn query_monitors(app: &AppHandle) -> Result<Vec<MonitorInfo>, String> {
    let monitors = app
        .available_monitors()
        .map_err(|e| format!("枚举显示器失败: {e}"))?;
    Ok(monitors
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let p = m.position();
            let s = m.size();
            MonitorInfo {
                index: i,
                x: p.x,
                y: p.y,
                width: s.width,
                height: s.height,
                scale: m.scale_factor(),
            }
        })
        .collect())
}

#[cfg(target_os = "windows")]
fn cursor_pos() -> Option<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn cursor_pos() -> Option<(i32, i32)> {
    None
}

/// 返回鼠标位置下最上层的普通应用窗口（排除本进程窗口、桌面/任务栏壳层、隐藏与 DWM 披盖窗口）。
#[cfg(target_os = "windows")]
fn window_at_impl(px: i32, py: i32) -> Option<WindowHit> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible,
    };

    struct Ctx {
        pid: u32,
        px: i32,
        py: i32,
        found: Option<WindowHit>,
    }

    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        if ctx.found.is_some() {
            return BOOL(0);
        }
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == ctx.pid {
            return BOOL(1);
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }
        // 桌面、任务栏等壳层窗口不算“可截图的窗口”。
        let mut class_buf = [0u16; 96];
        let clen = GetClassNameW(hwnd, &mut class_buf);
        if clen > 0 {
            let cls = String::from_utf16_lossy(&class_buf[..clen as usize]);
            if matches!(
                cls.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "ApplicationManager_DesktopShellWindow"
                    | "MultitaskingViewFrame"
                    | "ForegroundStaging"
            ) {
                return BOOL(1);
            }
        }
        let mut rect = RECT::default();
        let dwm_ok = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
        .is_ok();
        if !dwm_ok && GetWindowRect(hwnd, &mut rect).is_err() {
            return BOOL(1);
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w < 16 || h < 16 {
            return BOOL(1);
        }
        if ctx.px < rect.left || ctx.px >= rect.right || ctx.py < rect.top || ctx.py >= rect.bottom {
            return BOOL(1);
        }
        let mut title_buf = [0u16; 256];
        let tlen = GetWindowTextW(hwnd, &mut title_buf);
        let title = if tlen > 0 {
            String::from_utf16_lossy(&title_buf[..tlen as usize])
        } else {
            String::new()
        };
        ctx.found = Some(WindowHit {
            x: rect.left,
            y: rect.top,
            width: w,
            height: h,
            title,
        });
        BOOL(0)
    }

    let mut ctx = Ctx {
        pid: unsafe { GetCurrentProcessId() },
        px,
        py,
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.found
}

#[tauri::command]
fn window_at(x: i32, y: i32) -> Option<WindowHit> {
    #[cfg(target_os = "windows")]
    {
        window_at_impl(x, y)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (x, y);
        None
    }
}

// ───────────────────────────── 覆盖层与贴图窗口管理 ─────────────────────────────

fn ensure_overlays(app: &AppHandle, monitors: &[MonitorInfo]) -> Result<(), String> {
    for m in monitors {
        let label = overlay_label(m.index);
        let win = match app.get_webview_window(&label) {
            Some(w) => w,
            None => {
                let s = if m.scale > 0.1 { m.scale } else { 1.0 };
                WebviewWindowBuilder::new(
                    app,
                    label.as_str(),
                    WebviewUrl::App(format!("overlay.html?m={}", m.index).into()),
                )
                .title("SnapCard Overlay")
                .inner_size(m.width as f64 / s, m.height as f64 / s)
                .position(m.x as f64 / s, m.y as f64 / s)
                .resizable(false)
                .maximizable(false)
                .minimizable(false)
                .closable(false)
                .decorations(false)
                .transparent(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .shadow(false)
                .visible(false)
                .focused(false)
                .build()
                .map_err(|e| format!("创建覆盖层窗口失败: {e}"))?
            }
        };
        // 用物理像素强制对齐显示器边界，避开逻辑像素/混合缩放换算误差。
        let _ = win.set_position(Position::Physical(PhysicalPosition::new(m.x, m.y)));
        let _ = win.set_size(Size::Physical(PhysicalSize::new(
            m.width.max(1),
            m.height.max(1),
        )));
    }
    Ok(())
}

/// 在最终位置以近乎透明的 alpha=1“不激活地显示”覆盖层。WebView 此时是真实可见窗口，会在背后
/// 正常完成首帧绘制；等前端确认 canvas 提交后，overlay_present 再把分层透明度调回 255。
/// alpha=1/255 肉眼等同透明，所以不会看到默认黑底或闪白。
fn stage_overlays_for_paint(app: &AppHandle, monitors: &[MonitorInfo]) {
    #[cfg(target_os = "windows")]
    for m in monitors {
        if let Some(w) = app.get_webview_window(&overlay_label(m.index)) {
            let _ = w.set_always_on_top(true);
            unsafe {
                if let Ok(hwnd) = w.hwnd() {
                    use windows::Win32::Foundation::COLORREF;
                    use windows::Win32::UI::WindowsAndMessaging::{
                        GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW,
                        ShowWindow, GWL_EXSTYLE, LWA_ALPHA, SW_SHOWNOACTIVATE, WS_EX_LAYERED,
                    };
                    let native = windows::Win32::Foundation::HWND(hwnd.0 as *mut std::ffi::c_void);
                    let ex = GetWindowLongPtrW(native, GWL_EXSTYLE);
                    SetWindowLongPtrW(native, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as isize);
                    // 用 1 而不是 0：alpha=0 时 DWM 可能跳过该分层表面的更新，恢复不透明瞬间会先露出旧黑底。
                    let _ = SetLayeredWindowAttributes(native, COLORREF(0), 1, LWA_ALPHA);
                    let _ = ShowWindow(native, SW_SHOWNOACTIVATE);
                }
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (app, monitors);
}

fn hide_overlays(app: &AppHandle, state: &AppState) {
    let monitors = match state.monitors.lock() {
        Ok(g) => g.clone(),
        Err(_) => return,
    };
    for m in monitors {
        if let Some(w) = app.get_webview_window(&overlay_label(m.index)) {
            let _ = w.hide();
        }
    }
}

fn reshow_overlays(app: &AppHandle, state: &AppState, focus_index: usize) {
    let monitors = match state.monitors.lock() {
        Ok(g) => g.clone(),
        Err(_) => return,
    };
    for m in monitors {
        if let Some(w) = app.get_webview_window(&overlay_label(m.index)) {
            let _ = w.set_always_on_top(true);
            let _ = w.show();
            if m.index == focus_index {
                focus_window(&w);
            }
        }
    }
}

fn focus_window(w: &WebviewWindow) {
    let _ = w.set_focus();
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = w.hwnd() {
        unsafe {
            // tauri 内部使用的 windows crate 版本可能与本 crate 不同，这里按原始指针重建 HWND。
            let raw = hwnd.0 as isize;
            let native = windows::Win32::Foundation::HWND(raw as *mut std::ffi::c_void);
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(native);
        }
    }
}

fn restore_pins(app: &AppHandle, state: &AppState) {
    let ids: Vec<u32> = match state.pins.lock() {
        Ok(g) => g.keys().copied().collect(),
        Err(_) => return,
    };
    for id in ids {
        if let Some(w) = app.get_webview_window(&pin_label(id)) {
            let _ = w.show();
        }
    }
}

/// 抓屏前隐藏 SnapCard 自己的结果/历史/设置窗口，避免把上一步的 OCR 结果或设置页截进新图。
fn hide_aux_windows(app: &AppHandle, state: &AppState) -> bool {
    const LABELS: [&str; 4] = ["ocr-result", "history", "settings", "save-workbench"];
    let mut hidden: Vec<String> = Vec::new();
    for label in LABELS {
        if let Some(w) = app.get_webview_window(label) {
            if w.is_visible().unwrap_or(false) {
                let _ = w.hide();
                hidden.push(label.to_string());
            }
        }
    }
    let any = !hidden.is_empty();
    if let Ok(mut g) = state.aux_hidden.lock() {
        *g = hidden;
    }
    any
}

/// 恢复抓屏前隐藏的附属窗口（OCR 结果窗重新打开时仍会按当前设置更新置顶状态）。
fn restore_aux_windows(app: &AppHandle, state: &AppState) {
    let labels: Vec<String> = state
        .aux_hidden
        .lock()
        .map(|mut g| std::mem::take(&mut *g))
        .unwrap_or_default();
    for label in labels {
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.show();
        }
    }
}

/// 结束本次截图：隐藏所有覆盖层、释放冻结帧、恢复之前隐藏的贴图。
fn finish_capture(app: &AppHandle) {
    let state = app.state::<AppState>();
    hide_overlays(app, &state);
    state.overlays_visible.store(false, Ordering::SeqCst);
    if let Ok(mut g) = state.edit_bounds.lock() {
        *g = None;
    }
    if let Ok(mut g) = state.capture.lock() {
        *g = None;
    }
    if let Ok(mut g) = state.pending_region.lock() {
        *g = None;
    }
    if state.pins_hidden.swap(false, Ordering::SeqCst) {
        restore_pins(app, &state);
    }
    if let Some(ow) = app.get_webview_window("ocr-result") {
        // 直接 OCR 后取消截图时，结果窗不应继续永久置顶于其它程序之上。
        let _ = ow.set_always_on_top(false);
    }
    restore_aux_windows(app, &state);
}

/// 核心截图入口：隐藏贴图 → 抓取整个虚拟桌面 → 预热/定位覆盖层 → 显示并聚焦鼠标所在显示器。
pub fn start_capture(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let delay = state.settings.lock().map(|g| g.screenshot_delay).unwrap_or(0);
    if delay > 0
        && !state.overlays_visible.load(Ordering::SeqCst)
        && !state.delay_pending.swap(true, Ordering::SeqCst)
    {
        let app = app.clone();
        debug_log(format!("capture: delayed {delay}s"));
        std::thread::Builder::new().name("snapcard-delay".into()).spawn(move || {
            std::thread::sleep(Duration::from_secs(delay as u64));
            app.state::<AppState>().delay_pending.store(false, Ordering::SeqCst);
            if let Err(e) = start_capture_inner(&app, None) { debug_log(format!("capture: delayed start failed: {e}")); }
        }).map_err(|e| format!("创建延时截图任务失败: {e}"))?;
        return Ok(());
    }
    start_capture_inner(app, None)
}

pub fn repeat_last_capture(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let region = state.settings.lock().ok().and_then(|g| g.last_region.clone())
        .ok_or_else(|| "还没有可重复的选区，请先完成一次截图".to_string())?;
    debug_log(format!("capture: repeat last region ({},{},{}x{})", region.x, region.y, region.width, region.height));
    start_capture_inner(app, Some(region))
}

fn start_capture_inner(app: &AppHandle, pending: Option<SavedRegion>) -> Result<(), String> {
    let state = app.state::<AppState>();
    if state
        .overlays_visible
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        debug_log("capture: ignored (overlay already active)");
        return Ok(());
    }
    if let Ok(mut g) = state.edit_bounds.lock() {
        *g = None;
    }
    if let Ok(mut g) = state.pending_region.lock() {
        *g = pending;
    }
    let result = (|| -> Result<(), String> {
        // 1. 贴图不入镜：先隐藏已有贴图，等当前屏幕刷新完成再抓屏。
        let had_pins = {
            let pins = state.pins.lock().map_err(|_| "pins lock poisoned".to_string())?;
            let mut hid = false;
            for id in pins.keys() {
                if let Some(w) = app.get_webview_window(&pin_label(*id)) {
                    let _ = w.hide();
                    hid = true;
                }
            }
            hid
        };
        if had_pins {
            state.pins_hidden.store(true, Ordering::SeqCst);
        }
        let hid_aux = hide_aux_windows(app, &state);
        if had_pins || hid_aux {
            #[cfg(target_os = "windows")]
            unsafe {
                let _ = windows::Win32::Graphics::Dwm::DwmFlush();
            }
            std::thread::sleep(Duration::from_millis(24));
        }

        // 2. 每次抓屏刷新显示器布局（分辨率/缩放/排列可能在托盘驻留期间变化）。
        let monitors = query_monitors(app)?;
        if monitors.is_empty() {
            return Err("没有检测到显示器".into());
        }
        *state.monitors.lock().map_err(|_| "monitors lock poisoned".to_string())? =
            monitors.clone();

        // 3. 抓取并冻结整帧。
        let cap = capture::Capture::grab()?;
        debug_log(format!(
            "capture: frozen virtual desktop {}x{} at ({},{}), monitors={}",
            cap.width,
            cap.height,
            cap.virtual_x,
            cap.virtual_y,
            monitors.len()
        ));
        *state.capture.lock().map_err(|_| "capture lock poisoned".to_string())? = Some(cap);

        // 4. 准备并定位覆盖层窗口，通知前端拉取冻结帧。
        //    先以 alpha=1/255 无激活显示（肉眼不可见），让 WebView 在真实可见状态下绘制；
        //    等前端确认冻结帧已画进 canvas 并提交后，overlay_present 才恢复不透明并聚焦。
        ensure_overlays(app, &monitors)?;
        stage_overlays_for_paint(app, &monitors);

        // 5. 记录鼠标所在显示器；不透明呈现由 overlay_present 在首帧就绪后完成。
        let cursor = cursor_pos().unwrap_or((0, 0));
        let active = monitors
            .iter()
            .find(|m| {
                cursor.0 >= m.x
                    && cursor.0 < m.x + m.width as i32
                    && cursor.1 >= m.y
                    && cursor.1 < m.y + m.height as i32
            })
            .map(|m| m.index)
            .unwrap_or(0);
        state.active_monitor.store(active, Ordering::SeqCst);
        let _ = app.emit("capture-ready", ());
        Ok(())
    })();

    if let Err(e) = &result {
        debug_log(format!("capture: start_capture failed: {e}"));
        state.overlays_visible.store(false, Ordering::SeqCst);
        if let Ok(mut g) = state.edit_bounds.lock() {
            *g = None;
        }
        hide_overlays(app, &state);
        if state.pins_hidden.swap(false, Ordering::SeqCst) {
            restore_pins(app, &state);
        }
        restore_aux_windows(app, &state);
    }
    result
}

// ───────────────────────────── 热键 / 托盘 / 单实例 ─────────────────────────────

#[cfg(target_os = "windows")]
fn spawn_hotkey_thread(app: AppHandle) {
    use std::thread;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY};

    let _ = thread::Builder::new()
        .name("snapcard-hotkey".into())
        .spawn(move || unsafe {
            const HOTKEY_ID: i32 = 0x5343;
            const REPEAT_HOTKEY_ID: i32 = 0x5344;
            const MOD_NOREPEAT: u32 = 0x4000;
            let mut applied_mods = u32::MAX;
            let mut applied_vk = u32::MAX;
            let mut applied_repeat_mods = u32::MAX;
            let mut applied_repeat_vk = u32::MAX;
            let mut msg = MSG::default();
            loop {
                // 设置页更改热键时写入这两个原子量；本线程负责注销旧热键并注册新热键。
                let want_mods = HOTKEY_MODS.load(Ordering::SeqCst);
                let want_vk = HOTKEY_VK.load(Ordering::SeqCst);
                if want_mods != applied_mods || want_vk != applied_vk {
                    if applied_vk != u32::MAX {
                        let _ = UnregisterHotKey(None, HOTKEY_ID);
                    }
                    let mods = HOT_KEY_MODIFIERS(want_mods | MOD_NOREPEAT);
                    match RegisterHotKey(None, HOTKEY_ID, mods, want_vk) {
                        Ok(()) => debug_log(format!(
                            "hotkey: registered mods=0x{want_mods:x} vk=0x{want_vk:x}"
                        )),
                        Err(e) => debug_log(format!(
                            "hotkey: register failed mods=0x{want_mods:x} vk=0x{want_vk:x}: {e}"
                        )),
                    }
                    applied_mods = want_mods;
                    applied_vk = want_vk;
                }
                let want_rmods = REPEAT_HOTKEY_MODS.load(Ordering::SeqCst);
                let want_rvk = REPEAT_HOTKEY_VK.load(Ordering::SeqCst);
                if want_rmods != applied_repeat_mods || want_rvk != applied_repeat_vk {
                    if applied_repeat_vk != u32::MAX { let _ = UnregisterHotKey(None, REPEAT_HOTKEY_ID); }
                    if want_rvk != 0 {
                        match RegisterHotKey(None, REPEAT_HOTKEY_ID, HOT_KEY_MODIFIERS(want_rmods | MOD_NOREPEAT), want_rvk) {
                            Ok(()) => debug_log(format!("hotkey: repeat registered mods=0x{want_rmods:x} vk=0x{want_rvk:x}")),
                            Err(e) => debug_log(format!("hotkey: repeat register failed: {e}")),
                        }
                    }
                    applied_repeat_mods = want_rmods;
                    applied_repeat_vk = want_rvk;
                }
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == HOTKEY_ID {
                        let app_for_capture = app.clone();
                        let _ = thread::Builder::new()
                            .name("snapcard-capture".into())
                            .spawn(move || {
                                if let Err(e) = start_capture(&app_for_capture) {
                                    debug_log(format!("hotkey: capture failed: {e}"));
                                }
                            });
                    } else if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == REPEAT_HOTKEY_ID {
                        let app_for_repeat = app.clone();
                        let _ = thread::Builder::new().name("snapcard-repeat".into()).spawn(move || {
                            if let Err(e) = repeat_last_capture(&app_for_repeat) {
                                debug_log(format!("hotkey: repeat failed: {e}"));
                            }
                        });
                    }
                }
                thread::sleep(Duration::from_millis(12));
            }
        });
}

/// 托盘图标位置：Windows 11 的 `NotifyIconSettings\<hash>\IsPromoted` 控制图标是在
/// 任务栏右下角常驻（1），还是收进 ^「小托盘」的隐藏图标面板（0）。
/// SnapCard 默认收进小托盘，不占用右下角；设置页可开启“固定显示在任务栏”改为常驻。
/// Explorer 会实时响应这个值。
#[cfg(target_os = "windows")]
fn set_current_tray_promoted(pinned: bool) -> Result<bool, String> {
    use std::ptr::null_mut;
    use windows::core::{w, PCWSTR, PWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_VALUE_TYPE,
    };

    let exe = std::env::current_exe()
        .map_err(|e| format!("current_exe: {e}"))?
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase();
    unsafe {
        let mut root = HKEY(null_mut());
        let opened = RegOpenKeyExW(
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            w!("Control Panel\\NotifyIconSettings"),
            0,
            KEY_READ | KEY_SET_VALUE,
            &mut root,
        );
        if opened.is_err() {
            return Err(format!("RegOpenKeyExW(NotifyIconSettings): {:?}", opened));
        }
        let mut found = false;
        let mut idx = 0u32;
        loop {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let r = RegEnumKeyExW(
                root,
                idx,
                PWSTR(name.as_mut_ptr()),
                &mut len,
                None,
                PWSTR(null_mut()),
                None,
                None,
            );
            if r.is_err() {
                break;
            }
            idx += 1;
            let mut sub: Vec<u16> = name[..len as usize].to_vec();
            sub.push(0);
            let mut child = HKEY(null_mut());
            if RegOpenKeyExW(root, PCWSTR(sub.as_ptr()), 0, KEY_READ | KEY_SET_VALUE, &mut child)
                .is_err()
            {
                continue;
            }
            let mut ty = REG_VALUE_TYPE(0);
            let mut cb = 0u32;
            let q = RegQueryValueExW(
                child,
                w!("ExecutablePath"),
                None,
                Some(&mut ty),
                None,
                Some(&mut cb),
            );
            if q.is_ok() && cb > 0 {
                let mut buf = vec![0u8; cb as usize];
                let q2 = RegQueryValueExW(
                    child,
                    w!("ExecutablePath"),
                    None,
                    Some(&mut ty),
                    Some(buf.as_mut_ptr()),
                    Some(&mut cb),
                );
                if q2.is_ok() {
                    let units: Vec<u16> = buf[..cb as usize]
                        .chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .collect();
                    let path = String::from_utf16_lossy(&units)
                        .trim_end_matches('\0')
                        .replace('/', "\\")
                        .to_lowercase();
                    if path == exe {
                        let value = if pinned { 1u32 } else { 0u32 };
                        let set = RegSetValueExW(
                            child,
                            w!("IsPromoted"),
                            0,
                            REG_DWORD,
                            Some(&value.to_le_bytes()),
                        );
                        if set.is_ok() {
                            found = true;
                            let key = String::from_utf16_lossy(&sub[..len as usize]);
                            if pinned {
                                debug_log(format!(
                                    "tray: pinned to taskbar notification area (IsPromoted=1, key={key})"
                                ));
                            } else {
                                debug_log(format!(
                                    "tray: placed in overflow small tray (IsPromoted=0, key={key})"
                                ));
                            }
                        }
                    }
                }
            }
            let _ = RegCloseKey(child);
        }
        let _ = RegCloseKey(root);
        Ok(found)
    }
}

#[cfg(not(target_os = "windows"))]
fn set_current_tray_promoted(_pinned: bool) -> Result<bool, String> {
    Ok(false)
}

/// 托盘单击/双击仲裁：单击延迟到系统双击间隔之后再截图，双击则打开设置页。
/// 注意：tray-icon 的 Windows 隐藏窗口没有 CS_DBLCLKS 样式，真实鼠标双击不会产生
/// WM_LBUTTONDBLCLK / TrayIconEvent::DoubleClick，而是两次 Click(Up)。因此必须按两次
/// 抬起的间隔自行识别双击；原生 DoubleClick 分支仅作为兼容补充。
static TRAY_CLICK_GEN: AtomicU64 = AtomicU64::new(0);
static TRAY_IGNORE_UP: AtomicBool = AtomicBool::new(false);
static TRAY_LAST_UP: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayClickAction {
    /// 双击末尾的第二次抬起，属于双击序列，不当作新的单击。
    IgnoreTail,
    /// 暂定为单击，等待一代 token 经过双击间隔后确认。
    Pending(u64),
    /// 双击：打开设置页，同时取消所有挂起的单击。
    OpenSettings,
}

fn tray_arbiter_click_up_at(now: Instant, window: Duration) -> TrayClickAction {
    if TRAY_IGNORE_UP.swap(false, Ordering::SeqCst) {
        return TrayClickAction::IgnoreTail;
    }
    let mut last = TRAY_LAST_UP.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(prev) = *last {
        if now.saturating_duration_since(prev) <= window {
            // 第二次抬起落在系统双击窗口内：这就是一次真实双击。
            // 清掉记录并推进代数，让第一次抬起排队的截图线程作废；第二次不再排新线程。
            *last = None;
            TRAY_CLICK_GEN.fetch_add(1, Ordering::SeqCst);
            return TrayClickAction::OpenSettings;
        }
    }
    *last = Some(now);
    let gen = TRAY_CLICK_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    TrayClickAction::Pending(gen)
}

fn tray_arbiter_double_click() -> TrayClickAction {
    // 代数变化使双击之前排队的单击失效；标记吞掉紧接着的第二次抬起。
    TRAY_CLICK_GEN.fetch_add(1, Ordering::SeqCst);
    *TRAY_LAST_UP.lock().unwrap_or_else(|e| e.into_inner()) = None;
    TRAY_IGNORE_UP.store(true, Ordering::SeqCst);
    TrayClickAction::OpenSettings
}

fn tray_arbiter_still_pending(gen: u64) -> bool {
    TRAY_CLICK_GEN.load(Ordering::SeqCst) == gen
}

fn tray_double_click_ms() -> u32 {
    #[cfg(target_os = "windows")]
    let ms = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
    #[cfg(not(target_os = "windows"))]
    let ms = 500u32;
    // 防御性限制：过短无法区分双击，过长会让单击截图显得迟钝。
    ms.clamp(200, 1000)
}

/// 比较两次抬起的时间窗口：在系统双击时间上留 60ms 余量，避免第二次抬起
/// 恰好略晚于第一次的确认定时器而被误判为单击截图。
fn tray_double_click_window() -> Duration {
    Duration::from_millis((tray_double_click_ms() as u64 + 60).min(1060))
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let hotkey_label = app
        .state::<AppState>()
        .settings
        .lock()
        .map(|g| g.hotkey.clone())
        .unwrap_or_else(|_| "F1".into());
    let hint = MenuItem::with_id(app, "hint", "单击截图 · 双击打开设置 · 右键菜单", false, None::<&str>)?;
    let shot = MenuItem::with_id(app, "capture", "截图", true, None::<&str>)?;
    let repeat_item = MenuItem::with_id(app, "repeat", "重截上次区域", true, None::<&str>)?;
    let history_item = MenuItem::with_id(app, "history", "历史记录…", true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "settings", "设置…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 SnapCard", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&hint, &shot, &repeat_item, &history_item, &settings_item, &quit])?;

    let mut builder = TrayIconBuilder::with_id("snapcard-tray")
        .tooltip(format!("SnapCard · 按 {hotkey_label} 截图 · 双击设置"))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            if event.id() == "quit" {
                app.exit(0);
            } else if event.id() == "capture" {
                let handle = app.clone();
                std::thread::spawn(move || {
                    let _ = start_capture(&handle);
                });
            } else if event.id() == "history" {
                let handle = app.clone();
                std::thread::spawn(move || {
                    if let Err(e) = show_history_window(&handle) {
                        debug_log(format!("history: open failed: {e}"));
                    }
                });
            } else if event.id() == "repeat" {
                let handle = app.clone();
                std::thread::spawn(move || {
                    if let Err(e) = repeat_last_capture(&handle) { debug_log(format!("tray: repeat failed: {e}")); }
                });
            } else if event.id() == "settings" {
                let handle = app.clone();
                std::thread::spawn(move || {
                    if let Err(e) = show_settings_window(&handle) {
                        debug_log(format!("settings: open failed: {e}"));
                    }
                });
            }
        })
        .on_tray_icon_event(|tray, event| match event {
            // 兼容窗口类带 CS_DBLCLKS 时系统发出的原生 DoubleClick：取消待执行单击并吞掉尾随抬起。
            TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                if tray_arbiter_double_click() == TrayClickAction::OpenSettings {
                    debug_log("tray: native double-click -> open settings");
                    let handle = tray.app_handle().clone();
                    std::thread::spawn(move || {
                        if let Err(e) = show_settings_window(&handle) {
                            debug_log(format!("tray: double-click open settings failed: {e}"));
                        }
                    });
                }
            }
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => {
                // 单击要等过系统双击间隔再确认；期间第二次 Click(Up) 到达即按双击打开设置，
                // 同时推进代数让第一次排队的截图作废。
                let window = tray_double_click_window();
                match tray_arbiter_click_up_at(Instant::now(), window) {
                    TrayClickAction::IgnoreTail => {
                        debug_log("tray: ignored second click-up of double-click");
                    }
                    TrayClickAction::Pending(gen) => {
                        let handle = tray.app_handle().clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(window);
                            if tray_arbiter_still_pending(gen) {
                                debug_log("tray: single-click confirmed -> capture");
                                if let Err(e) = start_capture(&handle) {
                                    debug_log(format!("tray: single-click capture failed: {e}"));
                                }
                            } else {
                                debug_log("tray: pending single-click cancelled (double-click)");
                            }
                        });
                    }
                    TrayClickAction::OpenSettings => {
                        debug_log("tray: double-click (two click-ups) -> open settings");
                        let handle = tray.app_handle().clone();
                        std::thread::spawn(move || {
                            if let Err(e) = show_settings_window(&handle) {
                                debug_log(format!("tray: double-click open settings failed: {e}"));
                            }
                        });
                    }
                }
            }
            _ => {}
        });
    // 显式嵌入 32×32 图标：不依赖运行环境是否能取到 default_window_icon。
    match tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png")) {
        Ok(icon) => {
            builder = builder.icon(icon);
            debug_log("tray: using embedded 32x32 icon");
        }
        Err(e) => {
            debug_log(format!("tray: embedded icon decode failed: {e}"));
            if let Some(icon) = app.default_window_icon() {
                builder = builder.icon(icon.clone());
            }
        }
    }
    let tray = builder.build(app)?;
    let _ = tray.set_visible(true);
    debug_log("tray: registered id=snapcard-tray");

    // 稍等 Explorer 为新图标写入 NotifyIconSettings 条目，再按设置放到小托盘或固定在任务栏。
    #[cfg(target_os = "windows")]
    {
        let tray_pinned = app
            .state::<AppState>()
            .settings
            .lock()
            .map(|g| g.tray_pinned)
            .unwrap_or(false);
        std::thread::spawn(move || {
            for attempt in 0..14u32 {
                std::thread::sleep(Duration::from_millis(if attempt == 0 { 220 } else { 350 }));
                match set_current_tray_promoted(tray_pinned) {
                    Ok(true) => return,
                    Ok(false) => {
                        if attempt == 13 {
                            debug_log("tray: NotifyIconSettings entry not found; tray placement unchanged");
                        }
                    }
                    Err(e) => {
                        if attempt == 13 {
                            debug_log(format!("tray: placement update failed: {e}"));
                        }
                    }
                }
            }
        });
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn acquire_single_instance() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::GetLastError;
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        match CreateMutexW(None, false, w!("Local\\SnapCard.SingleInstance.v1")) {
            Ok(handle) => {
                let already = GetLastError().0 == 183; // ERROR_ALREADY_EXISTS
                if already {
                    false
                } else {
                    let _keep_alive = handle;
                    true
                }
            }
            Err(e) => {
                debug_log(format!("single instance mutex failed: {e}"));
                true
            }
        }
    }
}

#[cfg(target_os = "windows")]
#[derive(Clone, Copy)]
enum ActivateKind {
    OpenSettings,
    Capture,
}

/// 二次启动的两个意图事件：普通启动/双击桌面快捷方式 = 打开设置页；仅 `--capture`
/// 才通知已有实例截图。开机自启（`--autostart`）重复启动不发送任何事件。
#[cfg(target_os = "windows")]
fn create_activation_events() -> (Option<isize>, Option<isize>) {
    use windows::core::w;
    use windows::Win32::System::Threading::CreateEventW;
    unsafe {
        let settings = match CreateEventW(None, false, false, w!("Local\\SnapCard.OpenSettings.v1")) {
            Ok(handle) => Some(handle.0 as isize),
            Err(e) => {
                debug_log(format!("single instance: create open-settings event failed: {e}"));
                None
            }
        };
        let capture = match CreateEventW(None, false, false, w!("Local\\SnapCard.Capture.v1")) {
            Ok(handle) => Some(handle.0 as isize),
            Err(e) => {
                debug_log(format!("single instance: create capture event failed: {e}"));
                None
            }
        };
        (settings, capture)
    }
}

#[cfg(target_os = "windows")]
fn signal_existing_instance(kind: ActivateKind) {
    use windows::core::w;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
    unsafe {
        let (name, label) = match kind {
            ActivateKind::OpenSettings => (w!("Local\\SnapCard.OpenSettings.v1"), "open-settings"),
            ActivateKind::Capture => (w!("Local\\SnapCard.Capture.v1"), "capture"),
        };
        match OpenEventW(EVENT_MODIFY_STATE, false, name) {
            Ok(event) => {
                let _ = SetEvent(event);
                let _ = CloseHandle(event);
                debug_log(format!("single instance: signaled existing instance ({label})"));
            }
            Err(e) => debug_log(format!("single instance: open {label} event failed: {e}")),
        }
    }
}

// ───────────────────────────── 导出：复制 / 保存 / 贴图 ─────────────────────────────

fn raw_body(request: &tauri::ipc::Request<'_>) -> Result<Vec<u8>, String> {
    match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => Ok(bytes.clone()),
        _ => Err("需要原始 PNG 字节负载".into()),
    }
}

fn copy_png_to_clipboard(png: &[u8]) -> Result<(), String> {
    clipboard::set_image_png(png)?;
    debug_log(format!("clipboard: image copied ({} PNG bytes)", png.len()));
    Ok(())
}

fn png_dimensions(png: &[u8]) -> Result<(u32, u32), String> {
    let reader = image::ImageReader::new(std::io::Cursor::new(png))
        .with_guessed_format()
        .map_err(|e| format!("无法识别 PNG: {e}"))?;
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| format!("读取 PNG 尺寸失败: {e}"))?;
    Ok((w, h))
}

/// 只负责选路径并落盘；阻塞式原生对话框，必须放在后台线程里跑。
fn pick_path_and_write(
    data: &[u8],
    default_name: &str,
    start_dir: Option<&str>,
    format: &str,
) -> Result<bool, String> {
    Ok(pick_path_and_write_path(data, default_name, start_dir, format)?.is_some())
}

fn pick_path_and_write_path(
    data: &[u8],
    default_name: &str,
    start_dir: Option<&str>,
    format: &str,
) -> Result<Option<std::path::PathBuf>, String> {
    let (label, ext, filter_exts): (&str, &str, &[&str]) = match format {
        "jpeg" => ("JPEG 图片", "jpg", &["jpg", "jpeg"]),
        "webp" => ("WebP 图片", "webp", &["webp"]),
        _ => ("PNG 图片", "png", &["png"]),
    };
    let mut dialog = rfd::FileDialog::new()
        .add_filter(label, filter_exts)
        .set_file_name(default_name);
    if let Some(dir) = start_dir {
        let dir = dir.trim().trim_matches('"');
        if !dir.is_empty() && std::path::Path::new(dir).is_dir() {
            dialog = dialog.set_directory(dir);
        }
    }
    let chosen = dialog.save_file();
    match chosen {
        Some(mut path) => {
            if path.extension().is_none() {
                path.set_extension(ext);
            }
            std::fs::write(&path, data).map_err(|e| format!("写入文件失败: {e}"))?;
            debug_log(format!("save: wrote {} bytes to {}", data.len(), path.display()));
            Ok(Some(path))
        }
        None => Ok(None),
    }
}

/// 保存目录按需创建；保存工作台/另存框也要优先使用配置目录，即使它尚未由首次保存创建。
fn ensure_save_directory(dir: &str) {
    if dir.trim().is_empty() {
        return;
    }
    let path = std::path::Path::new(dir);
    if !path.is_dir() {
        if let Err(e) = std::fs::create_dir_all(path) {
            debug_log(format!("save: cannot prepare save directory {}: {e}", path.display()));
        }
    }
}

/// 自动保存：在默认目录写 `SnapCard_时间.png`；同一秒重名时追加 `_2`、`_3`…
fn auto_save_file(data: &[u8], default_name: &str, dir: &str) -> Result<std::path::PathBuf, String> {
    let dir_path = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir_path)
        .map_err(|e| format!("创建保存目录失败 ({}): {e}", dir_path.display()))?;
    let base = std::path::Path::new(default_name);
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("SnapCard");
    let ext = base.extension().and_then(|s| s.to_str()).unwrap_or("png");
    let mut path = dir_path.join(default_name);
    let mut n = 2u32;
    while path.exists() {
        path = dir_path.join(format!("{stem}_{n}.{ext}"));
        n += 1;
    }
    std::fs::write(&path, data).map_err(|e| format!("写入文件失败 ({}): {e}", path.display()))?;
    debug_log(format!(
        "save: auto-saved {} bytes to {}",
        data.len(),
        path.display()
    ));
    Ok(path)
}

fn monitor_under_cursor(app: &AppHandle, cx: i32, cy: i32) -> Option<tauri::Monitor> {
    app.monitor_from_point(cx as f64, cy as f64)
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten())
}

/// 在鼠标附近新建一个置顶透明贴图窗口；尺寸按原图像素适配当前显示器。
fn spawn_pin_window(app: &AppHandle, id: u32, img_w: u32, img_h: u32) -> Result<(), String> {
    let cursor = cursor_pos().unwrap_or((200, 200));
    let (mx, my, mw, mh, scale) = match monitor_under_cursor(app, cursor.0, cursor.1) {
        Some(m) => {
            let p = m.position();
            let s = m.size();
            (
                p.x as f64,
                p.y as f64,
                s.width as f64,
                s.height as f64,
                if m.scale_factor() > 0.1 { m.scale_factor() } else { 1.0 },
            )
        }
        None => (0.0, 0.0, 1920.0, 1080.0, 1.0),
    };
    let fit = ((mw * 0.8) / img_w as f64)
        .min((mh * 0.8) / img_h as f64)
        .min(1.0);
    let pw = ((img_w as f64 * fit).round()).max(16.0);
    let ph = ((img_h as f64 * fit).round()).max(16.0);
    let px = (cursor.0 as f64 + 18.0)
        .min(mx + mw - pw - 12.0)
        .max(mx + 12.0);
    let py = (cursor.1 as f64 + 18.0)
        .min(my + mh - ph - 12.0)
        .max(my + 12.0);

    let label = pin_label(id);
    let win = WebviewWindowBuilder::new(
        app,
        label.as_str(),
        WebviewUrl::App(format!("pin.html?id={id}").into()),
    )
    .title("SnapCard Pin…")
    .inner_size((pw / scale).max(16.0), (ph / scale).max(16.0))
    .position(px / scale, py / scale)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .decorations(false)
    .transparent(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .shadow(false)
    .focused(true)
    .build()
    .map_err(|e| format!("创建贴图窗口失败: {e}"))?;
    // 用物理像素对齐，保证初始显示为原图 1:1 像素（受 80% 屏幕上限约束）。
    let _ = win.set_position(Position::Physical(PhysicalPosition::new(
        px.round() as i32,
        py.round() as i32,
    )));
    let _ = win.set_size(Size::Physical(PhysicalSize::new(pw as u32, ph as u32)));
    debug_log(format!(
        "pin: created id={id} image={img_w}x{img_h} window={pw}x{ph} at ({px},{py})"
    ));
    Ok(())
}

// ───────────────────────────── Tauri 命令 ─────────────────────────────

/// 返回当前显示器覆盖层的冻结帧：`[width u32 LE][height u32 LE][x i32 LE][y i32 LE][RGBA8...]`。
#[tauri::command]
fn get_frame(monitor: usize, state: State<'_, AppState>) -> Result<tauri::ipc::Response, String> {
    let cap_guard = state
        .capture
        .lock()
        .map_err(|_| "capture lock poisoned".to_string())?;
    let cap = cap_guard
        .as_ref()
        .ok_or_else(|| "当前没有活动截图".to_string())?;
    let monitors = state
        .monitors
        .lock()
        .map_err(|_| "monitors lock poisoned".to_string())?;
    let m = monitors
        .iter()
        .find(|m| m.index == monitor)
        .ok_or_else(|| format!("未知显示器 {monitor}"))?;
    let data = cap.slice(m.x, m.y, m.width, m.height)?;
    let mut out = Vec::with_capacity(data.len() + 16);
    out.extend_from_slice(&m.width.to_le_bytes());
    out.extend_from_slice(&m.height.to_le_bytes());
    out.extend_from_slice(&m.x.to_le_bytes());
    out.extend_from_slice(&m.y.to_le_bytes());
    out.extend_from_slice(&data);
    Ok(tauri::ipc::Response::new(out))
}

/// 覆盖层脚本就绪时询问：当前是否正处于一次截图会话（闭合启动瞬间的事件竞争）。
#[tauri::command]
fn overlay_boot(state: State<'_, AppState>) -> bool {
    state.overlays_visible.load(Ordering::SeqCst)
}

#[tauri::command]
fn get_pending_region(state: State<'_, AppState>) -> Option<SavedRegion> {
    state.pending_region.lock().ok().and_then(|g| g.clone())
}

#[tauri::command]
fn remember_region(state: State<'_, AppState>, x: i32, y: i32, width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 { return Ok(()); }
    let mut guard = state.settings.lock().map_err(|_| "settings lock poisoned")?;
    guard.last_region = Some(SavedRegion { x, y, width, height });
    guard.store()
}

#[tauri::command]
fn repeat_last_region(app: AppHandle) -> Result<(), String> {
    repeat_last_capture(&app)
}

/// 覆盖层前端已把冻结帧绘制并提交到合成器：稍候片刻再恢复不透明并聚焦，避免冷启动首帧
/// 纹理上传晚于 rAF 时在恢复不透明的一瞬间读到旧的黑色表面。等待在阻塞线程，不卡主线程。
#[tauri::command]
async fn overlay_present(app: AppHandle, monitor: usize) -> Result<(), String> {
    if !app.state::<AppState>().overlays_visible.load(Ordering::SeqCst) {
        return Ok(());
    }
    let Some(w) = app.get_webview_window(&overlay_label(monitor)) else {
        return Ok(());
    };
    let _ = w.set_always_on_top(true);
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        // 80ms 约 5 帧：alpha=1 时对用户不可见（白底只差 1 个灰度级），足够 DWM 收到冷首帧。
        std::thread::sleep(std::time::Duration::from_millis(80));
        let state = app.state::<AppState>();
        if !state.overlays_visible.load(Ordering::SeqCst) {
            return Ok(());
        }
        #[cfg(target_os = "windows")]
        unsafe {
            if let Ok(hwnd) = w.hwnd() {
                use windows::Win32::Foundation::COLORREF;
                use windows::Win32::UI::WindowsAndMessaging::{SetLayeredWindowAttributes, LWA_ALPHA};
                let native = windows::Win32::Foundation::HWND(hwnd.0 as *mut std::ffi::c_void);
                SetLayeredWindowAttributes(native, COLORREF(0), 255, LWA_ALPHA)
                    .map_err(|e| format!("显示覆盖层失败: {e}"))?;
            }
        }
        w.show().map_err(|e| format!("显示覆盖层失败: {e}"))?;
        if state.active_monitor.load(Ordering::SeqCst) == monitor {
            focus_window(&w);
        }
        debug_log(format!("overlay: presented monitor={monitor}"));
        Ok(())
    })
    .await
    .map_err(|e| format!("覆盖层显示任务异常: {e}"))?
}

#[tauri::command]
fn cancel_capture(app: AppHandle) {
    debug_log("capture: cancelled");
    finish_capture(&app);
}

// ───────────────────────────── 设置页与运行时应用 ─────────────────────────────

static HOTKEY_MODS: AtomicU32 = AtomicU32::new(0);
static HOTKEY_VK: AtomicU32 = AtomicU32::new(0x70);
static REPEAT_HOTKEY_MODS: AtomicU32 = AtomicU32::new(0);
static REPEAT_HOTKEY_VK: AtomicU32 = AtomicU32::new(0x72);

/// 开机自动启动：写入/删除 HKCU\Software\Microsoft\Windows\CurrentVersion\Run 的 SnapCard 值。
#[cfg(target_os = "windows")]
fn set_auto_start(enabled: bool) -> Result<(), String> {
    use std::ptr::null_mut;
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };
    unsafe {
        let mut key = HKEY(null_mut());
        let opened = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            0,
            KEY_SET_VALUE,
            &mut key,
        );
        if opened.is_err() {
            return Err(format!("打开开机启动注册表项失败: {opened:?}"));
        }
        let result = if enabled {
            match std::env::current_exe() {
                Ok(exe) => {
                    // 开机自启必须静默驻留托盘，不能像手动双击快捷方式那样弹出设置页。
                    let cmd = format!("\"{}\" --autostart", exe.display());
                    let bytes: Vec<u8> = cmd
                        .encode_utf16()
                        .chain(std::iter::once(0u16))
                        .flat_map(|u| u.to_le_bytes())
                        .collect();
                    let r = RegSetValueExW(key, w!("SnapCard"), 0, REG_SZ, Some(&bytes));
                    if r.is_err() {
                        Err(format!("写入开机启动项失败: {r:?}"))
                    } else {
                        debug_log(format!("settings: auto-start enabled -> {cmd}"));
                        Ok(())
                    }
                }
                Err(e) => Err(format!("获取当前程序路径失败: {e}")),
            }
        } else {
            // 值不存在时删除会返回 ERROR_FILE_NOT_FOUND，这里视为成功。
            let _ = RegDeleteValueW(key, w!("SnapCard"));
            debug_log("settings: auto-start disabled");
            Ok(())
        };
        let _ = RegCloseKey(key);
        result
    }
}

#[cfg(not(target_os = "windows"))]
fn set_auto_start(_enabled: bool) -> Result<(), String> {
    Ok(())
}

fn apply_runtime_settings(app: &AppHandle, s: &Settings) {
    if let Some((mods, vk)) = settings::parse_hotkey(&s.hotkey) {
        HOTKEY_MODS.store(mods, Ordering::SeqCst);
        HOTKEY_VK.store(vk, Ordering::SeqCst);
    }
    match settings::parse_hotkey(&s.repeat_hotkey) {
        Some((mods, vk)) => { REPEAT_HOTKEY_MODS.store(mods, Ordering::SeqCst); REPEAT_HOTKEY_VK.store(vk, Ordering::SeqCst); }
        None => { REPEAT_HOTKEY_MODS.store(0, Ordering::SeqCst); REPEAT_HOTKEY_VK.store(0, Ordering::SeqCst); }
    }
    if let Some(tray) = app.tray_by_id("snapcard-tray") {
        let _ = tray.set_tooltip(Some(format!("SnapCard · 按 {} 截图 · 双击设置", s.hotkey)));
    }
    match set_current_tray_promoted(s.tray_pinned) {
        Ok(true) => {}
        Ok(false) => {
            debug_log("tray: placement update skipped (NotifyIconSettings entry not found)")
        }
        Err(e) => {
            debug_log(format!("tray: placement update failed: {e}"))
        }
    }
    let _ = app.emit("settings-changed", s);
}

fn show_settings_window(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("settings.html".into()))
        .title("SnapCard 设置")
        .inner_size(900.0, 656.0)
        .min_inner_size(840.0, 600.0)
        .resizable(true)
        .maximizable(false)
        .center()
        .build()
        .map_err(|e| format!("创建设置窗口失败: {e}"))?;
    let _ = win.set_focus();
    debug_log("settings: window opened");
    Ok(())
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Settings {
    state
        .settings
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

#[tauri::command]
fn update_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<Settings, String> {
    let clean = settings.sanitize();
    set_auto_start(clean.auto_start)?;
    clean.store()?;
    {
        let mut g = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        *g = clean.clone();
    }
    apply_runtime_settings(&app, &clean);
    debug_log(format!(
        "settings: updated hotkey={} auto_start={} tray_pinned={} color={} width={} text={} magnifier={} hints={} color_fmt={} auto_save={} save_dir={:?}",
        clean.hotkey,
        clean.auto_start,
        clean.tray_pinned,
        clean.default_color,
        clean.default_width,
        clean.text_size,
        clean.show_magnifier,
        clean.show_hints,
        clean.color_format,
        clean.auto_save,
        clean.save_dir
    ));
    debug_log(format!("settings: shortcuts={:?}", clean.shortcuts));
    debug_log(format!(
        "settings: history enabled={} limit={} dir={:?}; copy_after_save={} translate_target={}",
        clean.history_enabled,
        clean.history_limit,
        clean.history_dir,
        clean.copy_after_save,
        clean.translate_target
    ));
    if let Err(e) = history::prune(&history::root_for(&clean.history_dir), clean.history_limit as usize) {
        debug_log(format!("history: prune after settings update failed: {e}"));
    }
    Ok(clean)
}

#[tauri::command]
fn reset_settings(app: AppHandle, state: State<'_, AppState>) -> Result<Settings, String> {
    let def = Settings::default();
    set_auto_start(false)?;
    def.store()?;
    {
        let mut g = state
            .settings
            .lock()
            .map_err(|_| "settings lock poisoned".to_string())?;
        *g = def.clone();
    }
    apply_runtime_settings(&app, &def);
    if let Err(e) = history::prune(&history::root_for(&def.history_dir), def.history_limit as usize) {
        debug_log(format!("history: prune after reset failed: {e}"));
    }
    debug_log("settings: reset to defaults");
    Ok(def)
}

#[tauri::command]
async fn pick_folder(current: String) -> Option<String> {
    // 原生文件夹选择框是阻塞调用，放到后台线程避免卡住 WebView/事件循环。
    tauri::async_runtime::spawn_blocking(move || {
        let mut dlg = rfd::FileDialog::new().set_title("选择默认保存目录");
        let trimmed = current.trim().trim_matches('"');
        if !trimmed.is_empty() {
            let p = std::path::PathBuf::from(trimmed);
            if p.is_dir() {
                dlg = dlg.set_directory(p);
            }
        }
        dlg.pick_folder()
            .map(|p| p.to_string_lossy().to_string())
    })
    .await
    .unwrap_or(None)
}

#[tauri::command]
async fn pick_history_folder(current: String) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut dlg = rfd::FileDialog::new().set_title("选择截图历史保存目录");
        let trimmed = current.trim().trim_matches('"');
        if !trimmed.is_empty() {
            let p = std::path::PathBuf::from(trimmed);
            if p.is_dir() {
                dlg = dlg.set_directory(p);
            }
        }
        dlg.pick_folder().map(|p| p.to_string_lossy().to_string())
    })
    .await
    .unwrap_or(None)
}

#[tauri::command]
fn open_data_dir() -> Result<(), String> {
    std::process::Command::new("explorer.exe")
        .arg(data_dir())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("打开数据目录失败: {e}"))
}

#[tauri::command]
fn close_settings(app: AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.close();
    }
}

#[tauri::command]
fn frontend_log(message: String) {
    debug_log(format!("ui: {message}"));
}

/// 复制纯文本（取色器复制颜色值、OCR 复制识别文本等）。
#[tauri::command]
fn copy_text(text: String) -> Result<(), String> {
    clipboard::set_text(&text)?;
    debug_log(format!("clipboard: text copied ({} chars)", text.chars().count()));
    Ok(())
}

/// 兼容旧前端的 OCR 命令：用内嵌 PP-OCRv6 small 本机模型识别 PNG（离线）。
/// 覆盖层把合成后的 PNG 字节作为原始请求体发来；耗时识别放到阻塞线程，避免卡住 UI。
#[tauri::command]
async fn ocr_image(request: tauri::ipc::Request<'_>) -> Result<String, String> {
    let png = raw_body(&request)?;
    debug_log(format!("ocr: start ({} PNG bytes)", png.len()));
    let text = tauri::async_runtime::spawn_blocking(move || ocr::recognize_png(&png))
        .await
        .map_err(|e| format!("OCR 任务异常: {e}"))??;
    debug_log(format!("ocr: done ({} chars)", text.chars().count()));
    Ok(text)
}

/// 识别选区内的二维码 / 条形码（纯本机解码，不打开链接、不联网）。
#[tauri::command]
async fn scan_codes(request: tauri::ipc::Request<'_>) -> Result<Vec<scan::ScanCode>, String> {
    let png = raw_body(&request)?;
    tauri::async_runtime::spawn_blocking(move || {
        let started=Instant::now();
        let found=scan::scan_png(&png)?;
        debug_log(format!("scan: codes={} elapsed={} ms", found.len(), started.elapsed().as_millis()));
        Ok(found)
    }).await.map_err(|e| format!("扫码任务异常: {e}"))?
}

/// 滚动长截图：隐藏覆盖层，在选区内发送鼠标滚轮逐帧抓取并拼接，返回 PNG。
#[tauri::command]
async fn long_capture(app: AppHandle, x: i32, y: i32, width: u32, height: u32) -> Result<tauri::ipc::Response, String> {
    if width < 40 || height < 80 || width > 4096 || height > 4096 {
        return Err("长截图选区需至少 40×80 且不超过 4096×4096".into());
    }
    let handle = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || -> Result<(Vec<u8>, u32, u32, usize), String> {
        let state = handle.state::<AppState>();
        hide_overlays(&handle, &state);
        std::thread::sleep(Duration::from_millis(180));
        let original_cursor = cursor_pos();
        #[cfg(target_os = "windows")]
        let work = (|| -> Result<(Vec<u8>, u32, u32, usize), String> {
            use windows::Win32::UI::Input::KeyboardAndMouse::{mouse_event, MOUSEEVENTF_WHEEL};
            use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;
            unsafe { let _ = SetCursorPos(x + (width / 2) as i32, y + (height / 2) as i32); }
            std::thread::sleep(Duration::from_millis(90));
            let first = capture::Capture::grab_region(x, y, width, height)?;
            let max_pixels = 72_000_000u64;
            let max_h = ((max_pixels / width.max(1) as u64) as u32).min(20_000).max(height);
            let mut stitcher = longshot::Stitcher::new(width, height, first, max_h);
            let mut frames = 1usize;
            let mut no_progress = 0u32;
            for _ in 0..60 {
                // 每次滚动两档，减少帧数与耗时；保持足够重叠供哈希匹配。
                unsafe { mouse_event(MOUSEEVENTF_WHEEL, 0, 0, -240, 0); }
                std::thread::sleep(Duration::from_millis(280));
                let next = capture::Capture::grab_region(x, y, width, height)?;
                frames += 1;
                match stitcher.push(&next) {
                    longshot::Added::Rows(n) => { no_progress = 0; debug_log(format!("longshot: +{n} rows -> {} px, frame {frames}", stitcher.height())); }
                    longshot::Added::Unchanged => { debug_log(format!("longshot: bottom reached after {} frames", frames - 1)); break; }
                    longshot::Added::HeightLimit => { debug_log(format!("longshot: height limit {} reached", stitcher.height())); break; }
                    longshot::Added::NoOverlap { best } => {
                        no_progress += 1;
                        debug_log(format!("longshot: no overlap best={best:.3} retry={no_progress}"));
                        if no_progress >= 2 { break; }
                        std::thread::sleep(Duration::from_millis(180));
                        let retry = capture::Capture::grab_region(x, y, width, height)?;
                        frames += 1;
                        match stitcher.push(&retry) {
                            longshot::Added::Rows(n) => { no_progress = 0; debug_log(format!("longshot: retry +{n} rows")); }
                            _ => break,
                        }
                    }
                }
            }
            let used_frames = frames.saturating_sub(1).max(1);
            if stitcher.height() <= height { return Err("画面没有可拼接的新内容（请确认选区覆盖的是可滚动页面）".into()); }
            let (rgba, total_h) = stitcher.finish();
            let img = image::RgbaImage::from_raw(width, total_h, rgba).ok_or_else(|| "长截图缓冲区尺寸异常".to_string())?;
            let mut out = Vec::new();
            image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .map_err(|e| format!("长截图 PNG 编码失败: {e}"))?;
            debug_log(format!("longshot: done {}x{} from {} scroll frames", width, total_h, used_frames));
            Ok((out, width, total_h, used_frames))
        })();
        #[cfg(not(target_os = "windows"))]
        let work: Result<(Vec<u8>, u32, u32, usize), String> = Err("长截图仅支持 Windows".into());
        #[cfg(target_os = "windows")]
        if let Some(p) = original_cursor { unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::SetCursorPos(p.0, p.1); } }
        work
    }).await.map_err(|e| format!("长截图任务异常: {e}"))?;
    match result {
        Ok((png, w, h, frames)) => {
            finish_capture(&app);
            debug_log(format!("longshot: result {w}x{h}, frames={frames}"));
            Ok(tauri::ipc::Response::new(png))
        }
        Err(e) => {
            let state = app.state::<AppState>();
            let active = state.active_monitor.load(Ordering::SeqCst);
            for m in state.monitors.lock().map(|g| g.clone()).unwrap_or_default() {
                if let Some(w) = app.get_webview_window(&overlay_label(m.index)) {
                    let _ = w.show();
                    if m.index == active { focus_window(&w); }
                }
            }
            Err(e)
        }
    }
}

/// 覆盖层把最终合成好的 PNG 字节作为原始请求体发来，只写入剪贴板（是否收起由前端流程决定）。
#[tauri::command]
fn copy_image(state: State<'_, AppState>, request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let png = raw_body(&request)?;
    let settings = state.settings.lock().map_err(|_| "settings lock poisoned")?.clone();
    let out = imaging::png_for_composite(&png, &settings)?;
    copy_png_to_clipboard(&out)?;
    Ok(())
}

/// 结束一次正常完成的截图：收起覆盖层、释放冻结帧并恢复此前隐藏的贴图。
#[tauri::command]
fn complete_capture(app: AppHandle) {
    debug_log("capture: completed");
    finish_capture(&app);
}

/// 保存对话框暂时隐藏覆盖层后，恢复仍活动的截图会话（不重建会话）。
#[tauri::command]
fn restore_capture_overlay(app: AppHandle) {
    let state = app.state::<AppState>();
    if state.overlays_visible.load(Ordering::SeqCst) {
        let focus = state.active_monitor.load(Ordering::SeqCst);
        reshow_overlays(&app, &state, focus);
        debug_log("capture: overlay restored after save dialog");
    }
}

/// 历史图片重新标注时返回原图在当前舞台中的物理像素范围；普通截图返回 null（整帧）。
#[tauri::command]
fn get_capture_bounds(app: AppHandle) -> Option<EditBounds> {
    app.state::<AppState>()
        .edit_bounds
        .lock()
        .ok()
        .and_then(|g| g.clone())
}

async fn save_image_bytes(
    app: AppHandle,
    webview: WebviewWindow,
    png: Vec<u8>,
    finish_after: bool,
) -> Result<bool, String> {
    let state = app.state::<AppState>();
    let settings = state
        .settings
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let encoded = imaging::encode_for_save(&png, &settings)?;
    debug_log(format!("save: encoded {} {} bytes quality={} beauty={}", imaging::format_label(&settings.image_format), encoded.bytes.len(), settings.image_quality, settings.beauty_enabled));
    let out_bytes = encoded.bytes;
    let ext = encoded.extension;
    let default_name = format!("SnapCard_{}.{}", timestamp_for_filename(), ext);
    let save_dir = settings.save_dir.trim().trim_matches('"').to_string();
    // 新安装盘上的默认目录可能尚未创建；在打开工作台/原生另存/自动保存前准备，避免回退到系统 C 盘。
    ensure_save_directory(&save_dir);
    let format = settings.image_format.clone();
    if let Ok(mut g) = state.last_saved_bytes.lock() { *g = None; }
    // 保存后复制使用实际写盘的最终输出字节（可能是 JPEG / WebP、带美化或调整尺寸），
    // 而不是保存前的前端原始 PNG。仅在真正写盘成功后由复制命令取走。
    let saved_output = if finish_after { None } else { Some(out_bytes.clone()) };

    // 自动保存模式：不弹对话框、不暂时收起覆盖层，直接写入默认目录后结束会话。
    if settings.auto_save && !save_dir.is_empty() {
        let result = tauri::async_runtime::spawn_blocking(move || {
            auto_save_file(&out_bytes, &default_name, &save_dir)
        })
        .await
        .map_err(|e| format!("保存任务失败: {e}"))?;
        match &result {
            Ok(path) => {
                debug_log(format!("save: finished auto-save -> {}", path.display()));
                if finish_after {
                    finish_capture(&app);
                } else if let Ok(mut g) = state.last_saved_bytes.lock() {
                    *g = saved_output.clone();
                }
                Ok(true)
            }
            Err(e) => {
                debug_log(format!("save: auto-save failed: {e}"));
                Err(e.clone())
            }
        }
    } else {
        let start_dir = if save_dir.is_empty() {
            None
        } else {
            Some(save_dir)
        };
    let focus = overlay_index_from_label(webview.label())
        .unwrap_or_else(|| state.active_monitor.load(Ordering::SeqCst));
    hide_overlays(&app, &state);
    let result = tauri::async_runtime::spawn_blocking(move || {
        pick_path_and_write(&out_bytes, &default_name, start_dir.as_deref(), &format)
    })
    .await
    .map_err(|e| format!("保存任务失败: {e}"))?;
    match &result {
        Ok(true) => {
            if finish_after {
                finish_capture(&app);
            } else if let Ok(mut g) = state.last_saved_bytes.lock() {
                *g = saved_output.clone();
            }
        }
        Ok(false) => {
            debug_log("save: dialog cancelled, restoring overlay");
            reshow_overlays(&app, &state, focus);
        }
        Err(e) => {
            debug_log(format!("save: failed: {e}"));
            reshow_overlays(&app, &state, focus);
        }
    }
    result
    }
}

/// 另存为 PNG：先收起覆盖层再弹原生保存对话框；取消时恢复覆盖层与会话。成功后结束本次截图。
#[tauri::command]
async fn save_image(
    app: AppHandle,
    webview: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<bool, String> {
    let png = raw_body(&request)?;
    save_image_bytes(app, webview, png, true).await
}

/// 保存后复制的保存路径：成功后不自动结束会话，由调用方完成剪贴板写入、历史与收起。
#[tauri::command]
async fn save_image_keep(
    app: AppHandle,
    webview: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<bool, String> {
    let png = raw_body(&request)?;
    save_image_bytes(app, webview, png, false).await
}

// ───────────────────────────── 保存图像工作台（可选） ─────────────────────────────

fn pictures_dir() -> String {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let pictures = std::path::PathBuf::from(profile).join("Pictures");
        if pictures.is_dir() {
            return pictures.to_string_lossy().to_string();
        }
    }
    std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| "C:\\".into())
}

fn desktop_dir() -> String {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let desktop = std::path::PathBuf::from(profile).join("Desktop");
        if desktop.is_dir() {
            return desktop.to_string_lossy().to_string();
        }
    }
    pictures_dir()
}

fn workbench_format(format: &str) -> Result<(&'static str, &'static str), String> {
    match format {
        "png" => Ok(("png", "png")),
        "jpeg" | "jpg" => Ok(("jpeg", "jpg")),
        "webp" => Ok(("webp", "webp")),
        _ => Err("不支持的保存格式，仅支持 PNG / JPEG / WebP".into()),
    }
}

fn workbench_validate_stem(raw: &str) -> Result<String, String> {
    let stem = raw.trim().trim_end_matches(['.', ' ']).to_string();
    if stem.is_empty() {
        return Err("文件名不能为空".into());
    }
    if stem == "." || stem == ".." {
        return Err("文件名无效".into());
    }
    if stem.chars().count() > 120 {
        return Err("文件名过长（最多 120 个字符）".into());
    }
    if stem.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')) {
        return Err("文件名不能包含 \\ / : * ? \" < > | 等字符".into());
    }
    let reserved = stem.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    const NAMES: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
        "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if NAMES.contains(&reserved.as_str()) {
        return Err("该文件名是 Windows 保留名称，请换一个".into());
    }
    Ok(stem)
}

fn workbench_source(state: &AppState) -> Result<(Arc<Vec<u8>>, Option<WorkbenchResult>), String> {
    let g = state.save_session.lock().map_err(|_| "保存会话锁定失败".to_string())?;
    let s = g.as_ref().ok_or_else(|| "保存会话已结束，请重新按保存快捷键".to_string())?;
    Ok((s.source.clone(), s.result.clone()))
}

fn workbench_result(path: std::path::PathBuf, bytes: u64, width: u32, height: u32, format: &str) -> WorkbenchResult {
    let dir = path.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let file_name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    WorkbenchResult {
        path: path.to_string_lossy().to_string(),
        dir,
        file_name,
        bytes,
        width,
        height,
        format: format.to_string(),
    }
}

async fn record_workbench_history(app: &AppHandle, source: Arc<Vec<u8>>) {
    let Some(state) = app.try_state::<AppState>() else { return };
    let (enabled, limit, custom) = {
        let Ok(g) = state.settings.lock() else { return };
        (g.history_enabled, g.history_limit, g.history_dir.clone())
    };
    if !enabled {
        return;
    }
    let root = history::root_for(&custom);
    let root_log = root.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || history::record(&root, &source, limit as usize)).await;
    match joined {
        Ok(Ok(item)) => debug_log(format!(
            "history: recorded id={} {}x{} at {} (dir={}) [save-workbench]",
            item.id, item.width, item.height, item.created_at, root_log.display()
        )),
        Ok(Err(e)) => debug_log(format!("history: save-workbench record failed: {e}")),
        Err(e) => debug_log(format!("history: save-workbench task failed: {e}")),
    }
}

/// 保存后复制开启且保存使用工作台时：仅在文件真正写盘成功后，把最终输出解码为位图并写入剪贴板。
fn workbench_auto_copy_if_enabled(state: &AppState, encoded: &[u8]) -> (bool, Option<String>) {
    let wanted = state
        .save_session
        .lock()
        .ok()
        .map(|mut g| {
            if let Some(session) = g.as_mut() {
                let wanted = session.auto_copy;
                session.auto_copy = false;
                wanted
            } else {
                false
            }
        })
        .unwrap_or(false);
    if !wanted {
        return (false, None);
    }
    match clipboard::set_image_encoded(encoded) {
        Ok(()) => {
            debug_log("clipboard: save-workbench auto-copied final exported bitmap");
            (true, None)
        }
        Err(e) => {
            debug_log(format!("clipboard: save-workbench auto-copy failed: {e}"));
            (false, Some(e))
        }
    }
}

fn show_save_workbench_window(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("save-workbench") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        let _ = w.emit("save-workbench-reset", ());
        debug_log("save-workbench: window shown (existing)");
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, "save-workbench", WebviewUrl::App("save.html".into()))
        .title("保存图像 · SnapCard")
        .inner_size(1200.0, 800.0)
        .min_inner_size(980.0, 640.0)
        .resizable(true)
        .maximizable(true)
        .center()
        .always_on_top(true)
        .build()
        .map_err(|e| format!("创建保存图像窗口失败: {e}"))?;
    let app_evt = app.clone();
    win.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            let state = app_evt.state::<AppState>();
            let saved = state
                .save_session
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|s| s.result.is_some()))
                .unwrap_or(false);
            if let Ok(mut g) = state.save_session.lock() {
                *g = None;
            }
            if !saved && state.overlays_visible.load(Ordering::SeqCst) {
                let app_restore = app_evt.clone();
                let _ = std::thread::Builder::new().name("snapcard-save-restore".into()).spawn(move || {
                    std::thread::sleep(Duration::from_millis(35));
                    restore_capture_overlay(app_restore);
                });
            }
        }
    });
    let _ = win.set_focus();
    debug_log("save-workbench: window opened");
    Ok(())
}

#[tauri::command]
fn copy_saved_bitmap(app: AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let bytes = state
        .last_saved_bytes
        .lock()
        .map_err(|_| "保存输出缓存锁定失败".to_string())?
        .take()
        .ok_or_else(|| "本次保存没有可复制的最终输出".to_string())?;
    clipboard::set_image_encoded(&bytes)?;
    debug_log(format!("clipboard: copied final saved bitmap ({} encoded bytes)", bytes.len()));
    Ok(())
}

#[tauri::command]
fn prepare_save_workbench_copy(app: AppHandle, auto_copy: bool) {
    app.state::<AppState>()
        .workbench_auto_copy
        .store(auto_copy, Ordering::SeqCst);
}

#[tauri::command]
async fn open_save_workbench(app: AppHandle, request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let png = raw_body(&request)?;
    let (w, h) = png_dimensions(&png)?;
    if w == 0 || h == 0 {
        return Err("截图尺寸为空".into());
    }
    {
        let state = app.state::<AppState>();
        let auto_copy = state.workbench_auto_copy.swap(false, Ordering::SeqCst);
        let mut g = state.save_session.lock().map_err(|_| "保存会话锁定失败".to_string())?;
        *g = Some(SaveSession { source: Arc::new(png), result: None, auto_copy });
    }
    if let Err(e) = show_save_workbench_window(&app) {
        let state = app.state::<AppState>();
        state.workbench_auto_copy.store(false, Ordering::SeqCst);
        if let Ok(mut g) = state.save_session.lock() { *g = None; }
        return Err(e);
    }
    let state = app.state::<AppState>();
    hide_overlays(&app, &state);
    debug_log(format!("save-workbench: opened for {w}x{h} source"));
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkbenchState {
    original_width: u32,
    original_height: u32,
    base_width: u32,
    base_height: u32,
    default_dir: String,
    desktop_dir: String,
    default_name: String,
    format: String,
    quality: u8,
    beauty_enabled: bool,
    show_result: bool,
    result: Option<WorkbenchResult>,
}

#[tauri::command]
fn get_save_workbench_state(app: AppHandle) -> Result<WorkbenchState, String> {
    let state = app.state::<AppState>();
    let (source, result) = workbench_source(&state)?;
    let (ow, oh) = png_dimensions(&source)?;
    let settings = state.settings.lock().map_err(|_| "settings lock poisoned".to_string())?.clone();
    let extra = if settings.beauty_enabled { settings.beauty_padding as u32 * 2 } else { 0 };
    let dir = {
        let configured = settings.save_dir.trim().trim_matches('"');
        if !configured.is_empty() {
            configured.to_string()
        } else {
            pictures_dir()
        }
    };
    ensure_save_directory(&dir);
    let fmt = workbench_format(&settings.image_format)?.0.to_string();
    Ok(WorkbenchState {
        original_width: ow,
        original_height: oh,
        base_width: ow.saturating_add(extra),
        base_height: oh.saturating_add(extra),
        default_dir: dir,
        desktop_dir: desktop_dir(),
        default_name: format!("SnapCard_{}", timestamp_for_filename()),
        format: fmt,
        quality: settings.image_quality,
        beauty_enabled: settings.beauty_enabled,
        show_result: settings.save_workbench_show_result,
        result,
    })
}

#[tauri::command]
async fn save_workbench_preview(app: AppHandle, effect: bool) -> Result<tauri::ipc::Response, String> {
    if !effect {
        let state = app.state::<AppState>();
        let (source, _) = workbench_source(&state)?;
        return Ok(tauri::ipc::Response::new(source.to_vec()));
    }
    let settings = app.state::<AppState>().settings.lock().map_err(|_| "settings lock poisoned".to_string())?.clone();
    let source = { let state = app.state::<AppState>(); workbench_source(&state)?.0 };
    let bytes = tauri::async_runtime::spawn_blocking(move || imaging::png_for_composite(&source, &settings))
        .await
        .map_err(|e| format!("预览任务异常: {e}"))??;
    Ok(tauri::ipc::Response::new(bytes))
}

fn workbench_settings_for(app: &AppHandle, format: &str, quality: u8) -> Result<(Settings, Arc<Vec<u8>>), String> {
    let state = app.state::<AppState>();
    let source = workbench_source(&state)?.0;
    let mut settings = state.settings.lock().map_err(|_| "settings lock poisoned".to_string())?.clone();
    settings.image_format = workbench_format(format)?.0.to_string();
    settings.image_quality = quality.clamp(20, 100);
    Ok((settings, source))
}

#[tauri::command]
async fn save_workbench_estimate(
    app: AppHandle,
    format: String,
    quality: u8,
    width: u32,
    height: u32,
) -> Result<u64, String> {
    let (settings, source) = workbench_settings_for(&app, &format, quality)?;
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        imaging::encode_for_save_sized(&source, &settings, width, height).map(|e| e.bytes.len() as u64)
    })
    .await
    .map_err(|e| format!("估算任务异常: {e}"))??;
    Ok(bytes)
}

#[tauri::command]
async fn save_workbench_save(
    app: AppHandle,
    dir: String,
    file_name: String,
    format: String,
    quality: u8,
    width: u32,
    height: u32,
    overwrite: bool,
) -> Result<SaveOutcome, String> {
    let (fmt, ext) = workbench_format(&format)?;
    let stem = workbench_validate_stem(&file_name)?;
    let dir_text = dir.trim().trim_matches('"').to_string();
    let dir_path = std::path::PathBuf::from(&dir_text);
    if dir_text.is_empty() || !dir_path.is_dir() {
        return Err("保存位置不存在或不是文件夹，请重新选择".into());
    }
    let target = dir_path.join(format!("{stem}.{ext}"));
    if target.to_string_lossy().chars().count() > 248 {
        return Err("完整保存路径过长，请缩短目录或文件名".into());
    }
    let (settings, source) = workbench_settings_for(&app, fmt, quality)?;
    let show_result = settings.save_workbench_show_result;
    if target.exists() && !overwrite {
        return Ok(SaveOutcome { status: "exists".into(), result: None, show_result, copied: false, copy_error: None });
    }
    let target_for_task = target.clone();
    let encoded = tauri::async_runtime::spawn_blocking(move || -> Result<(Vec<u8>, u32, u32), String> {
        let bytes = imaging::encode_for_save_sized(&source, &settings, width, height)?.bytes;
        let (w, h) = png_dimensions(&bytes)?;
        std::fs::write(&target_for_task, &bytes)
            .map_err(|e| format!("写入文件失败（{}）：{e}", target_for_task.display()))?;
        Ok((bytes, w, h))
    })
    .await
    .map_err(|e| format!("保存任务异常: {e}"))??;
    let (bytes, out_w, out_h) = encoded;
    let result = workbench_result(target, bytes.len() as u64, out_w, out_h, fmt);
    debug_log(format!("save-workbench: saved {} bytes {}x{} -> {}", result.bytes, out_w, out_h, result.path));
    let state = app.state::<AppState>();
    if let Ok(mut g) = state.save_session.lock() {
        if let Some(session) = g.as_mut() {
            session.result = Some(result.clone());
        }
    }
    let hist_source = state.save_session.lock().ok().and_then(|g| g.as_ref().map(|s| s.source.clone()));
    if let Some(src) = hist_source {
        record_workbench_history(&app, src).await;
    }
    let (copied, copy_error) = workbench_auto_copy_if_enabled(&state, &bytes);
    finish_capture(&app);
    Ok(SaveOutcome { status: "saved".into(), result: Some(result), show_result, copied, copy_error })
}

#[tauri::command]
async fn save_workbench_system_dialog(
    app: AppHandle,
    dir: String,
    file_name: String,
    format: String,
    quality: u8,
    width: u32,
    height: u32,
) -> Result<SaveOutcome, String> {
    let (fmt, ext) = workbench_format(&format)?;
    let stem = workbench_validate_stem(&file_name)?;
    let (settings, source) = workbench_settings_for(&app, fmt, quality)?;
    let show_result = settings.save_workbench_show_result;
    let data = tauri::async_runtime::spawn_blocking(move || imaging::encode_for_save_sized(&source, &settings, width, height))
        .await
        .map_err(|e| format!("编码任务异常: {e}"))??;
    let start_dir = {
        let d = dir.trim().trim_matches('"').to_string();
        if !d.is_empty() && std::path::Path::new(&d).is_dir() { Some(d) } else { None }
    };
    let default_name = format!("{stem}.{ext}");
    let encoded_len = data.bytes.len() as u64;
    let auto_copy_bytes = data.bytes.clone();
    if let Some(w) = app.get_webview_window("save-workbench") { let _ = w.hide(); }
    let selected = tauri::async_runtime::spawn_blocking(move || {
        pick_path_and_write_path(&data.bytes, &default_name, start_dir.as_deref(), fmt)
    })
    .await
    .map_err(|e| format!("系统保存对话框任务异常: {e}"))?;
    if let Some(w) = app.get_webview_window("save-workbench") {
        let _ = w.unminimize(); let _ = w.show(); let _ = w.set_focus();
    }
    let Some(path) = selected? else {
        return Ok(SaveOutcome { status: "cancelled".into(), result: None, show_result, copied: false, copy_error: None });
    };
    let result = workbench_result(path, encoded_len, width, height, fmt);
    let state = app.state::<AppState>();
    if let Ok(mut g) = state.save_session.lock() {
        if let Some(session) = g.as_mut() { session.result = Some(result.clone()); }
    }
    if let Some(src) = state.save_session.lock().ok().and_then(|g| g.as_ref().map(|s| s.source.clone())) {
        record_workbench_history(&app, src).await;
    }
    let (copied, copy_error) = workbench_auto_copy_if_enabled(&state, &auto_copy_bytes);
    finish_capture(&app);
    debug_log(format!("save-workbench: system dialog saved -> {}", result.path));
    Ok(SaveOutcome { status: "saved".into(), result: Some(result), show_result, copied, copy_error })
}

#[tauri::command]
fn save_workbench_open_folder(app: AppHandle) -> Result<(), String> {
    let (_, result) = workbench_source(&app.state::<AppState>())?;
    let result = result.ok_or_else(|| "尚未保存图像".to_string())?;
    std::process::Command::new("explorer.exe")
        .arg(format!("/select,\"{}\"", result.path))
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("打开文件夹失败: {e}"))
}

#[tauri::command]
fn save_workbench_copy_file(app: AppHandle) -> Result<(), String> {
    let (_, result) = workbench_source(&app.state::<AppState>())?;
    let result = result.ok_or_else(|| "尚未保存图像".to_string())?;
    let path = std::path::PathBuf::from(&result.path);
    if !path.is_file() {
        return Err("图像文件已不存在（可能已移动或删除）".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("读取已保存图像失败: {e}"))?;
    clipboard::set_files_and_image(&[path], &bytes)?;
    debug_log(format!("clipboard: image file + bitmap copied -> {}", result.path));
    Ok(())
}

#[tauri::command]
fn save_workbench_copy_path(app: AppHandle) -> Result<(), String> {
    let (_, result) = workbench_source(&app.state::<AppState>())?;
    let result = result.ok_or_else(|| "尚未保存图像".to_string())?;
    clipboard::set_text(&result.path)?;
    debug_log(format!("clipboard: saved path copied -> {}", result.path));
    Ok(())
}

#[tauri::command]
fn save_workbench_set_show_result(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let state = app.state::<AppState>();
    let clean = {
        let mut g = state.settings.lock().map_err(|_| "settings lock poisoned".to_string())?;
        g.save_workbench_show_result = enabled;
        g.clone()
    };
    clean.store()?;
    debug_log(format!("save-workbench: show result page={enabled}"));
    Ok(enabled)
}

#[tauri::command]
fn save_workbench_done(app: AppHandle) {
    if let Some(w) = app.get_webview_window("save-workbench") {
        let _ = w.close();
    }
}

/// 把合成好的 PNG 变成置顶贴图（放在鼠标附近）。
/// 必须是 async 命令：Windows 上在同步命令/事件处理器里创建 WebView2 窗口会死锁（Tauri 官方已知问题）。
#[tauri::command]
async fn create_pin(app: AppHandle, request: tauri::ipc::Request<'_>) -> Result<u32, String> {
    let raw = raw_body(&request)?;
    let settings = app.state::<AppState>().settings.lock().map_err(|_| "settings lock poisoned")?.clone();
    let png = imaging::png_for_composite(&raw, &settings)?;
    let (w, h) = png_dimensions(&png)?;
    if w == 0 || h == 0 {
        return Err("空图片无法贴图".into());
    }
    let state = app.state::<AppState>();
    let id = state.next_pin_id.fetch_add(1, Ordering::SeqCst);
    state
        .pins
        .lock()
        .map_err(|_| "pins lock poisoned".to_string())?
        .insert(id, png);
    // 先结束覆盖层会话（同时恢复之前被隐藏的旧贴图），再创建新贴图。
    finish_capture(&app);
    if let Err(e) = spawn_pin_window(&app, id, w, h) {
        if let Ok(mut g) = state.pins.lock() {
            g.remove(&id);
        }
        debug_log(format!("pin: spawn failed: {e}"));
        return Err(e);
    }
    Ok(id)
}

#[tauri::command]
fn get_pin(id: u32, state: State<'_, AppState>) -> Result<tauri::ipc::Response, String> {
    let pins = state
        .pins
        .lock()
        .map_err(|_| "pins lock poisoned".to_string())?;
    let bytes = pins.get(&id).ok_or_else(|| "贴图不存在".to_string())?;
    Ok(tauri::ipc::Response::new(bytes.clone()))
}

#[tauri::command]
fn copy_pin(id: u32, state: State<'_, AppState>) -> Result<(), String> {
    let png = {
        let pins = state
            .pins
            .lock()
            .map_err(|_| "pins lock poisoned".to_string())?;
        pins.get(&id)
            .cloned()
            .ok_or_else(|| "贴图不存在".to_string())?
    };
    copy_png_to_clipboard(&png)
}

#[tauri::command]
async fn save_pin(app: AppHandle, state: State<'_, AppState>, id: u32) -> Result<bool, String> {
    let png = {
        let pins = state
            .pins
            .lock()
            .map_err(|_| "pins lock poisoned".to_string())?;
        pins.get(&id)
            .cloned()
            .ok_or_else(|| "贴图不存在".to_string())?
    };
    // 置顶贴图会挡住原生保存框，先隐藏再弹框，结束后恢复。
    let pin_window = app.get_webview_window(&pin_label(id));
    if let Some(w) = &pin_window {
        let _ = w.hide();
    }
    let settings = state.settings.lock().map_err(|_| "settings lock poisoned")?.clone();
    let encoded = imaging::encode_raw_format(&png, &settings)?;
    let format = settings.image_format.clone();
    let default_name = format!("SnapCard_{}.{}", timestamp_for_filename(), encoded.extension);
    let data = encoded.bytes;
    let result = tauri::async_runtime::spawn_blocking(move || {
        pick_path_and_write(&data, &default_name, None, &format)
    })
    .await
    .map_err(|e| format!("保存任务失败: {e}"))?;
    if let Some(w) = &pin_window {
        let _ = w.show();
    }
    result
}

#[tauri::command]
fn close_pin(app: AppHandle, state: State<'_, AppState>, id: u32) -> Result<(), String> {
    if let Ok(mut pins) = state.pins.lock() {
        pins.remove(&id);
    }
    if let Some(w) = app.get_webview_window(&pin_label(id)) {
        let _ = w.close();
    }
    debug_log(format!("pin: closed id={id}"));
    Ok(())
}

/// 贴图滚轮缩放：前端传逻辑像素尺寸，由 Tauri 按当前显示器 DPI 换算成物理像素。
#[tauri::command]
fn pin_set_size(app: AppHandle, id: u32, logical_width: f64, logical_height: f64) -> Result<(), String> {
    let w = app
        .get_webview_window(&pin_label(id))
        .ok_or_else(|| "贴图窗口不存在".to_string())?;
    let lw = logical_width.clamp(24.0, 16000.0);
    let lh = logical_height.clamp(24.0, 16000.0);
    w.set_size(Size::Logical(LogicalSize::new(lw, lh)))
        .map_err(|e| format!("调整贴图尺寸失败: {e}"))
}

// ───────────────────────────── OCR 结果窗口与翻译 ─────────────────────────────

fn translate_target_from_settings(state: &AppState) -> String {
    state
        .settings
        .lock()
        .map(|g| g.translate_target.clone())
        .unwrap_or_else(|_| "zh-CN".to_string())
}

fn ocr_snapshot_from_app(app: &AppHandle) -> Result<OcrSnapshot, String> {
    let state = app.state::<AppState>();
    let target = translate_target_from_settings(&state);
    let guard = state.ocr.lock().map_err(|_| "OCR 状态锁失败".to_string())?;
    guard
        .as_ref()
        .map(|s| s.snapshot(&target))
        .ok_or_else(|| "还没有 OCR 识别结果".to_string())
}

/// 离线识别干净选区图并保存到 OCR 会话（不自动打开窗口）。
#[tauri::command]
async fn ocr_prepare(app: AppHandle, request: tauri::ipc::Request<'_>) -> Result<OcrSnapshot, String> {
    let png = raw_body(&request)?;
    let (width, height) = png_dimensions(&png)?;
    debug_log(format!("ocr: prepare start ({} PNG bytes, {width}x{height})", png.len()));
    let bytes = png.clone();
    let mode = app.state::<AppState>().settings.lock().map(|g| g.ocr_format.clone()).unwrap_or_else(|_| "text".into());
    debug_log(format!("ocr: mode={mode}"));
    let outcome = tauri::async_runtime::spawn_blocking(move || ocr::recognize_png_formatted(&bytes, &mode))
        .await
        .map_err(|e| format!("OCR 任务异常: {e}"))?;
    let target = translate_target_from_settings(&app.state());
    let session = match outcome {
        Ok(raw) => {
            let clean = raw.trim().to_string();
            debug_log(format!("ocr: done ({} chars)", clean.chars().count()));
            OcrSession {
                png,
                width,
                height,
                text: clean,
                error: String::new(),
                translated: String::new(),
                translation_error: String::new(),
                source_lang: String::new(),
                target_lang: target.clone(),
                translated_lang: String::new(),
                provider: translation::PROVIDER.to_string(),
            }
        }
        Err(e) => {
            debug_log(format!("ocr: recognition failed: {e}"));
            OcrSession {
                png,
                width,
                height,
                text: String::new(),
                error: e,
                translated: String::new(),
                translation_error: String::new(),
                source_lang: String::new(),
                target_lang: target.clone(),
                translated_lang: String::new(),
                provider: translation::PROVIDER.to_string(),
            }
        }
    };
    let snapshot = session.snapshot(&target);
    *app
        .state::<AppState>()
        .ocr
        .lock()
        .map_err(|_| "OCR 状态锁失败".to_string())? = Some(session);
    Ok(snapshot)
}

async fn show_ocr_window(app: &AppHandle) -> Result<(), String> {
    let active = app
        .state::<AppState>()
        .overlays_visible
        .load(Ordering::SeqCst);
    if let Some(w) = app.get_webview_window("ocr-result") {
        let _ = w.set_always_on_top(active);
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        let _ = w.emit("ocr-state-changed", ());
        debug_log("ocr: result window shown (existing)");
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, "ocr-result", WebviewUrl::App("ocr.html".into()))
        .title("SnapCard OCR 结果")
        .inner_size(900.0, 650.0)
        .min_inner_size(740.0, 520.0)
        .resizable(true)
        .maximizable(true)
        .center()
        .always_on_top(active)
        .build()
        .map_err(|e| format!("创建 OCR 结果窗口失败: {e}"))?;
    let _ = win.set_focus();
    debug_log("ocr: result window shown (new)");
    Ok(())
}

#[tauri::command]
async fn ocr_show(app: AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let target = translate_target_from_settings(&state);
    let snapshot = {
        let guard = state.ocr.lock().map_err(|_| "OCR 状态锁失败".to_string())?;
        guard
            .as_ref()
            .map(|s| s.snapshot(&target))
            .ok_or_else(|| "还没有 OCR 识别结果".to_string())?
    };
    show_ocr_window(&app).await?;
    let _ = app.emit("ocr-state-changed", snapshot);
    Ok(())
}

#[tauri::command]
fn get_ocr_state(app: AppHandle) -> Result<OcrSnapshot, String> {
    ocr_snapshot_from_app(&app)
}

#[tauri::command]
fn close_ocr_result(app: AppHandle) {
    if let Some(w) = app.get_webview_window("ocr-result") {
        let _ = w.hide();
        debug_log("ocr: result window hidden");
    }
}

/// OCR 结果窗口里的手动编辑：更新会话文本并清空旧译文（下次翻译使用编辑后的内容）。
#[tauri::command]
fn update_ocr_text(app: AppHandle, text: String) -> Result<OcrSnapshot, String> {
    let target = translate_target_from_settings(&app.state());
    let state = app.state::<AppState>();
    let mut guard = state.ocr.lock().map_err(|_| "OCR 状态锁失败".to_string())?;
    let session = guard.as_mut().ok_or_else(|| "还没有 OCR 识别结果".to_string())?;
    let next = text.replace("\r\n", "\n").replace('\r', "\n").trim().to_string();
    if next != session.text {
        session.text = next;
        session.translated.clear();
        session.translation_error.clear();
        session.source_lang.clear();
        session.translated_lang.clear();
    }
    if !session.text.is_empty() {
        session.error.clear();
    }
    session.target_lang = target.clone();
    debug_log(format!("ocr: text edited ({} chars)", session.text.chars().count()));
    Ok(session.snapshot(&target))
}

/// 结果窗口“重新识别”：对会话保存的原始选区图再次运行 PP-OCRv6，丢弃手动编辑与旧译文。
#[tauri::command]
async fn ocr_recognize_again(app: AppHandle) -> Result<OcrSnapshot, String> {
    let png = {
        let state = app.state::<AppState>();
        let guard = state.ocr.lock().map_err(|_| "OCR 状态锁失败".to_string())?;
        guard
            .as_ref()
            .map(|s| s.png.clone())
            .ok_or_else(|| "还没有 OCR 识别结果".to_string())?
    };
    debug_log(format!("ocr: re-recognize start ({} PNG bytes)", png.len()));
    let mode = app.state::<AppState>().settings.lock().map(|g| g.ocr_format.clone()).unwrap_or_else(|_| "text".into());
    let outcome = tauri::async_runtime::spawn_blocking(move || ocr::recognize_png_formatted(&png, &mode))
        .await
        .map_err(|e| format!("OCR 任务异常: {e}"))?;
    let target = translate_target_from_settings(&app.state());
    let state = app.state::<AppState>();
    let mut guard = state.ocr.lock().map_err(|_| "OCR 状态锁失败".to_string())?;
    let session = guard.as_mut().ok_or_else(|| "还没有 OCR 识别结果".to_string())?;
    session.translated.clear();
    session.translation_error.clear();
    session.source_lang.clear();
    session.translated_lang.clear();
    session.target_lang = target.clone();
    match outcome {
        Ok(raw) => {
            session.text = raw.trim().to_string();
            session.error.clear();
            debug_log(format!("ocr: re-recognize done ({} chars)", session.text.chars().count()));
        }
        Err(e) => {
            session.error = e.clone();
            debug_log(format!("ocr: re-recognize failed: {e}"));
        }
    }
    Ok(session.snapshot(&target))
}

/// 翻译 OCR 会话文本：text 可选（窗口当前编辑内容）；target 可选（窗口选择的目标语言）。
/// 网络请求不持锁；失败写入 translationError 并返回错误字符串供窗口/日志显示。
#[tauri::command]
async fn translate_ocr(
    app: AppHandle,
    text: Option<String>,
    target: Option<String>,
) -> Result<OcrSnapshot, String> {
    let default_target = translate_target_from_settings(&app.state());
    let requested_target = translation::normalize_target(target.as_deref().unwrap_or(&default_target));
    let (source_text, effective_target) = {
        let state = app.state::<AppState>();
        let mut guard = state.ocr.lock().map_err(|_| "OCR 状态锁失败".to_string())?;
        let session = guard.as_mut().ok_or_else(|| "还没有 OCR 识别结果".to_string())?;
        if let Some(t) = text {
            let next = t.replace("\r\n", "\n").replace('\r', "\n").trim().to_string();
            if next != session.text {
                session.text = next;
                session.translated.clear();
                session.source_lang.clear();
                session.translated_lang.clear();
            }
        }
        session.target_lang = requested_target.clone();
        session.translation_error.clear();
        session.provider = translation::PROVIDER.to_string();
        (session.text.trim().to_string(), requested_target.clone())
    };
    if source_text.is_empty() {
        let msg = "OCR 文本为空：请先在原文框输入或重新识别，再翻译".to_string();
        if let Ok(mut guard) = app.state::<AppState>().ocr.lock() {
            if let Some(session) = guard.as_mut() {
                session.translated.clear();
                session.translation_error = msg.clone();
            }
        }
        return Err(msg);
    }
    debug_log(format!(
        "translate: start target={effective_target} chars={}",
        source_text.chars().count()
    ));
    match translation::translate_text(&source_text, &effective_target).await {
        Ok(res) => {
            let state = app.state::<AppState>();
            let mut guard = state.ocr.lock().map_err(|_| "OCR 状态锁失败".to_string())?;
            let session = guard.as_mut().ok_or_else(|| "还没有 OCR 识别结果".to_string())?;
            session.translated = res.text.clone();
            session.source_lang = res.source_lang.clone();
            session.target_lang = requested_target.clone();
            session.translated_lang = res.target_lang.clone();
            session.provider = res.provider.clone();
            session.translation_error.clear();
            debug_log(format!(
                "translate: done {}->{} chars={}",
                res.source_lang,
                res.target_lang,
                res.text.chars().count()
            ));
            Ok(session.snapshot(&default_target))
        }
        Err(e) => {
            if let Ok(mut guard) = app.state::<AppState>().ocr.lock() {
                if let Some(session) = guard.as_mut() {
                    session.translated.clear();
                    session.translated_lang.clear();
                    session.translation_error = e.clone();
                    session.source_lang = translation::detect_language(&source_text).to_string();
                }
            }
            debug_log(format!("translate: failed: {e}"));
            Err(format!("翻译失败：{e}"))
        }
    }
}

// ───────────────────────────── 截图历史窗口 ─────────────────────────────

fn show_history_window(app: &AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("history") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        let _ = w.emit("history-refresh", ());
        return Ok(());
    }
    let win = WebviewWindowBuilder::new(app, "history", WebviewUrl::App("history.html".into()))
        .title("SnapCard 历史记录")
        .inner_size(1060.0, 690.0)
        .min_inner_size(880.0, 560.0)
        .resizable(true)
        .maximizable(true)
        .center()
        .build()
        .map_err(|e| format!("创建历史记录窗口失败: {e}"))?;
    let _ = win.set_focus();
    debug_log("history: window opened");
    Ok(())
}

#[tauri::command]
async fn open_history_window(app: AppHandle) -> Result<(), String> {
    show_history_window(&app)
}

#[tauri::command]
fn close_history_window(app: AppHandle) {
    if let Some(w) = app.get_webview_window("history") {
        let _ = w.close();
    }
}

fn history_root_from_app(app: &AppHandle) -> std::path::PathBuf {
    let state = app.state::<AppState>();
    let custom = state
        .settings
        .lock()
        .map(|g| g.history_dir.clone())
        .unwrap_or_default();
    history::root_for(&custom)
}

#[tauri::command]
fn list_history(app: AppHandle) -> Vec<history::HistoryItem> {
    history::list(&history_root_from_app(&app))
}

/// 保存一张生成的截图到历史（PNG 原始请求体）；历史关闭时返回 null，不使截图操作失败。
#[tauri::command]
async fn record_history(
    app: AppHandle,
    request: tauri::ipc::Request<'_>,
) -> Result<Option<history::HistoryItem>, String> {
    let png = raw_body(&request)?;
    let (enabled, limit, custom) = {
        let state = app.state::<AppState>();
        let g = state.settings.lock().map_err(|_| "settings lock poisoned".to_string())?;
        (g.history_enabled, g.history_limit, g.history_dir.clone())
    };
    if !enabled {
        return Ok(None);
    }
    let root = history::root_for(&custom);
    let root_for_log = root.clone();
    let item = tauri::async_runtime::spawn_blocking(move || history::record(&root, &png, limit as usize))
        .await
        .map_err(|e| format!("历史保存任务异常: {e}"))??;
    debug_log(format!(
        "history: recorded id={} {}x{} at {} (dir={})",
        item.id,
        item.width,
        item.height,
        item.created_at,
        root_for_log.display()
    ));
    Ok(Some(item))
}

#[tauri::command]
fn get_history_image(app: AppHandle, id: String, thumb: bool) -> Result<tauri::ipc::Response, String> {
    let bytes = history::read_image(&history_root_from_app(&app), &id, thumb)?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
fn delete_history_item(app: AppHandle, id: String) -> Result<(), String> {
    history::delete(&history_root_from_app(&app), &id)?;
    debug_log(format!("history: deleted id={id}"));
    Ok(())
}

#[tauri::command]
fn clear_history(app: AppHandle) -> Result<usize, String> {
    let n = history::clear(&history_root_from_app(&app))?;
    debug_log(format!("history: cleared {n} items"));
    Ok(n)
}

#[tauri::command]
fn open_history_dir(app: AppHandle) -> Result<(), String> {
    let root = history_root_from_app(&app);
    std::fs::create_dir_all(&root).map_err(|e| format!("创建历史目录失败: {e}"))?;
    std::process::Command::new("explorer.exe")
        .arg(&root)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("打开历史目录失败: {e}"))
}

#[tauri::command]
fn copy_history_item(app: AppHandle, id: String) -> Result<(), String> {
    let png = history::read_image(&history_root_from_app(&app), &id, false)?;
    copy_png_to_clipboard(&png)?;
    debug_log(format!("history: copied id={id}"));
    Ok(())
}

#[tauri::command]
async fn save_history_item(app: AppHandle, id: String) -> Result<bool, String> {
    let png = history::read_image(&history_root_from_app(&app), &id, false)?;
    let settings = app.state::<AppState>().settings.lock().map_err(|_| "settings lock poisoned")?.clone();
    let save_dir = settings.save_dir.clone();
    ensure_save_directory(&save_dir);
    let encoded = imaging::encode_for_save(&png, &settings)?;
    let default_name = format!("SnapCard_{}.{}", timestamp_for_filename(), encoded.extension);
    let data = encoded.bytes;
    let format = settings.image_format.clone();
    let start_dir = if save_dir.trim().is_empty() { None } else { Some(save_dir) };
    let result = tauri::async_runtime::spawn_blocking(move || {
        pick_path_and_write(&data, &default_name, start_dir.as_deref(), &format)
    })
    .await
    .map_err(|e| format!("保存任务失败: {e}"))??;
    debug_log(format!("history: save dialog finished id={id} saved={result}"));
    Ok(result)
}

#[tauri::command]
async fn pin_history_item(app: AppHandle, id: String) -> Result<u32, String> {
    let png = history::read_image(&history_root_from_app(&app), &id, false)?;
    let (w, h) = png_dimensions(&png)?;
    if w == 0 || h == 0 {
        return Err("空图片无法贴图".into());
    }
    let state = app.state::<AppState>();
    let pin_id = state.next_pin_id.fetch_add(1, Ordering::SeqCst);
    state
        .pins
        .lock()
        .map_err(|_| "pins lock poisoned".to_string())?
        .insert(pin_id, png);
    if let Err(e) = spawn_pin_window(&app, pin_id, w, h) {
        if let Ok(mut g) = state.pins.lock() {
            g.remove(&pin_id);
        }
        return Err(e);
    }
    debug_log(format!("history: pinned id={id} as pin={pin_id}"));
    Ok(pin_id)
}

/// 从历史图片重新进入标注覆盖层：把历史 PNG 解码为当前冻结帧，完整沿用标注/导出/快捷键。
#[tauri::command]
fn reannotate_history(app: AppHandle, id: String) -> Result<(), String> {
    let png = history::read_image(&history_root_from_app(&app), &id, false)?;
    let decoded = image::load_from_memory(&png).map_err(|e| format!("历史图片解码失败: {e}"))?;
    let rgba_img = decoded.to_rgba8();
    let (w, h) = (rgba_img.width(), rgba_img.height());
    if w == 0 || h == 0 {
        return Err("历史图片尺寸为 0".into());
    }
    let state = app.state::<AppState>();
    if state
        .overlays_visible
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("当前正在截图，请先完成或取消当前截图".into());
    }
    let result = (|| -> Result<(), String> {
        const MIN_STAGE_W: u32 = 1200;
        const MIN_STAGE_H: u32 = 720;
        let src = rgba_img.into_raw();
        // 历史图可能只是很小的截图：放在带留白的工作台上，避免覆盖层快捷键面板挤在很小的窗口里。
        let stage_w = w.max(MIN_STAGE_W);
        let stage_h = h.max(MIN_STAGE_H);
        let off_x = if stage_w > w { (stage_w - w) / 2 } else { 0 };
        let off_y = if stage_h > h {
            ((stage_h - h) / 2).min(64)
        } else {
            0
        };
        let mut rgba = vec![0u8; (stage_w as usize) * (stage_h as usize) * 4];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[22, 31, 44, 255]);
        }
        let src_stride = (w as usize) * 4;
        for row in 0..h as usize {
            let dst_start = (((off_y as usize) + row) * (stage_w as usize) + off_x as usize) * 4;
            let src_start = row * src_stride;
            rgba[dst_start..dst_start + src_stride]
                .copy_from_slice(&src[src_start..src_start + src_stride]);
        }
        *state.capture.lock().map_err(|_| "capture lock poisoned".to_string())? = Some(capture::Capture {
            virtual_x: 0,
            virtual_y: 0,
            width: stage_w,
            height: stage_h,
            rgba,
        });
        let ui_scale = query_monitors(&app)
            .ok()
            .and_then(|v| v.first().map(|m| m.scale))
            .filter(|s| *s > 0.1)
            .unwrap_or(1.0);
        let monitors = vec![MonitorInfo {
            index: 0,
            x: 0,
            y: 0,
            width: stage_w,
            height: stage_h,
            scale: ui_scale,
        }];
        *state.monitors.lock().map_err(|_| "monitors lock poisoned".to_string())? = monitors.clone();
        *state.edit_bounds.lock().map_err(|_| "edit_bounds lock poisoned".to_string())? = Some(EditBounds {
            x: off_x as f64,
            y: off_y as f64,
            width: w as f64,
            height: h as f64,
        });
        // 与真实截图一致：暂时隐藏已有贴图，退出/完成时由 finish_capture 恢复。
        let mut hid_pins = false;
        if let Ok(pins) = state.pins.lock() {
            for pin in pins.keys() {
                if let Some(pw) = app.get_webview_window(&pin_label(*pin)) {
                    let _ = pw.hide();
                    hid_pins = true;
                }
            }
        }
        if hid_pins {
            state.pins_hidden.store(true, Ordering::SeqCst);
        }
        let _ = hide_aux_windows(&app, &state);
        if let Some(hw) = app.get_webview_window("history") {
            let _ = hw.close();
        }
        ensure_overlays(&app, &monitors)?;
        stage_overlays_for_paint(&app, &monitors);
        state.active_monitor.store(0, Ordering::SeqCst);
        let _ = app.emit("capture-ready", ());
        debug_log(format!(
            "history: reannotate id={id} image={w}x{h} at ({off_x},{off_y}) on stage {stage_w}x{stage_h} -> overlay-0"
        ));
        Ok(())
    })();
    if let Err(e) = &result {
        state.overlays_visible.store(false, Ordering::SeqCst);
        if let Ok(mut g) = state.edit_bounds.lock() {
            *g = None;
        }
        hide_overlays(&app, &state);
        if state.pins_hidden.swap(false, Ordering::SeqCst) {
            restore_pins(&app, &state);
        }
        restore_aux_windows(&app, &state);
        debug_log(format!("history: reannotate failed: {e}"));
    }
    result
}

// ───────────────────────────── 入口 ─────────────────────────────

pub fn run() {
    #[cfg(target_os = "windows")]
    unsafe {
        // 必须在任何窗口创建前声明 Per-Monitor V2 DPI 感知，保证 GDI 抓屏/窗口坐标都用物理像素。
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        if let Err(e) =
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        {
            debug_log(format!("dpi: SetProcessDpiAwarenessContext failed: {e}"));
        }
    }

    let launch_args: Vec<String> = std::env::args().skip(1).collect();
    let arg_capture = launch_args.iter().any(|a| a == "--capture");
    let arg_settings = launch_args.iter().any(|a| a == "--settings");
    let arg_autostart = launch_args.iter().any(|a| a == "--autostart");
    // 无参数 = 用户手动启动（桌面/开始菜单快捷方式或直接双击 exe）→ 打开设置页。
    let arg_normal_launch = !arg_capture && !arg_settings && !arg_autostart;

    #[cfg(target_os = "windows")]
    let activation_events: (Option<isize>, Option<isize>) = {
        if !acquire_single_instance() {
            if arg_capture {
                signal_existing_instance(ActivateKind::Capture);
            } else if arg_settings || arg_normal_launch {
                // 再次双击快捷方式/运行 exe：直接唤起已有实例的设置页，不再触发截图。
                signal_existing_instance(ActivateKind::OpenSettings);
            }
            // 已是开机自启实例时重复收到 --autostart：静默退出，不打扰用户。
            return;
        }
        create_activation_events()
    };

    tauri::Builder::default()
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            get_frame,
            overlay_boot,
            overlay_present,
            get_pending_region,
            remember_region,
            repeat_last_region,
            window_at,
            cancel_capture,
            frontend_log,
            copy_text,
            ocr_image,
            scan_codes,
            long_capture,
            ocr_prepare,
            ocr_show,
            get_ocr_state,
            close_ocr_result,
            update_ocr_text,
            ocr_recognize_again,
            translate_ocr,
            copy_image,
            complete_capture,
            restore_capture_overlay,
            get_capture_bounds,
            save_image,
            save_image_keep,
            prepare_save_workbench_copy,
            copy_saved_bitmap,
            open_save_workbench,
            get_save_workbench_state,
            save_workbench_preview,
            save_workbench_estimate,
            save_workbench_save,
            save_workbench_system_dialog,
            save_workbench_open_folder,
            save_workbench_copy_file,
            save_workbench_copy_path,
            save_workbench_set_show_result,
            save_workbench_done,
            create_pin,
            get_pin,
            copy_pin,
            save_pin,
            close_pin,
            pin_set_size,
            get_settings,
            update_settings,
            reset_settings,
            pick_folder,
            pick_history_folder,
            open_data_dir,
            close_settings,
            open_history_window,
            close_history_window,
            list_history,
            record_history,
            get_history_image,
            delete_history_item,
            clear_history,
            open_history_dir,
            copy_history_item,
            save_history_item,
            pin_history_item,
            reannotate_history,
            check_for_update,
            get_update_status,
            download_update,
            install_downloaded_update
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let startup_settings = app
                .state::<AppState>()
                .settings
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
    if let Some((mods, vk)) = settings::parse_hotkey(&startup_settings.hotkey) {
        HOTKEY_MODS.store(mods, Ordering::SeqCst);
        HOTKEY_VK.store(vk, Ordering::SeqCst);
    }
    match settings::parse_hotkey(&startup_settings.repeat_hotkey) {
        Some((mods, vk)) => { REPEAT_HOTKEY_MODS.store(mods, Ordering::SeqCst); REPEAT_HOTKEY_VK.store(vk, Ordering::SeqCst); }
        None => { REPEAT_HOTKEY_MODS.store(0, Ordering::SeqCst); REPEAT_HOTKEY_VK.store(0, Ordering::SeqCst); }
    }
            if let Err(e) = set_auto_start(startup_settings.auto_start) {
                debug_log(format!("settings: sync auto-start failed: {e}"));
            }
            debug_log(format!(
                "settings: loaded hotkey={} auto_start={} tray_pinned={} default_color={} width={} text={} magnifier={} hints={} auto_save={}",
                startup_settings.hotkey,
                startup_settings.auto_start,
                startup_settings.tray_pinned,
                startup_settings.default_color,
                startup_settings.default_width,
                startup_settings.text_size,
                startup_settings.show_magnifier,
                startup_settings.show_hints,
                startup_settings.auto_save
            ));

            // 1. 预热每块屏幕的覆盖层窗口（隐藏、置顶、无边框），首次热键即可秒出。
            let monitors = query_monitors(&handle).unwrap_or_default();
            debug_log(format!("setup: monitors={monitors:?}"));
            {
                let state = app.state::<AppState>();
                let mut g = state.monitors.lock().unwrap_or_else(|e| e.into_inner());
                    *g = monitors.clone();
                drop(g);
            }
            ensure_overlays(&handle, &monitors)
                .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;

            // 2. 托盘。
            setup_tray(app)?;

            // 2.5 启动后自动查一次版本；失败/断网只记日志，不打扰截图。接口和验签公钥固定内置。
            let update_handle = handle.clone();
            let _ = std::thread::Builder::new()
                .name("auto-update-check".into())
                .spawn(move || {
                    std::thread::sleep(Duration::from_secs(6));
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = updater::check_update(Some(update_handle), false).await {
                            debug_log(format!("update: startup check skipped: {e}"));
                        }
                    });
                });

            // 3. 全局热键 F1。
            #[cfg(target_os = "windows")]
            spawn_hotkey_thread(handle.clone());

            // 4. 二次启动唤醒：普通启动/双击快捷方式打开设置页；`--capture` 才触发截图。
            #[cfg(target_os = "windows")]
            if let Some(raw_handle) = activation_events.0 {
                let app_for_activate = handle.clone();
                let _ = std::thread::Builder::new()
                    .name("snapcard-activate-settings".into())
                    .spawn(move || {
                        use windows::Win32::Foundation::HANDLE;
                        use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
                        let handle = HANDLE(raw_handle as *mut std::ffi::c_void);
                        loop {
                            let wait = unsafe { WaitForSingleObject(handle, INFINITE) };
                            if wait.0 != 0 {
                                break;
                            }
                            debug_log("activate: open-settings requested");
                            if let Err(e) = show_settings_window(&app_for_activate) {
                                debug_log(format!("activate: open settings failed: {e}"));
                            }
                        }
                    });
            }
            #[cfg(target_os = "windows")]
            if let Some(raw_handle) = activation_events.1 {
                let app_for_activate = handle.clone();
                let _ = std::thread::Builder::new()
                    .name("snapcard-activate-capture".into())
                    .spawn(move || {
                        use windows::Win32::Foundation::HANDLE;
                        use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
                        let handle = HANDLE(raw_handle as *mut std::ffi::c_void);
                        loop {
                            let wait = unsafe { WaitForSingleObject(handle, INFINITE) };
                            if wait.0 != 0 {
                                break;
                            }
                            if let Err(e) = start_capture(&app_for_activate) {
                                debug_log(format!("activate: capture failed: {e}"));
                            }
                        }
                    });
            }

            // 5. 开发/冒烟测试：`SnapCard.exe --capture` 启动约 1.5 秒后自动进入一次截图。
            if arg_capture {
                let handle_for_capture = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(1500));
                    if let Err(e) = start_capture(&handle_for_capture) {
                        debug_log(format!("--capture: start_capture failed: {e}"));
                    }
                });
            }
            // 手动启动（无参数，等价于双击快捷方式）或显式 `--settings` 都直接打开设置页。
            // 开机自启带 `--autostart`，静默驻留托盘，不弹设置窗口。
            if arg_settings || arg_normal_launch {
                debug_log(if arg_settings {
                    "launch: --settings -> open settings"
                } else {
                    "launch: manual/shortcut -> open settings"
                });
                let handle_for_settings = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(450));
                    if let Err(e) = show_settings_window(&handle_for_settings) {
                        debug_log(format!("launch: open settings failed: {e}"));
                    }
                });
            } else if arg_autostart {
                debug_log("launch: --autostart -> tray only (no settings window)");
            }
            debug_log("setup: ready");
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running SnapCard");
}

#[tauri::command]
async fn check_for_update(app: AppHandle) -> Result<updater::UpdateStatus, String> {
    updater::check_update(Some(app), true).await
}

#[tauri::command]
fn get_update_status() -> Option<updater::UpdateStatus> {
    updater::get_status()
}

#[tauri::command]
async fn download_update(app: AppHandle) -> Result<updater::UpdateStatus, String> {
    updater::download_update(app).await
}

#[tauri::command]
fn install_downloaded_update(app: AppHandle) -> Result<(), String> {
    updater::install_downloaded_update(&app)
}

#[cfg(test)]
mod tray_arbiter_tests {
    use super::*;

    fn reset_arbiter() {
        TRAY_CLICK_GEN.store(0, Ordering::SeqCst);
        TRAY_IGNORE_UP.store(false, Ordering::SeqCst);
        *TRAY_LAST_UP.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Windows tray-icon 的窗口没有 CS_DBLCLKS：真实双击只产生两次 Click(Up)。
    /// 1) 两次抬起在双击窗口内 → 双击打开设置，取消第一次的待执行截图；
    /// 2) 单独的单击 → Pending，定时器到点后才截图；
    /// 3) 超过双击窗口的第二次单击 → 前一代作废、新一代 Pending。
    #[test]
    fn two_click_ups_within_window_are_double_click_and_single_is_delayed() {
        let window = Duration::from_millis(560);
        let base = Instant::now();
        reset_arbiter();

        // 1) 普通单击：挂起；之后没有第二次点击时，代数不变即为确认截图。
        let single = match tray_arbiter_click_up_at(base, window) {
            TrayClickAction::Pending(g) => g,
            other => panic!("single click should become pending, got {other:?}"),
        };
        assert!(tray_arbiter_still_pending(single));

        // 2) 超时后的下一次单击是全新点击：新一代挂起，旧一代定时器作废。
        let next = match tray_arbiter_click_up_at(base + Duration::from_millis(900), window) {
            TrayClickAction::Pending(g) => g,
            other => panic!("slow next click should be pending, got {other:?}"),
        };
        assert_ne!(single, next);
        assert!(!tray_arbiter_still_pending(single));
        assert!(tray_arbiter_still_pending(next));

        // 3) 真实双击（没有原生 DoubleClick 事件）：Up1 后 140ms 再来 Up2。
        reset_arbiter();
        let up1 = match tray_arbiter_click_up_at(base, window) {
            TrayClickAction::Pending(g) => g,
            other => panic!("first up should be pending, got {other:?}"),
        };
        assert_eq!(
            tray_arbiter_click_up_at(base + Duration::from_millis(140), window),
            TrayClickAction::OpenSettings
        );
        assert!(!tray_arbiter_still_pending(up1), "double-click must cancel pending capture");
        // 双击记录已清空：稍后的下一次单击仍可正常挂起。
        assert!(matches!(
            tray_arbiter_click_up_at(base + Duration::from_millis(800), window),
            TrayClickAction::Pending(_)
        ));

        // 4) 兼容原生 DoubleClick 的序列：Up1 → DoubleClick → Up2（尾随抬起被吞掉）。
        reset_arbiter();
        let up1 = match tray_arbiter_click_up_at(base, window) {
            TrayClickAction::Pending(g) => g,
            other => panic!("first up should be pending, got {other:?}"),
        };
        assert_eq!(tray_arbiter_double_click(), TrayClickAction::OpenSettings);
        assert!(!tray_arbiter_still_pending(up1));
        assert_eq!(
            tray_arbiter_click_up_at(base + Duration::from_millis(30), window),
            TrayClickAction::IgnoreTail
        );
        assert!(matches!(
            tray_arbiter_click_up_at(base + Duration::from_millis(1000), window),
            TrayClickAction::Pending(_)
        ));
        reset_arbiter();
    }
}
