//! 图片剪贴板写入（Windows）。
//!
//! 不依赖第三方剪贴板库：直接 `OpenClipboard` → `EmptyClipboard` → 同时写入
//! 注册格式 `PNG` 与 `CF_DIBV5`（24/32 位 BGRA、自底向上，Word/WordPad 兼容）→ `CloseClipboard`。
//! 同时提供两种格式，微信/QQ/飞书/Office/画图 等都能正常粘贴。

/// 把 PNG 字节写入系统剪贴板（图片）。
#[cfg(target_os = "windows")]
pub fn set_image_png(png: &[u8]) -> Result<(), String> {
    use std::mem::size_of;
    use std::ptr::copy_nonoverlapping;
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::Graphics::Gdi::{BITMAPV5HEADER, BI_BITFIELDS};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    let img = image::load_from_memory(png).map_err(|e| format!("PNG 解码失败: {e}"))?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    if w == 0 || h == 0 {
        return Err("空图片无法写入剪贴板".into());
    }
    let raw = rgba.into_raw();

    // ── 准备 CF_DIBV5 数据：BITMAPV5HEADER + 自底向上 BGRA 像素 ──
    let header_size = size_of::<BITMAPV5HEADER>();
    let pixel_bytes = raw.len();
    let mut payload = vec![0u8; header_size + pixel_bytes];
    unsafe {
        let header = BITMAPV5HEADER {
            bV5Size: header_size as u32,
            bV5Width: w as i32,
            bV5Height: h as i32, // 正高度 = 自底向上（Word/WordPad 不接受负高度）
            bV5Planes: 1,
            bV5BitCount: 32,
            bV5Compression: BI_BITFIELDS,
            bV5SizeImage: pixel_bytes as u32,
            bV5XPelsPerMeter: 0,
            bV5YPelsPerMeter: 0,
            bV5ClrUsed: 0,
            bV5ClrImportant: 0,
            bV5RedMask: 0x00ff_0000,
            bV5GreenMask: 0x0000_ff00,
            bV5BlueMask: 0x0000_00ff,
            bV5AlphaMask: 0xff00_0000,
            bV5CSType: 0x7352_4742, // LCS_sRGB
            bV5Endpoints: std::mem::zeroed(),
            bV5GammaRed: 0,
            bV5GammaGreen: 0,
            bV5GammaBlue: 0,
            bV5Intent: 4, // LCS_GM_IMAGES
            bV5ProfileData: 0,
            bV5ProfileSize: 0,
            bV5Reserved: 0,
        };
        copy_nonoverlapping(
            &header as *const BITMAPV5HEADER as *const u8,
            payload.as_mut_ptr(),
            header_size,
        );
        let dst_pixels = payload.as_mut_ptr().add(header_size);
        let w_usize = w as usize;
        let h_usize = h as usize;
        // 复制时翻转行序并 RGBA → BGRA
        for y in 0..h_usize {
            let src_row = (h_usize - 1 - y) * w_usize * 4;
            let dst_row = y * w_usize * 4;
            for x in 0..w_usize {
                let s = src_row + x * 4;
                let d = dst_pixels.add(dst_row + x * 4);
                *d = raw[s + 2];
                *d.add(1) = raw[s + 1];
                *d.add(2) = raw[s];
                *d.add(3) = 255;
            }
        }
    }
    drop(raw);

    unsafe fn alloc_and_copy(data: &[u8]) -> Result<HGLOBAL, String> {
        unsafe {
            let hg = GlobalAlloc(GMEM_MOVEABLE, data.len())
                .map_err(|e| format!("GlobalAlloc 失败: {e}"))?;
            let ptr = GlobalLock(hg);
            if ptr.is_null() {
                return Err("GlobalLock 失败".into());
            }
            copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
            let _ = GlobalUnlock(hg);
            Ok(hg)
        }
    }

    // ── 打开剪贴板（其它程序可能短暂占用，带退避重试） ──
    unsafe {
        let mut opened = false;
        for attempt in 0..12u32 {
            if windows::Win32::System::DataExchange::OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(12 + attempt as u64 * 5));
        }
        if !opened {
            return Err("打开剪贴板失败：可能被其它程序占用，请稍后重试".into());
        }
        struct CloseGuard;
        impl Drop for CloseGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = CloseClipboard();
                }
            }
        }
        let _guard = CloseGuard;
        EmptyClipboard().map_err(|e| format!("清空剪贴板失败: {e}"))?;

        // 1) 注册格式 "PNG"：优先保证浏览器/飞书/QQ/微信等现代应用。
        let fmt_name: Vec<u16> = "PNG".encode_utf16().chain(std::iter::once(0)).collect();
        let png_format = RegisterClipboardFormatW(PCWSTR(fmt_name.as_ptr()));
        if png_format != 0 {
            let hg = alloc_and_copy(png)?;
            if let Err(e) = SetClipboardData(png_format, HANDLE(hg.0)) {
                debug_png_failure(&e);
            }
        }

        // 2) CF_DIBV5 = 17：兼容 Word/WordPad/画图及旧式应用。
        let hg = alloc_and_copy(&payload)?;
        SetClipboardData(17u32, HANDLE(hg.0))
            .map_err(|e| format!("写入 CF_DIBV5 失败: {e}"))?;
    }
    Ok(())
}

