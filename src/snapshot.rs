use crate::util::to_wide;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::{Error, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, WPARAM};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_APP};

pub const MESSAGE: u32 = WM_APP + 7;
const CAPACITY: usize = 4 * 1024 * 1024;
const HEADER: usize = std::mem::size_of::<u32>();

struct View {
    handle: HANDLE,
    address: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl View {
    fn name(pid: u32, nonce: usize) -> Vec<u16> {
        to_wide(&format!("Local\\ScreenWord-Snapshot-{pid}-{nonce:x}"))
    }

    unsafe fn open(pid: u32, nonce: usize, create: bool) -> windows::core::Result<Self> {
        let name = Self::name(pid, nonce);
        let handle = if create {
            CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, CAPACITY as u32, PCWSTR(name.as_ptr()))?
        } else {
            OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(name.as_ptr()))?
        };
        let address = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, CAPACITY);
        if address.Value.is_null() {
            let error = Error::from_win32();
            let _ = CloseHandle(handle);
            return Err(error);
        }
        Ok(Self { handle, address })
    }

    fn bytes(&self) -> *mut u8 {
        self.address.Value.cast()
    }
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.address);
            let _ = CloseHandle(self.handle);
        }
    }
}

pub fn request(window: HWND) -> Result<Vec<u8>, String> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as usize;
    unsafe {
        let pid = GetCurrentProcessId();
        let view = View::open(pid, nonce, true).map_err(|e| format!("建立截图通道失败：{e}"))?;
        let mut complete = 0;
        let sent = SendMessageTimeoutW(
            window, MESSAGE, WPARAM(pid as usize), LPARAM(nonce as isize),
            SMTO_ABORTIFHUNG, 2000, Some(&mut complete),
        );
        if sent.0 == 0 {
            return Err(format!("无法请求浮窗截图：{}", Error::from_win32()));
        }
        if complete != 1 {
            return Err("结果浮窗未能返回截图。请使用正在运行的同一版本。".into());
        }
        let bytes = view.bytes();
        let len = bytes.cast::<u32>().read() as usize;
        if !(1..=CAPACITY - HEADER).contains(&len) {
            return Err("结果浮窗返回了无效的截图。".into());
        }
        Ok(std::slice::from_raw_parts(bytes.add(HEADER), len).to_vec())
    }
}

pub fn respond(pid: u32, nonce: usize, png: &[u8]) -> Result<(), String> {
    if png.len() > CAPACITY - HEADER {
        return Err("结果浮窗截图超出调试通道容量。".into());
    }
    unsafe {
        let view = View::open(pid, nonce, false).map_err(|e| format!("打开截图通道失败：{e}"))?;
        let bytes = view.bytes();
        std::ptr::copy_nonoverlapping(png.as_ptr(), bytes.add(HEADER), png.len());
        bytes.cast::<u32>().write(png.len() as u32);
    }
    Ok(())
}
