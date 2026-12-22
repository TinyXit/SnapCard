//! 抓屏后端：Windows GDI `BitBlt`（v0.1 起步；Windows Graphics Capture 作为后续升级）。
//! 输出统一为 top-down RGBA8，坐标全部为物理像素。

/// 一帧完整的虚拟桌面截图（包含所有显示器）。
#[derive(Debug)]
pub struct Capture {
    pub virtual_x: i32,
    pub virtual_y: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Capture {
    /// 仅抓取全局物理坐标的一块屏幕区域（供滚动长截图逐帧采集；调用前应用覆盖层已隐藏）。
    #[cfg(target_os = "windows")]
    pub fn grab_region(x: i32, y: i32, width: u32, height: u32) -> Result<Vec<u8>, String> {
        use std::ffi::c_void;
        use std::mem::size_of;
        use windows::Win32::Graphics::Gdi::*;
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return Err(format!("滚动区域尺寸异常: {width}x{height}"));
        }
        unsafe {
            let screen = GetDC(None);
            if screen.0.is_null() { return Err("GetDC(NULL) 失败".into()); }
            let mem = CreateCompatibleDC(screen);
            if mem.0.is_null() { ReleaseDC(None, screen); return Err("CreateCompatibleDC 失败".into()); }
            let bmp = CreateCompatibleBitmap(screen, width as i32, height as i32);
            if bmp.0.is_null() { let _ = DeleteDC(mem); ReleaseDC(None, screen); return Err("CreateCompatibleBitmap 失败".into()); }
            let old = SelectObject(mem, HGDIOBJ(bmp.0));
            let copied = BitBlt(mem, 0, 0, width as i32, height as i32, screen, x, y, ROP_CODE(SRCCOPY.0));
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width as i32, biHeight: -(height as i32),
                biPlanes: 1, biBitCount: 32, biCompression: 0, biSizeImage: 0,
                biXPelsPerMeter: 0, biYPelsPerMeter: 0, biClrUsed: 0, biClrImportant: 0,
            };
            let mut buf = vec![0u8; width as usize * height as usize * 4];
            let lines = if copied.is_ok() {
                GetDIBits(mem, bmp, 0, height, Some(buf.as_mut_ptr() as *mut c_void), &mut bmi, DIB_RGB_COLORS)
            } else { 0 };
            let _ = SelectObject(mem, old);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            if copied.is_err() { return Err(format!("BitBlt 区域抓取失败: {:?}", copied.err())); }
            if lines == 0 { return Err("GetDIBits 区域抓取失败".into()); }
            for px in buf.chunks_exact_mut(4) { px.swap(0, 2); px[3] = 255; }
            Ok(buf)
        }
    }

    /// 抓取整个虚拟桌面。调用前应已隐藏本进程的贴图窗口，保证截图中不出现自己。
    pub fn grab() -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        {
            Self::grab_gdi()
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err("SnapCard 当前仅支持 Windows".to_string())
        }
    }

    #[cfg(target_os = "windows")]
    fn grab_gdi() -> Result<Self, String> {
        use std::ffi::c_void;
        use std::mem::size_of;
        use windows::Win32::Graphics::Gdi::*;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        };

        struct Resources {
            screen: HDC,
            mem: HDC,
            bmp: HBITMAP,
            old: HGDIOBJ,
        }
        impl Drop for Resources {
            fn drop(&mut self) {
                unsafe {
                    if !self.mem.0.is_null() {
                        if !self.old.0.is_null() {
                            SelectObject(self.mem, self.old);
                        }
                        if !self.bmp.0.is_null() {
                            let _ = DeleteObject(HGDIOBJ(self.bmp.0));
                        }
                        let _ = DeleteDC(self.mem);
                    }
                    if !self.screen.0.is_null() {
                        ReleaseDC(None, self.screen);
                    }
                }
            }
        }

        unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if vw <= 0 || vh <= 0 {
                return Err(format!("虚拟桌面尺寸异常: {vw}x{vh}"));
            }
            let screen = GetDC(None);
            if screen.0.is_null() {
                return Err("GetDC(NULL) 失败".into());
            }
            let mem = CreateCompatibleDC(screen);
            if mem.0.is_null() {
                ReleaseDC(None, screen);
                return Err("CreateCompatibleDC 失败".into());
            }
            let bmp = CreateCompatibleBitmap(screen, vw, vh);
            if bmp.0.is_null() {
                let _ = DeleteDC(mem);
                ReleaseDC(None, screen);
                return Err("CreateCompatibleBitmap 失败".into());
            }
            let old = SelectObject(mem, HGDIOBJ(bmp.0));
            let res = Resources { screen, mem, bmp, old };

            // 只做 SRCCOPY，不加 CAPTUREBLT：后者会让 DWM 临时重绘参与合成的分层表面，
            // 屏幕会出现一帧黑闪。Windows 8+ 由 DWM 合成可见桌面，普通 SRCCOPY 已包含
            // 屏幕上的半透明窗口；抓屏前本程序的覆盖层本身也处于隐藏状态。
            let rop = ROP_CODE(SRCCOPY.0);
            BitBlt(res.mem, 0, 0, vw, vh, res.screen, vx, vy, rop)
                .map_err(|e| format!("BitBlt 失败: {e}"))?;

            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: vw,
                biHeight: -vh, // 负高度 = top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0, // BI_RGB
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };

            let mut buf: Vec<u8> = vec![0u8; (vw as usize) * (vh as usize) * 4];
            let lines = GetDIBits(
                res.mem,
                res.bmp,
                0,
                vh as u32,
                Some(buf.as_mut_ptr() as *mut c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if lines == 0 {
                return Err("GetDIBits 失败".into());
            }
            // BGRA（alpha 未定义）→ RGBA，alpha 固定 255。
            for px in buf.chunks_exact_mut(4) {
                px.swap(0, 2);
                px[3] = 255;
            }
            Ok(Capture {
                virtual_x: vx,
                virtual_y: vy,
                width: vw as u32,
                height: vh as u32,
                rgba: buf,
            })
        }
    }

    /// 取一块全局物理坐标区域（必须完整落在虚拟桌面内），返回 top-down RGBA8。
    pub fn slice(&self, x: i32, y: i32, w: u32, h: u32) -> Result<Vec<u8>, String> {
        let vw = self.width as i64;
        let vh = self.height as i64;
        let rx = x as i64 - self.virtual_x as i64;
        let ry = y as i64 - self.virtual_y as i64;
        if rx < 0 || ry < 0 || rx + w as i64 > vw || ry + h as i64 > vh {
            return Err(format!("区域越界: ({x},{y},{w},{h}) 不在虚拟桌面内"));
        }
        let row_bytes = w as usize * 4;
        let mut out = Vec::with_capacity(row_bytes * h as usize);
        for row in 0..h as i64 {
            let start = ((ry + row) as usize * vw as usize + rx as usize) * 4;
            out.extend_from_slice(&self.rgba[start..start + row_bytes]);
        }
        Ok(out)
    }
}