/// 把任意已编码图片（PNG / JPEG / WebP）解码后作为独立位图写入剪贴板。
/// 不含 CF_HDROP：用于「保存成功后复制最终成图」，粘贴目标是图像而不是文件。
#[cfg(target_os = "windows")]
pub fn set_image_encoded(bytes: &[u8]) -> Result<(), String> {
    use std::io::Cursor;
    let decoded = image::load_from_memory(bytes)
        .map_err(|e| format!("解码已保存图像失败: {e}"))?
        .to_rgba8();
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(decoded)
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("准备 PNG 位图失败: {e}"))?;
    set_image_png(&png)
}

fn debug_png_failure(e: &windows::core::Error) {
    crate::debug_log(format!("clipboard: PNG format write failed (CF_DIBV5 still tried): {e}"));
}

/// 把一个或多个本地文件放入剪贴板（CF_HDROP），用于粘贴到资源管理器、聊天等。
#[cfg(target_os = "windows")]
#[allow(dead_code)]
pub fn set_files(paths: &[std::path::PathBuf]) -> Result<(), String> {
    use std::mem::size_of;
    use std::ptr::copy_nonoverlapping;
    use std::time::Duration;
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    if paths.is_empty() {
        return Err("没有可复制的文件".into());
    }
    let mut wide: Vec<u16> = Vec::new();
    for path in paths {
        let text = path.to_string_lossy();
        if text.contains('\0') {
            return Err("文件路径包含非法字符".into());
        }
        wide.extend(text.encode_utf16());
        wide.push(0);
    }
    wide.push(0);
    let header_size = 20usize; // DROPFILES: DWORD pFiles + POINTL + BOOL fNC + BOOL fWide
    let bytes_len = header_size + wide.len() * size_of::<u16>();
    let mut payload = vec![0u8; bytes_len];
    payload[0..4].copy_from_slice(&(header_size as u32).to_le_bytes());
    // pt.x / pt.y / fNC = 0；fWide 位于偏移 16。
    payload[16..20].copy_from_slice(&1u32.to_le_bytes());
    for (i, unit) in wide.iter().enumerate() {
        let off = header_size + i * 2;
        payload[off..off + 2].copy_from_slice(&unit.to_le_bytes());
    }
    unsafe {
        let mut opened = false;
        for attempt in 0..12u32 {
            if windows::Win32::System::DataExchange::OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(12 + attempt as u64 * 5));
        }
        if !opened {
            return Err("打开剪贴板失败：可能被其它程序占用，请稍后重试".into());
        }
        struct CloseGuard;
        impl Drop for CloseGuard {
            fn drop(&mut self) {
                unsafe { let _ = CloseClipboard(); }
            }
        }
        let _guard = CloseGuard;
        EmptyClipboard().map_err(|e| format!("清空剪贴板失败: {e}"))?;
        let hg: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, payload.len())
            .map_err(|e| format!("GlobalAlloc 失败: {e}"))?;
        let ptr = GlobalLock(hg);
        if ptr.is_null() {
            return Err("GlobalLock 失败".into());
        }
        copy_nonoverlapping(payload.as_ptr(), ptr as *mut u8, payload.len());
        let _ = GlobalUnlock(hg);
        // CF_HDROP = 15
        SetClipboardData(15u32, HANDLE(hg.0))
            .map_err(|e| format!("写入文件剪贴板失败: {e}"))?;
    }
    Ok(())
}

