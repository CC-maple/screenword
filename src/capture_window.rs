use crate::capture::Crop;
use std::ffi::c_void;
use std::fs;
use std::path::Path;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowRect, IsWindowVisible, SendMessageTimeoutW,
    PW_RENDERFULLCONTENT, SMTO_ABORTIFHUNG, WM_PRINTCLIENT,
};

struct FindContext {
    class: String,
    found: HWND,
}

unsafe extern "system" fn find_callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let context = &mut *(lparam.0 as *mut FindContext);
    let mut buffer = [0u16; 256];
    let len = GetClassNameW(hwnd, &mut buffer);
    if len > 0 && String::from_utf16_lossy(&buffer[..len as usize]) == context.class {
        context.found = hwnd;
        return BOOL(0);
    }
    BOOL(1)
}

pub fn find_window_by_class(class: &str) -> Option<HWND> {
    let mut context = FindContext {
        class: class.to_string(),
        found: HWND::default(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(find_callback),
            LPARAM(&mut context as *mut FindContext as isize),
        );
    }
    if context.found.0.is_null() {
        None
    } else {
        Some(context.found)
    }
}

pub fn capture_window_png(hwnd: HWND, out: &Path) -> Result<(), String> {
    if hwnd.0.is_null() {
        return Err("没有找到目标窗口。".to_string());
    }
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return Err("目标窗口当前不可见，请先从托盘打开。".to_string());
        }
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).map_err(|e| format!("读取窗口尺寸失败：{e}"))?;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width < 2 || height < 2 || width > 20000 || height > 20000 {
            return Err("窗口尺寸无效，无法截图。".to_string());
        }
        let byte_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "窗口尺寸过大，无法截图。".to_string())?;
        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return Err("获取屏幕设备上下文失败。".to_string());
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(HWND::default(), screen_dc);
            return Err("创建截图设备上下文失败。".to_string());
        }
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: byte_len as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let bitmap = CreateDIBSection(mem_dc, &bi, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|e| format!("创建截图位图失败：{e}"))?;
        let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
        let mut class = [0u16; 64];
        let class_len = GetClassNameW(hwnd, &mut class).max(0) as usize;
        let mut drawn = 0;
        // 四个窗口都是用 UpdateLayeredWindow 提交的分层窗口，PrintWindow 抓不到内容。
        let layered_card = [
            "ScreenWordMain",
            "ScreenWordSettings",
            "ScreenWordHistory",
            "ScreenWordDetail",
        ]
        .iter()
        .any(|name| class[..class_len].iter().copied().eq(name.encode_utf16()));
        let printed = if layered_card {
            SendMessageTimeoutW(hwnd, WM_PRINTCLIENT, WPARAM(mem_dc.0 as usize), LPARAM(0),
                SMTO_ABORTIFHUNG, 1000, Some(&mut drawn)).0 != 0 && drawn == 1
        } else {
            PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool()
        };
        let pixels = if printed && !bits.is_null() {
            let slice = std::slice::from_raw_parts(bits as *const u8, byte_len);
            let mut data = slice.to_vec();
            for px in data.chunks_exact_mut(4) {
                px[3] = 255;
            }
            if data.iter().any(|b| *b != 0) {
                Some(data)
            } else {
                None
            }
        } else {
            None
        };
        SelectObject(mem_dc, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(HWND::default(), screen_dc);
        let pixels = pixels.ok_or_else(|| {
            "PrintWindow 未能渲染窗口内容，请确认窗口未被保护或最小化。".to_string()
        })?;
        let png = crate::capture::encode_png(&Crop {
            width,
            height,
            pixels,
        })?;
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| format!("创建输出目录失败：{e}"))?;
            }
        }
        let tmp = out.with_extension("png.tmp");
        fs::write(&tmp, png).map_err(|e| format!("写入截图失败：{e}"))?;
        if out.exists() {
            let _ = fs::remove_file(out);
        }
        fs::rename(&tmp, out).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("保存截图失败：{e}")
        })?;
        Ok(())
    }
}