/// 保存完成页「复制图像文件」：同一次剪贴板事务同时写入 CF_HDROP、PNG 与 CF_DIBV5。
/// 资源管理器/聊天接收文件时使用 CF_HDROP；只接受位图的画图、聊天输入框等仍可直接粘贴图像。
#[cfg(target_os = "windows")]
pub fn set_files_and_image(paths: &[std::path::PathBuf], image_bytes: &[u8]) -> Result<(), String> {
    use std::io::Cursor;
    use std::mem::size_of;
    use std::ptr::copy_nonoverlapping;
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::Graphics::Gdi::{BITMAPV5HEADER, BI_BITFIELDS};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    if paths.is_empty() {
        return Err("没有可复制的文件".into());
    }
    let decoded = image::load_from_memory(image_bytes)
        .map_err(|e| format!("读取已保存图像失败: {e}"))?
        .to_rgba8();
    let (w, h) = decoded.dimensions();
    if w == 0 || h == 0 {
        return Err("已保存图像为空".into());
    }
    if w as u64 * h as u64 > 64_000_000 {
        return Err("图像过大，无法同时写入位图剪贴板".into());
    }
    // "PNG" 注册格式必须是真正的 PNG：JPEG / WebP 结果先解码再无损编码为 PNG。
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(decoded.clone())
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("准备 PNG 剪贴板数据失败: {e}"))?;
    let raw = decoded.into_raw();

    // CF_DIBV5：BITMAPV5HEADER + 自底向上 BGRA。
    let header_size = size_of::<BITMAPV5HEADER>();
    let mut dib = vec![0u8; header_size + raw.len()];
    unsafe {
        let header = BITMAPV5HEADER {
            bV5Size: header_size as u32,
            bV5Width: w as i32,
            bV5Height: h as i32,
            bV5Planes: 1,
            bV5BitCount: 32,
            bV5Compression: BI_BITFIELDS,
            bV5SizeImage: raw.len() as u32,
            bV5RedMask: 0x00ff_0000,
            bV5GreenMask: 0x0000_ff00,
            bV5BlueMask: 0x0000_00ff,
            bV5AlphaMask: 0xff00_0000,
            bV5CSType: 0x7352_4742,
            bV5Intent: 4,
            ..std::mem::zeroed()
        };
        copy_nonoverlapping(&header as *const _ as *const u8, dib.as_mut_ptr(), header_size);
        let dst_pixels = dib.as_mut_ptr().add(header_size);
        let wu = w as usize;
        let hu = h as usize;
        for y in 0..hu {
            let src_row = (hu - 1 - y) * wu * 4;
            let dst_row = y * wu * 4;
            for x in 0..wu {
                let s = src_row + x * 4;
                let d = dst_pixels.add(dst_row + x * 4);
                *d = raw[s + 2];
                *d.add(1) = raw[s + 1];
                *d.add(2) = raw[s];
                *d.add(3) = 255;
            }
        }
    }

    // CF_HDROP：DROPFILES + UTF-16 路径列表。
    let mut wide: Vec<u16> = Vec::new();
    for path in paths {
        let text = path.to_string_lossy();
        if text.contains('\0') {
            return Err("文件路径包含非法字符".into());
        }
        wide.extend(text.encode_utf16());
        wide.push(0);
    }
    wide.push(0);
    let mut drop = vec![0u8; 20 + wide.len() * 2];
    drop[0..4].copy_from_slice(&20u32.to_le_bytes());
    drop[16..20].copy_from_slice(&1u32.to_le_bytes());
    for (i, unit) in wide.iter().enumerate() {
        drop[20 + i * 2..22 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }

    unsafe {
        let mut opened = false;
        for attempt in 0..12u32 {
            if windows::Win32::System::DataExchange::OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(12 + attempt as u64 * 5));
        }
        if !opened {
            return Err("打开剪贴板失败：可能被其它程序占用，请稍后重试".into());
        }
        struct CloseGuard;
        impl Drop for CloseGuard {
            fn drop(&mut self) { unsafe { let _ = CloseClipboard(); } }
        }
        let _guard = CloseGuard;
        EmptyClipboard().map_err(|e| format!("清空剪贴板失败: {e}"))?;
        unsafe fn alloc_copy(data: &[u8]) -> Result<HGLOBAL, String> {
            unsafe {
                let hg = GlobalAlloc(GMEM_MOVEABLE, data.len())
                    .map_err(|e| format!("GlobalAlloc 失败: {e}"))?;
                let ptr = GlobalLock(hg);
                if ptr.is_null() { return Err("GlobalLock 失败".into()); }
                copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
                let _ = GlobalUnlock(hg);
                Ok(hg)
            }
        }
        let png_name: Vec<u16> = "PNG".encode_utf16().chain(std::iter::once(0)).collect();
        let png_fmt = RegisterClipboardFormatW(PCWSTR(png_name.as_ptr()));
        let hg_drop = alloc_copy(&drop)?;
        SetClipboardData(15u32, HANDLE(hg_drop.0))
            .map_err(|e| format!("写入文件剪贴板失败: {e}"))?;
        if png_fmt != 0 {
            let hg_png = alloc_copy(&png)?;
            if let Err(e) = SetClipboardData(png_fmt, HANDLE(hg_png.0)) {
                crate::debug_log(format!("clipboard: combined PNG format failed: {e}"));
            }
        }
        let hg_dib = alloc_copy(&dib)?;
        SetClipboardData(17u32, HANDLE(hg_dib.0))
            .map_err(|e| format!("写入 CF_DIBV5 失败: {e}"))?;
    }
    Ok(())
}

/// 把纯文本写入系统剪贴板（CF_UNICODETEXT，CRLF 行尾）。
/// 供覆盖层的 “C 复制颜色值 / OCR 复制文本” 等动作使用。
#[cfg(target_os = "windows")]
pub fn set_text(text: &str) -> Result<(), String> {
    use std::mem::size_of;
    use std::ptr::copy_nonoverlapping;
    use std::time::Duration;
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    // Windows 记事本等传统应用期望 CRLF；仅替换裸 LF。
    let normalized = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let wide: Vec<u16> = normalized.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * size_of::<u16>();

    unsafe {
        let mut opened = false;
        for attempt in 0..12u32 {
            if windows::Win32::System::DataExchange::OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(12 + attempt as u64 * 5));
        }
        if !opened {
            return Err("打开剪贴板失败：可能被其它程序占用，请稍后重试".into());
        }
        struct CloseGuard;
        impl Drop for CloseGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = CloseClipboard();
                }
            }
        }
        let _guard = CloseGuard;
        EmptyClipboard().map_err(|e| format!("清空剪贴板失败: {e}"))?;

        let hglobal: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes)
            .map_err(|e| format!("GlobalAlloc 失败: {e}"))?;
        let ptr = GlobalLock(hglobal);
        if ptr.is_null() {
            return Err("GlobalLock 失败".into());
        }
        copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
        let _ = GlobalUnlock(hglobal);
        // CF_UNICODETEXT = 13
        SetClipboardData(13u32, HANDLE(hglobal.0))
            .map_err(|e| format!("写入文本剪贴板失败: {e}"))?;
    }
    Ok(())
}
