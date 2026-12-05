//! 液态玻璃渲染核心：屏幕背景抓取、模糊、玻璃合成、显示器能力探测。
//!
//! 设计要点：
//! * 背景模糊由程序自己完成（抓屏 → 降采样 → 盒式模糊 → 双线性采样），
//!   不依赖 Windows 11 的系统材质，Win10 也能得到真实的磨砂玻璃。
//! * 可读性由“亮度钳制”保证：模糊后的背景亮度被限制在安全区间，
//!   文字对比度在任何背景上都达标，不依赖显示器素质。
//! * 画质档位（Tier）决定特效强度；渐变用抖动掩盖色带；
//!   边缘用“暗线 + 亮线”双描边，低色域/低对比度屏幕上形状依然清晰。

use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiOpenDevRegKey,
    DIGCF_PRESENT, DIREG_DEV, GUID_DEVCLASS_MONITOR, SP_DEVINFO_DATA,
};
use windows::core::GUID;
use windows::Win32::Foundation::{COLORREF, ERROR_SUCCESS, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AlphaBlend, BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush,
    GetDC, GetDeviceCaps, ReleaseDC, SelectObject, SetDIBitsToDevice, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, BITSPIXEL, HORZRES, LOGPIXELSX,
    SRCCOPY, VERTRES,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    REG_VALUE_TYPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, UpdateLayeredWindow, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, ULW_ALPHA,
};

// ---------------------------------------------------------------------------
// 外观与画质档位
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// 完整效果：大半径模糊、边缘折射、高光渐变、柔和投影。
    High,
    /// 精简效果：保留模糊，去掉折射与大部分渐变，描边加重。
    Medium,
    /// 低质屏/弱机：仍抓屏模糊，但去掉边缘折射、高光渐变与光晕，染色最浓、描边最重。
    Low,
    /// 关闭：纯色不透明面板。
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Auto,
    High,
    Medium,
    Low,
    Off,
}

impl Quality {
    pub fn parse(value: &str) -> Self {
        match value {
            "high" => Self::High,
            "medium" => Self::Medium,
            "low" => Self::Low,
            "off" => Self::Off,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Off => "off",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppearanceSetting {
    System,
    Dark,
    Light,
}

impl AppearanceSetting {
    pub fn parse(value: &str) -> Self {
        match value {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

impl Tier {
    /// 是否需要抓取屏幕背景做真实模糊。
    pub fn uses_backdrop(self) -> bool {
        matches!(self, Self::High | Self::Medium | Self::Low)
    }
}

// ---------------------------------------------------------------------------
// 显示器能力探测
// ---------------------------------------------------------------------------

/// sRGB 色域在 CIE xy 平面上的三角形面积（用于和 EDID 基色比较）。
const SRGB_AREA: f32 = 0.11205;
/// 低于该覆盖率的屏幕视为低色域（45% NTSC ≈ 0.64）。
const LOW_GAMUT: f32 = 0.72;
/// 低于该覆盖率的屏幕按最保守档位处理。
const VERY_LOW_GAMUT: f32 = 0.55;

#[derive(Clone, Debug)]
pub struct DisplayProfile {
    pub bits_per_pixel: i32,
    pub dpi: u32,
    pub width: i32,
    pub height: i32,
    /// 以 sRGB 面积归一化的色域覆盖率，来自 EDID 基色；无法读取时为 None。
    pub gamut: Option<f32>,
    pub monitors: Vec<String>,
}

impl DisplayProfile {
    pub fn detect() -> Self {
        let (bits_per_pixel, dpi, width, height) = unsafe {
            let hdc = GetDC(HWND::default());
            if hdc.is_invalid() {
                (32, 96, 0, 0)
            } else {
                let values = (
                    GetDeviceCaps(hdc, BITSPIXEL),
                    GetDeviceCaps(hdc, LOGPIXELSX).max(96) as u32,
                    GetDeviceCaps(hdc, HORZRES),
                    GetDeviceCaps(hdc, VERTRES),
                );
                ReleaseDC(HWND::default(), hdc);
                values
            }
        };
        let mut gamut: Option<f32> = None;
        let mut monitors = Vec::new();
        for edid in unsafe { monitor_edids() } {
            if let Some((name, coverage)) = parse_edid(&edid) {
                if !name.is_empty() {
                    monitors.push(name);
                }
                gamut = Some(gamut.map(|g: f32| g.min(coverage)).unwrap_or(coverage));
            }
        }
        Self { bits_per_pixel, dpi, width, height, gamut, monitors }
    }

    pub fn low_gamut(&self) -> bool {
        self.gamut.map(|g| g < LOW_GAMUT).unwrap_or(false)
    }

    /// 自动档位：有真实信号才降级，探测不到时保持完整效果
    /// （可读性由亮度钳制保证，不依赖档位）。
    pub fn auto_tier(&self) -> Tier {
        if self.bits_per_pixel > 0 && self.bits_per_pixel < 24 {
            return Tier::Low;
        }
        match self.gamut {
            Some(g) if g < VERY_LOW_GAMUT => Tier::Low,
            Some(g) if g < LOW_GAMUT => Tier::Medium,
            _ => Tier::High,
        }
    }

    pub fn describe(&self) -> String {
        let gamut = match self.gamut {
            Some(g) => format!("{:.0}% sRGB", g * 100.0),
            None => "未知".to_string(),
        };
        format!(
            "{}x{}@{}dpi {}bit 色域 {} 显示器 [{}]",
            self.width,
            self.height,
            self.dpi,
            self.bits_per_pixel,
            gamut,
            if self.monitors.is_empty() { "未识别".to_string() } else { self.monitors.join(", ") }
        )
    }
}

/// 读取当前连接显示器的 EDID（只读注册表，不需要管理员权限）。
unsafe fn monitor_edids() -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let Ok(devs) = SetupDiGetClassDevsW(
        Some(&GUID_DEVCLASS_MONITOR),
        PCWSTR::null(),
        HWND::default(),
        DIGCF_PRESENT,
    ) else {
        return out;
    };
    let name = windows::core::w!("EDID");
    let mut index = 0u32;
    loop {
        let mut data = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ClassGuid: GUID::zeroed(),
            DevInst: 0,
            Reserved: 0,
        };
        if SetupDiEnumDeviceInfo(devs, index, &mut data).is_err() {
            break;
        }
        index += 1;
        let Ok(key) = SetupDiOpenDevRegKey(devs, &data, DIREG_DEV, 0, DIREG_DEV, KEY_READ.0) else {
            continue;
        };
        let mut size = 0u32;
        let found = RegQueryValueExW(key, name, None, None, None, Some(&mut size)) == ERROR_SUCCESS
            && (128..=4096).contains(&size);
        if found {
            let mut buffer = vec![0u8; size as usize];
            let mut kind = REG_VALUE_TYPE(0);
            if RegQueryValueExW(
                key,
                name,
                None,
                Some(&mut kind),
                Some(buffer.as_mut_ptr()),
                Some(&mut size),
            ) == ERROR_SUCCESS
            {
                buffer.truncate(size as usize);
                out.push(buffer);
            }
        }
        let _ = RegCloseKey(key);
    }
    let _ = SetupDiDestroyDeviceInfoList(devs);
    out
}

/// 从 EDID 解析显示器名称与色域覆盖率（相对 sRGB 面积）。
fn parse_edid(edid: &[u8]) -> Option<(String, f32)> {
    if edid.len() < 128 || edid[..8] != [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0] {
        return None;
    }
    let coord = |low: u8, high: u8, shift: u8| -> f32 {
        ((((high as u16) << 2) | ((low >> shift) & 0b11) as u16) as f32) / 1024.0
    };
    let (rx, ry) = (coord(edid[25], edid[27], 6), coord(edid[25], edid[28], 4));
    let (gx, gy) = (coord(edid[25], edid[29], 2), coord(edid[25], edid[30], 0));
    let (bx, by) = (coord(edid[26], edid[31], 6), coord(edid[26], edid[32], 4));
    let valid = |v: f32| v > 0.02 && v < 0.98;
    if ![rx, ry, gx, gy, bx, by].into_iter().all(valid) {
        return None;
    }
    let area = 0.5 * (rx * (gy - by) + gx * (by - ry) + bx * (ry - gy)).abs();
    let mut name = String::new();
    for block in edid[54..126].chunks_exact(18) {
        if block[..4] == [0, 0, 0, 0xfc] {
            name = block[5..18]
                .iter()
                .take_while(|b| **b != 0x0a && **b != 0)
                .map(|b| *b as char)
                .collect();
            break;
        }
    }
    Some((name.trim().to_string(), area / SRGB_AREA))
}

/// 读取系统浅色/深色设置（AppsUseLightTheme）。
pub fn system_appearance() -> Appearance {
    unsafe {
        let mut key = HKEY::default();
        let sub = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub, 0, KEY_READ, &mut key) != ERROR_SUCCESS {
            return Appearance::Light;
        }
        let mut value = 1u32;
        let mut kind = REG_VALUE_TYPE(0);
        let mut size = std::mem::size_of::<u32>() as u32;
        let name = windows::core::w!("AppsUseLightTheme");
        let ok = RegQueryValueExW(
            key,
            name,
            None,
            Some(&mut kind),
            Some(&mut value as *mut u32 as *mut u8),
            Some(&mut size),
        ) == ERROR_SUCCESS
            && kind == REG_DWORD;
        let _ = RegCloseKey(key);
        if ok && value == 0 {
            Appearance::Dark
        } else {
            Appearance::Light
        }
    }
}

/// 把用户设置与显示器能力合成最终渲染参数。
#[derive(Clone, Debug)]
pub struct Profile {
    pub display: DisplayProfile,
    pub quality: Quality,
    pub appearance_setting: AppearanceSetting,
    pub appearance: Appearance,
}

impl Profile {
    pub fn new(quality: Quality, appearance_setting: AppearanceSetting) -> Self {
        Self {
            display: DisplayProfile::detect(),
            quality,
            appearance_setting,
            appearance: appearance_setting.resolve(),
        }
    }

    pub fn tier(&self) -> Tier {
        match self.quality {
            Quality::Auto => self.display.auto_tier(),
            Quality::High => Tier::High,
            Quality::Medium => Tier::Medium,
            Quality::Low => Tier::Low,
            Quality::Off => Tier::Off,
        }
    }

    pub fn low_gamut(&self) -> bool {
        self.display.low_gamut()
    }

    /// 重新读取系统外观；返回是否发生变化。
    pub fn sync_system_appearance(&mut self) -> bool {
        let next = self.appearance_setting.resolve();
        let changed = next != self.appearance;
        self.appearance = next;
        changed
    }
}

impl AppearanceSetting {
    fn resolve(self) -> Appearance {
        match self {
            Self::System => system_appearance(),
            Self::Dark => Appearance::Dark,
            Self::Light => Appearance::Light,
        }
    }
}

// ---------------------------------------------------------------------------
// 位图表层
// ---------------------------------------------------------------------------

/// 32 位预乘 alpha 的 DIB 表层，可直接交给 UpdateLayeredWindow 或 BitBlt。
pub struct Surface {
    pub dc: HDC,
    pub bitmap: HBITMAP,
    old: HGDIOBJ,
    pixels: *mut u8,
    pub size: SIZE,
}

impl Surface {
    pub unsafe fn new(size: SIZE) -> windows::core::Result<Self> {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return Err(windows::core::Error::from_win32());
        }
        Self::with_dc(dc, size).inspect_err(|_| {
            let _ = DeleteDC(dc);
        })
    }

    pub unsafe fn with_dc(dc: HDC, size: SIZE) -> windows::core::Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels: *mut c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, None, 0)?;
        let old = SelectObject(dc, HGDIOBJ(bitmap.0));
        Ok(Self { dc, bitmap, old, pixels: pixels.cast(), size })
    }

    pub fn len(&self) -> usize {
        (self.size.cx.max(0) * self.size.cy.max(0) * 4) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub unsafe fn clear(&mut self) {
        std::ptr::write_bytes(self.pixels, 0, self.len());
    }

    pub unsafe fn pixels(&self) -> &[u8] {
        std::slice::from_raw_parts(self.pixels, self.len())
    }

    pub unsafe fn pixels_mut(&mut self) -> &mut [u8] {
        std::slice::from_raw_parts_mut(self.pixels, self.len())
    }

    /// 把表层作为分层窗口内容提交到屏幕。
    pub unsafe fn present(&self, hwnd: HWND, at: POINT) -> windows::core::Result<()> {
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1,
        };
        UpdateLayeredWindow(
            hwnd,
            None,
            Some(&at),
            Some(&self.size),
            self.dc,
            Some(&POINT::default()),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
    }

    pub unsafe fn blit(&self, target: HDC, x: i32, y: i32) -> windows::core::Result<()> {
        BitBlt(target, x, y, self.size.cx, self.size.cy, self.dc, 0, 0, SRCCOPY)
    }

    /// 按预乘 alpha 把表层混合到目标 DC 上。
    pub unsafe fn alpha_blit(&self, target: HDC, x: i32, y: i32) -> windows::core::Result<()> {
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1,
        };
        if AlphaBlend(
            target,
            x,
            y,
            self.size.cx,
            self.size.cy,
            self.dc,
            0,
            0,
            self.size.cx,
            self.size.cy,
            blend,
        )
        .as_bool()
        {
            Ok(())
        } else {
            Err(windows::core::Error::from_win32())
        }
    }
}

/// 把 BGRA 像素直接画到目标 DC（不透明）。
pub unsafe fn blit_pixels(
    target: HDC,
    pixels: &[u8],
    width: i32,
    height: i32,
    x: i32,
    y: i32,
) -> windows::core::Result<()> {
    if width <= 0 || height <= 0 || pixels.len() < (width * height * 4) as usize {
        return Err(windows::core::Error::from_win32());
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    let lines = SetDIBitsToDevice(
        target,
        x,
        y,
        width as u32,
        height as u32,
        0,
        0,
        0,
        height as u32,
        pixels.as_ptr() as *const c_void,
        &info,
        DIB_RGB_COLORS,
    );
    if lines == 0 {
        Err(windows::core::Error::from_win32())
    } else {
        Ok(())
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

// ---------------------------------------------------------------------------
// 背景抓取与模糊
// ---------------------------------------------------------------------------

pub struct Backdrop {
    pub width: i32,
    pub height: i32,
    /// BGRA，自上而下。
    pub pixels: Vec<u8>,
}

/// 抓取屏幕指定区域。调用方需要保证自身窗口此刻不遮挡该区域
/// （分层窗口可先提交全透明位图，普通窗口可先隐藏）。
pub unsafe fn capture_screen(rect: RECT) -> Option<Backdrop> {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 || width > 8192 || height > 8192 {
        return None;
    }
    let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let (x0, y0) = (rect.left.max(vx), rect.top.max(vy));
    let (x1, y1) = (
        rect.right.min(vx + GetSystemMetrics(SM_CXVIRTUALSCREEN)),
        rect.bottom.min(vy + GetSystemMetrics(SM_CYVIRTUALSCREEN)),
    );
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let screen = GetDC(HWND::default());
    if screen.is_invalid() {
        return None;
    }
    let mem = CreateCompatibleDC(screen);
    if mem.is_invalid() {
        ReleaseDC(HWND::default(), screen);
        return None;
    }
    let surface = Surface::with_dc(mem, SIZE { cx: width, cy: height }).ok()?;
    let copied = BitBlt(
        surface.dc,
        x0 - rect.left,
        y0 - rect.top,
        x1 - x0,
        y1 - y0,
        screen,
        x0,
        y0,
        SRCCOPY,
    )
    .is_ok();
    let _ = GdiFlush();
    ReleaseDC(HWND::default(), screen);
    if !copied {
        return None;
    }
    let pixels = surface.pixels().to_vec();
    // 整块全黑通常意味着抓取被拦截（安全桌面、独占全屏等），按失败处理。
    if pixels.iter().all(|b| *b == 0) {
        return None;
    }
    Some(Backdrop { width, height, pixels })
}

/// 窗口可见时抓取它背后的画面。
/// 
/// 分层窗口按 src_over 合成：屏幕 = 窗口预乘色 + (1 - α) · 背景。窗口位图已知，
/// 就能从抓到的屏幕像素里反解出背景，不必先提交一张全透明帧（那样窗口会闪一下）。
/// 不透明的位置（文字、描边，以及亮背景上被亮度钳制到不透明的玻璃）无法反解，
/// 用同一行、同一列最近的可信像素线性插值补上。
pub unsafe fn capture_backdrop(rect: RECT, frame: &Surface) -> Option<Backdrop> {
    let raw = capture_screen(rect)?;
    if frame.size.cx != raw.width || frame.size.cy != raw.height {
        return None;
    }
    let pixels =
        recover_backdrop(&raw.pixels, frame.pixels(), raw.width as usize, raw.height as usize)?;
    Some(Backdrop { width: raw.width, height: raw.height, pixels })
}

/// 从“窗口可见时抓到的屏幕”里还原背景。`screen` 与 `frame` 都是 BGRA，`frame` 为预乘 alpha。
fn recover_backdrop(screen: &[u8], frame: &[u8], width: usize, height: usize) -> Option<Vec<u8>> {
    let count = width.checked_mul(height)?;
    if screen.len() != count * 4 || frame.len() != count * 4 {
        return None;
    }
    let mut out = screen.to_vec();
    let mut known = vec![false; count];
    for i in 0..count {
        let alpha = frame[i * 4 + 3] as i32;
        if alpha >= 240 {
            continue;
        }
        known[i] = true;
        if alpha == 0 {
            continue;
        }
        let inverse = 255 - alpha;
        for c in 0..3 {
            let value = (screen[i * 4 + c] as i32 - frame[i * 4 + c] as i32) * 255 / inverse;
            out[i * 4 + c] = value.clamp(0, 255) as u8;
        }
    }
    fill_unknown(&mut out, &known, width, height);
    Some(out)
}

/// 用同一行、同一列最近的可信像素线性插值，补上无法反解的不透明位置。
fn fill_unknown(pixels: &mut [u8], known: &[bool], width: usize, height: usize) {
    const NONE: u32 = u32::MAX;
    let count = width * height;
    let mut left = vec![NONE; count];
    let mut right = vec![NONE; count];
    let mut top = vec![NONE; count];
    let mut bottom = vec![NONE; count];
    for y in 0..height {
        let row = y * width;
        let mut last = NONE;
        for x in 0..width {
            if known[row + x] {
                last = x as u32;
            }
            left[row + x] = last;
        }
        let mut next = NONE;
        for x in (0..width).rev() {
            if known[row + x] {
                next = x as u32;
            }
            right[row + x] = next;
        }
    }
    for x in 0..width {
        let mut last = NONE;
        for y in 0..height {
            if known[y * width + x] {
                last = y as u32;
            }
            top[y * width + x] = last;
        }
        let mut next = NONE;
        for y in (0..height).rev() {
            if known[y * width + x] {
                next = y as u32;
            }
            bottom[y * width + x] = next;
        }
    }
    let mut sum = [0u64; 3];
    let mut total = 0u64;
    for i in 0..count {
        if known[i] {
            for c in 0..3 {
                sum[c] += pixels[i * 4 + c] as u64;
            }
            total += 1;
        }
    }
    let mean = if total > 0 {
        [(sum[0] / total) as u8, (sum[1] / total) as u8, (sum[2] / total) as u8]
    } else {
        [0u8; 3]
    };
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            if known[i] {
                continue;
            }
            let mut acc = [0f32; 3];
            let mut weight = 0f32;
            let (l, r) = (left[i], right[i]);
            if l != NONE && r != NONE {
                let span = (r - l) as f32;
                let at = (x as u32 - l) as f32;
                for c in 0..3 {
                    let a = pixels[(y * width + l as usize) * 4 + c] as f32;
                    let b = pixels[(y * width + r as usize) * 4 + c] as f32;
                    acc[c] += (a * (span - at) + b * at) / span;
                }
                weight += 1.0;
            } else if l != NONE || r != NONE {
                let anchor = if l != NONE { l } else { r } as usize;
                for c in 0..3 {
                    acc[c] += pixels[(y * width + anchor) * 4 + c] as f32;
                }
                weight += 1.0;
            }
            let (t, b) = (top[i], bottom[i]);
            if t != NONE && b != NONE {
                let span = (b - t) as f32;
                let at = (y as u32 - t) as f32;
                for c in 0..3 {
                    let a = pixels[(t as usize * width + x) * 4 + c] as f32;
                    let d = pixels[(b as usize * width + x) * 4 + c] as f32;
                    acc[c] += (a * (span - at) + d * at) / span;
                }
                weight += 1.0;
            } else if t != NONE || b != NONE {
                let anchor = if t != NONE { t } else { b } as usize;
                for c in 0..3 {
                    acc[c] += pixels[(anchor * width + x) * 4 + c] as f32;
                }
                weight += 1.0;
            }
            for c in 0..3 {
                pixels[i * 4 + c] = if weight > 0.0 {
                    (acc[c] / weight).round().clamp(0.0, 255.0) as u8
                } else {
                    mean[c]
                };
            }
        }
    }
}

/// 降采样并模糊后的背景，颜色为 0..1 的 BGR 浮点。
pub struct Blurred {
    pub width: i32,
    pub height: i32,
    pub factor: i32,
    pub data: Vec<f32>,
}

impl Blurred {
    /// 以全分辨率坐标双线性采样。
    #[inline]
    pub fn sample(&self, x: f32, y: f32, out: &mut [f32; 3]) {
        let fx = ((x + 0.5) / self.factor as f32 - 0.5).clamp(0.0, (self.width - 1).max(0) as f32);
        let fy = ((y + 0.5) / self.factor as f32 - 0.5).clamp(0.0, (self.height - 1).max(0) as f32);
        let x0 = fx.floor() as i32;
        let y0 = fy.floor() as i32;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let w = self.width as usize;
        let at = |ix: i32, iy: i32| (iy as usize * w + ix as usize) * 3;
        let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
        for ch in 0..3 {
            let top = self.data[a + ch] + (self.data[b + ch] - self.data[a + ch]) * tx;
            let bottom = self.data[c + ch] + (self.data[d + ch] - self.data[c + ch]) * tx;
            out[ch] = top + (bottom - top) * ty;
        }
    }
}

pub fn blur_backdrop(backdrop: &Backdrop, factor: i32, radius: i32, passes: u32) -> Blurred {
    let factor = factor.max(1);
    let sw = (backdrop.width + factor - 1) / factor;
    let sh = (backdrop.height + factor - 1) / factor;
    let mut data = vec![0f32; (sw * sh * 3) as usize];
    for sy in 0..sh {
        let y0 = sy * factor;
        let y1 = (y0 + factor).min(backdrop.height);
        for sx in 0..sw {
            let x0 = sx * factor;
            let x1 = (x0 + factor).min(backdrop.width);
            let (mut b, mut g, mut r, mut n) = (0u32, 0u32, 0u32, 0u32);
            for y in y0..y1 {
                let row = (y * backdrop.width * 4) as usize;
                for x in x0..x1 {
                    let i = row + (x * 4) as usize;
                    b += backdrop.pixels[i] as u32;
                    g += backdrop.pixels[i + 1] as u32;
                    r += backdrop.pixels[i + 2] as u32;
                    n += 1;
                }
            }
            let inv = 1.0 / (n.max(1) as f32 * 255.0);
            let o = ((sy * sw + sx) * 3) as usize;
            data[o] = b as f32 * inv;
            data[o + 1] = g as f32 * inv;
            data[o + 2] = r as f32 * inv;
        }
    }
    for _ in 0..passes {
        box_blur(&mut data, sw, sh, radius);
    }
    Blurred { width: sw, height: sh, factor, data }
}

/// 可分离盒式模糊（边缘钳制），多次迭代近似高斯。
fn box_blur(data: &mut [f32], w: i32, h: i32, radius: i32) {
    if radius <= 0 || w <= 0 || h <= 0 {
        return;
    }
    let (wu, hu) = (w as usize, h as usize);
    let count = (2 * radius + 1) as f32;
    let mut tmp = vec![0f32; data.len()];
    for y in 0..hu {
        let row = y * wu * 3;
        for ch in 0..3 {
            let get = |x: i32| data[row + x.clamp(0, w - 1) as usize * 3 + ch];
            let mut sum = 0f32;
            for x in -radius..=radius {
                sum += get(x);
            }
            for x in 0..w {
                tmp[row + x as usize * 3 + ch] = sum / count;
                sum += get(x + radius + 1) - get(x - radius);
            }
        }
    }
    for x in 0..wu {
        for ch in 0..3 {
            let get = |y: i32| tmp[y.clamp(0, h - 1) as usize * wu * 3 + x * 3 + ch];
            let mut sum = 0f32;
            for y in -radius..=radius {
                sum += get(y);
            }
            for y in 0..h {
                data[y as usize * wu * 3 + x * 3 + ch] = sum / count;
                sum += get(y + radius + 1) - get(y - radius);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 玻璃面板合成
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outside {
    /// 面板外是透明区域，仅绘制柔和投影（分层浮窗）。
    Shadow,
    /// 面板外用抓到的背景原样填充（普通窗口的圆角“假透明”）。
    Backdrop,
}

pub struct Plate {
    /// 面板宽高（不含投影边距）。
    pub width: i32,
    pub height: i32,
    /// 投影边距；表层尺寸 = 面板 + 2 × 边距。
    pub margin: i32,
    pub radius: i32,
    /// 0..=80，越大越通透（沿用原有“底板透明度”设置）。
    pub clear: u8,
    pub scale: f32,
    pub appearance: Appearance,
    pub tier: Tier,
    pub low_gamut: bool,
    pub outside: Outside,
    /// 面板局部坐标下的“玻璃按钮”矩形。
    pub chips: Vec<RECT>,
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn luma(c: &[f32; 3]) -> f32 {
    0.114 * c[0] + 0.587 * c[1] + 0.299 * c[2]
}

/// 三角分布噪声，范围 [-1, 1]，用于打散渐变色带。
#[inline]
fn tri_noise(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h & 0xff) as f32 / 255.0 + ((h >> 8) & 0xff) as f32 / 255.0 - 1.0
}

/// 超椭圆（连续曲率）圆角矩形的有符号距离：内部为负，外部为正。
/// 同时返回指向外侧的单位方向，用于边缘高光与折射。
#[inline]
fn edge(px: f32, py: f32, hw: f32, hh: f32, rx: f32, ry: f32, r: f32) -> (f32, f32, f32) {
    let ax = (px - hw).abs() - rx;
    let ay = (py - hh).abs() - ry;
    let sx = if px >= hw { 1.0 } else { -1.0 };
    let sy = if py >= hh { 1.0 } else { -1.0 };
    if ax > 0.0 && ay > 0.0 {
        let ux = ax / r;
        let uy = ay / r;
        let f = (ux * ux * ux + uy * uy * uy).cbrt();
        let len = (ux * ux + uy * uy).sqrt().max(1e-4);
        ((f - 1.0) * r, ux / len * sx, uy / len * sy)
    } else if ax > ay {
        (ax - r, sx, 0.0)
    } else {
        (ay - r, 0.0, sy)
    }
}

/// 渲染不含文字的玻璃底板到 BGRA 预乘 alpha 缓冲。
pub fn render_plate(out: &mut [u8], plate: &Plate, backdrop: Option<&Blurred>, raw: Option<&Backdrop>) {
    let m = plate.margin.max(0);
    let sw = plate.width + 2 * m;
    let sh = plate.height + 2 * m;
    if sw <= 0 || sh <= 0 || out.len() < (sw * sh * 4) as usize {
        return;
    }
    let mf = m as f32;
    let hw = plate.width as f32 * 0.5;
    let hh = plate.height as f32 * 0.5;
    let r = (plate.radius as f32).max(1.0).min(hw).min(hh);
    let (rx, ry) = (hw - r, hh - r);
    let scale = plate.scale.max(1.0);
    let dark = plate.appearance == Appearance::Dark;
    let clear = (plate.clear.min(80) as f32) / 80.0;

    // 染色与亮度钳制：深色玻璃把背景压暗，浅色玻璃把背景提亮，
    // 两者都把玻璃亮度限制在文字对比度安全的区间内。
    let sat = match plate.tier {
        Tier::High => 1.7,
        Tier::Medium => 1.5,
        Tier::Low => 1.25,
        Tier::Off => 1.0,
    } + if plate.low_gamut { 0.3 } else { 0.0 };
    // 画质越保守，亮度钳制越紧：高档保留更多背景色彩，低档优先保证对比度。
    let (tint, tint_alpha, cap, floor) = if dark {
        let (cap_hi, alpha_lo) = match plate.tier {
            Tier::High => (0.50, 0.24),
            Tier::Medium => (0.44, 0.30),
            _ => (0.36, 0.42),
        };
        ([0.098, 0.078, 0.070], lerp(0.74, alpha_lo, clear), lerp(0.26, cap_hi, clear), 0.0)
    } else {
        let (floor_lo, alpha_lo) = match plate.tier {
            Tier::High => (0.72, 0.38),
            Tier::Medium => (0.76, 0.44),
            _ => (0.80, 0.52),
        };
        ([0.962, 0.970, 0.975], lerp(0.84, alpha_lo, clear), 1.0, lerp(0.88, floor_lo, clear))
    };
    let (line_w, line_base, line_dir, glow_w, glow_k, outline_w, outline_k, shadow_k, dither, lens) =
        match plate.tier {
            Tier::High => (1.3, 0.22, 0.55, 9.0, 0.16, 1.0, 0.34, 0.36, 0.5, 7.0),
            Tier::Medium => (1.3, 0.26, 0.38, 5.0, 0.10, 1.0, 0.38, 0.30, 1.0, 0.0),
            Tier::Low => (1.2, 0.34, 0.0, 0.0, 0.0, 1.4, 0.46, 0.22, 1.5, 0.0),
            Tier::Off => (1.2, 0.30, 0.0, 0.0, 0.0, 1.2, 0.40, 0.0, 1.0, 0.0),
        };
    let (line_w, line_c, glow_w, outline_w, lens) =
        (line_w * scale, 1.6 * scale, glow_w * scale, outline_w * scale, lens * scale);
    let (line_base, line_dir) = if dark { (line_base, line_dir) } else { (line_base * 0.45, line_dir * 0.45) };
    let rim_span = glow_w.max(line_c + line_w) + 1.0;
    let grad = match plate.tier {
        Tier::High => 0.08,
        Tier::Medium => 0.05,
        _ => 0.0,
    };
    let shadow_falloff = mf.max(1.0);
    let shadow_off = 3.0 * scale;
    let pane_alpha = if matches!(plate.tier, Tier::Off) { 1.0 } else { lerp(0.97, 0.82, clear) };

    for y in 0..sh {
        let cy = y as f32 + 0.5 - mf;
        for x in 0..sw {
            let cx = x as f32 + 0.5 - mf;
            let o = ((y * sw + x) * 4) as usize;
            let (e, dx, dy) = edge(cx, cy, hw, hh, rx, ry, r);
            let cov = (0.5 - e).clamp(0.0, 1.0);
            let noise = tri_noise(x, y) * dither;

            let mut inside = [0f32; 3];
            let mut in_alpha = 0f32;
            if cov > 0.0 {
                let d_in = -e;
                if let Some(bd) = backdrop {
                    let (mut sx, mut sy) = (cx, cy);
                    if lens > 0.0 && d_in < lens * 1.6 {
                        let k = (1.0 - d_in / (lens * 1.6)).max(0.0);
                        sx -= dx * lens * k * k;
                        sy -= dy * lens * k * k;
                    }
                    bd.sample(sx + mf, sy + mf, &mut inside);
                    let l = luma(&inside);
                    for c in inside.iter_mut() {
                        *c = (l + (*c - l) * sat).clamp(0.0, 1.0);
                    }
                    let l = luma(&inside);
                    if dark {
                        if l > cap {
                            let k = cap / l;
                            for c in inside.iter_mut() {
                                *c *= k;
                            }
                        }
                    } else if l < floor {
                        let add = floor - l;
                        for c in inside.iter_mut() {
                            *c = (*c + add).min(1.0);
                        }
                    }
                    for i in 0..3 {
                        inside[i] = inside[i] * (1.0 - tint_alpha) + tint[i] * tint_alpha;
                    }
                    let g = 1.0 + grad * (0.5 - cy / plate.height.max(1) as f32);
                    for c in inside.iter_mut() {
                        *c = (*c * g).clamp(0.0, 1.0);
                    }
                    in_alpha = 1.0;
                } else {
                    inside = tint;
                    in_alpha = pane_alpha;
                }

                // 边缘：最外一圈暗线保证亮背景上轮廓可见，紧贴其内的亮线
                // 保证暗背景上轮廓可见；高光朝左上方更强，模拟环境光。
                if d_in < rim_span {
                    let light = 0.5 + 0.5 * (dx * -0.55 + dy * -0.83);
                    let lt = (1.0 - (d_in - line_c).abs() / line_w).max(0.0);
                    let mut add = lt * lt * (line_base + line_dir * light);
                    if glow_w > 0.0 {
                        let g = (1.0 - d_in / glow_w).max(0.0);
                        add += g * g * g * glow_k * (0.3 + 0.7 * light);
                    }
                    add = add.min(0.95);
                    for c in inside.iter_mut() {
                        *c += (1.0 - *c) * add;
                    }
                    let ot = (1.0 - d_in / outline_w).max(0.0);
                    let dk = ot * ot * outline_k;
                    for c in inside.iter_mut() {
                        *c *= 1.0 - dk;
                    }
                }

                for chip in &plate.chips {
                    let (cw, ch) = ((chip.right - chip.left) as f32, (chip.bottom - chip.top) as f32);
                    let (ccx, ccy) = ((chip.left + chip.right) as f32 * 0.5, (chip.top + chip.bottom) as f32 * 0.5);
                    let rr = (ch * 0.5).min(cw * 0.5);
                    let qx = ((cx - ccx).abs() - (cw * 0.5 - rr)).max(0.0);
                    let qy = ((cy - ccy).abs() - (ch * 0.5 - rr)).max(0.0);
                    let dist = (qx * qx + qy * qy).sqrt() - rr;
                    let c = (0.5 - dist).clamp(0.0, 1.0);
                    if c > 0.0 {
                        // 按钮本体略微提亮，边缘加一圈细亮线，像一块嵌在玻璃上的小玻璃片。
                        let rim = (1.0 - dist.abs() / (1.2 * scale)).max(0.0);
                        if dark {
                            let add = (0.09 + 0.16 * rim) * c;
                            for v in inside.iter_mut() {
                                *v += (1.0 - *v) * add;
                            }
                        } else {
                            let sub = (0.055 + 0.08 * rim) * c;
                            for v in inside.iter_mut() {
                                *v *= 1.0 - sub;
                            }
                        }
                    }
                }
            }

            let mut outside = [0f32; 3];
            let mut out_alpha = 0f32;
            if cov < 1.0 {
                match plate.outside {
                    Outside::Shadow => {
                        if shadow_k > 0.0 {
                            let (es, _, _) = edge(cx, cy - shadow_off, hw, hh, rx, ry, r);
                            let t = (es / shadow_falloff).clamp(0.0, 1.0);
                            out_alpha = (1.0 - t) * (1.0 - t) * (1.0 - t) * shadow_k;
                        }
                    }
                    Outside::Backdrop => {
                        if let Some(b) = raw {
                            let ix = (cx + mf).floor().clamp(0.0, (b.width - 1) as f32) as usize;
                            let iy = (cy + mf).floor().clamp(0.0, (b.height - 1) as f32) as usize;
                            let i = (iy * b.width as usize + ix) * 4;
                            outside = [
                                b.pixels[i] as f32 / 255.0,
                                b.pixels[i + 1] as f32 / 255.0,
                                b.pixels[i + 2] as f32 / 255.0,
                            ];
                        } else {
                            outside = tint;
                        }
                        out_alpha = 1.0;
                    }
                }
            }

            let alpha = cov * in_alpha + (1.0 - cov) * out_alpha;
            for ch in 0..3 {
                let v = (cov * in_alpha * inside[ch] + (1.0 - cov) * out_alpha * outside[ch]) * 255.0 + noise;
                out[o + ch] = v.clamp(0.0, 255.0) as u8;
            }
            out[o + 3] = (alpha * 255.0 + noise).clamp(0.0, 255.0) as u8;
        }
    }
}

// ---------------------------------------------------------------------------
// 文字叠加
// ---------------------------------------------------------------------------

/// 文字周围的光晕（单通道覆盖率），用来在复杂背景上托住字形边缘。
pub struct Halo {
    pub width: i32,
    pub height: i32,
    pub factor: i32,
    pub data: Vec<f32>,
}

impl Halo {
    #[inline]
    pub fn sample(&self, x: i32, y: i32) -> f32 {
        if self.data.is_empty() {
            return 0.0;
        }
        let fx = ((x as f32 + 0.5) / self.factor as f32 - 0.5).clamp(0.0, (self.width - 1).max(0) as f32);
        let fy = ((y as f32 + 0.5) / self.factor as f32 - 0.5).clamp(0.0, (self.height - 1).max(0) as f32);
        let x0 = fx.floor() as i32;
        let y0 = fy.floor() as i32;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let w = self.width as usize;
        let at = |ix: i32, iy: i32| self.data[iy as usize * w + ix as usize];
        let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * tx;
        let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * tx;
        top + (bottom - top) * ty
    }
}

/// 由两层文字覆盖率生成光晕。
pub fn build_halo(main: &[u8], dim: &[u8], width: i32, height: i32) -> Halo {
    let factor = 2;
    let sw = (width + factor - 1) / factor;
    let sh = (height + factor - 1) / factor;
    let mut data = vec![0f32; (sw * sh) as usize];
    for sy in 0..sh {
        let y0 = sy * factor;
        let y1 = (y0 + factor).min(height);
        for sx in 0..sw {
            let x0 = sx * factor;
            let x1 = (x0 + factor).min(width);
            let (mut sum, mut n) = (0u32, 0u32);
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * width + x) as usize;
                    sum += main[i * 4].max(dim[i * 4]) as u32;
                    n += 1;
                }
            }
            data[(sy * sw + sx) as usize] = sum as f32 / (n.max(1) as f32 * 255.0);
        }
    }
    let mut plane = vec![0f32; (sw * sh * 3) as usize];
    for (i, v) in data.iter().enumerate() {
        plane[i * 3] = *v;
        plane[i * 3 + 1] = *v;
        plane[i * 3 + 2] = *v;
    }
    // 两遍半径 1（半分辨率）≈ 全分辨率 ±4px：只贴着字形边缘托底，
    // 再宽就会在字周围形成一圈雾，反而降低清晰度。
    for _ in 0..2 {
        box_blur(&mut plane, sw, sh, 1);
    }
    for (i, v) in plane.iter().enumerate() {
        data[i / 3] = *v;
    }
    Halo { width: sw, height: sh, factor, data }
}

// ---------------------------------------------------------------------------
// 控件底板：抗锯齿圆角矩形与键色叠加
// ---------------------------------------------------------------------------

/// 圆角矩形的有符号距离（内部为负，外部为正）。
#[inline]
pub fn round_rect_distance(px: f32, py: f32, rect: &RECT, radius: f32) -> f32 {
    let hw = (rect.right - rect.left) as f32 * 0.5;
    let hh = (rect.bottom - rect.top) as f32 * 0.5;
    let cx = (rect.left + rect.right) as f32 * 0.5;
    let cy = (rect.top + rect.bottom) as f32 * 0.5;
    let r = radius.max(0.0).min(hw).min(hh);
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let outside = (qx.max(0.0) * qx.max(0.0) + qy.max(0.0) * qy.max(0.0)).sqrt();
    outside + qx.max(qy).min(0.0) - r
}

/// 把抗锯齿圆角矩形混合到预乘 alpha 缓冲上。
/// color 为 BGR（0..1），alpha 为填充不透明度；
/// edge 为贴着边界内侧的描边 (BGR, 不透明度, 线宽)。
pub fn blend_round_rect(
    out: &mut [u8],
    width: i32,
    height: i32,
    rect: RECT,
    radius: f32,
    color: [f32; 3],
    alpha: f32,
    edge: Option<([f32; 3], f32, f32)>,
) {
    if width <= 0 || height <= 0 || alpha <= 0.0 {
        return;
    }
    let (x0, y0) = (rect.left.max(0), rect.top.max(0));
    let (x1, y1) = (rect.right.min(width), rect.bottom.min(height));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let w = width as usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let d = round_rect_distance(x as f32 + 0.5, y as f32 + 0.5, &rect, radius);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let o = (y as usize * w + x as usize) * 4;
            let k = (alpha * cov).min(1.0);
            let mut c = [out[o] as f32 / 255.0, out[o + 1] as f32 / 255.0, out[o + 2] as f32 / 255.0];
            let mut a = out[o + 3] as f32 / 255.0;
            for ch in 0..3 {
                c[ch] = c[ch] * (1.0 - k) + color[ch] * k;
            }
            a += (1.0 - a) * k;
            if let Some((ec, ea, ew)) = edge {
                if ew > 0.0 && ea > 0.0 {
                    let band = (1.0 + d / ew).clamp(0.0, 1.0) * ea * cov;
                    for ch in 0..3 {
                        c[ch] = c[ch] * (1.0 - band) + ec[ch] * band;
                    }
                    a += (1.0 - a) * band;
                }
            }
            for ch in 0..3 {
                out[o + ch] = (c[ch] * 255.0).round().clamp(0.0, 255.0) as u8;
            }
            out[o + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// 用键色填满临时位图左上角 (cw × ch) 区域（CPU 写入，不受 GDI 状态影响）。
pub fn fill_key(scratch: &mut [u8], width: i32, height: i32, cw: i32, ch: i32, key: [f32; 3]) {
    let (w, h) = (width.max(0) as usize, height.max(0) as usize);
    let (cw, ch) = (cw.max(0) as usize, ch.max(0) as usize);
    let bytes = [
        (key[0] * 255.0).round().clamp(0.0, 255.0) as u8,
        (key[1] * 255.0).round().clamp(0.0, 255.0) as u8,
        (key[2] * 255.0).round().clamp(0.0, 255.0) as u8,
        255u8,
    ];
    for y in 0..ch.min(h) {
        let row = y * w * 4;
        for x in 0..cw.min(w) {
            let o = row + x * 4;
            scratch[o..o + 4].copy_from_slice(&bytes);
        }
    }
}

/// 把临时位图左上角 (cw × ch) 的打印结果按键色差值叠加到 rect 区域：
/// 结果 = 底板 + (打印像素 − 键色)。键色处不变，文字与选中高亮按原色出现。
pub fn transfer_keyed(
    out: &mut [u8],
    width: i32,
    height: i32,
    rect: RECT,
    scratch: &[u8],
    scratch_width: i32,
    key: [f32; 3],
) {
    if width <= 0 || height <= 0 || scratch_width <= 0 {
        return;
    }
    let (w, h, sw) = (width as usize, height as usize, scratch_width as usize);
    let cw = (rect.right - rect.left).max(0) as usize;
    let ch = (rect.bottom - rect.top).max(0) as usize;
    let kb = [key[0] * 255.0, key[1] * 255.0, key[2] * 255.0];
    for y in 0..ch {
        let py = rect.top + y as i32;
        if py < 0 || py as usize >= h {
            continue;
        }
        for x in 0..cw {
            let px = rect.left + x as i32;
            if px < 0 || px as usize >= w || y >= h || x >= sw {
                continue;
            }
            let so = (y * sw + x) * 4;
            let po = (py as usize * w + px as usize) * 4;
            for c in 0..3 {
                let v = out[po + c] as f32 + scratch[so + c] as f32 - kb[c];
                out[po + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}
/// 文字覆盖率的锐化：把抗锯齿边缘的斜率调陡，字形更利落（0 与 1 保持不变）。
#[inline]
fn sharpen_ink(v: f32) -> f32 {
    const K: f32 = 0.45;
    (v * (1.0 + K) / (1.0 + K * v)).clamp(0.0, 1.0)
}

#[inline]
fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// 把文字覆盖率叠加到玻璃底板上（就地修改预乘 alpha 缓冲）。
///
/// 清晰度取决于两件事：
/// * 深色外观是亮字压暗底，抗锯齿边缘若直接在 sRGB 值上混合会被明显压暗，
///   16px 汉字的横笔画只有约 50% 覆盖率，合成后发灰发细；改为在线性光里混合，
///   笔画才饱满。
/// * 覆盖率再做一次轻微锐化，让字形边缘更陡。
/// 浅色外观是暗字压亮底，sRGB 空间混合本来就让笔画更实，保持不变。
pub fn apply_ink(
    out: &mut [u8],
    width: i32,
    height: i32,
    main: &[u8],
    dim: &[u8],
    halo: &Halo,
    appearance: Appearance,
    halo_strength: f32,
) {
    let dark = appearance == Appearance::Dark;
    let (main_col, dim_col): ([f32; 3], [f32; 3]) = if dark {
        ([1.0, 1.0, 1.0], [0.84, 0.82, 0.80])
    } else {
        ([0.10, 0.08, 0.07], [0.40, 0.36, 0.33])
    };
    let main_lin = main_col.map(srgb_to_linear);
    let dim_lin = dim_col.map(srgb_to_linear);
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) as usize;
            // 墨迹层是 BGRA，每像素 4 字节，覆盖率取蓝色通道。
            let m = main[i * 4] as f32 / 255.0;
            let d = dim[i * 4] as f32 / 255.0;
            let h = halo.sample(x, y) * halo_strength;
            if m == 0.0 && d == 0.0 && h < 0.004 {
                continue;
            }
            let o = i * 4;
            let mut p = [out[o] as f32 / 255.0, out[o + 1] as f32 / 255.0, out[o + 2] as f32 / 255.0];
            let mut a = out[o + 3] as f32 / 255.0;
            if h > 0.0 {
                let k = h.min(1.0);
                if dark {
                    for c in p.iter_mut() {
                        *c *= 1.0 - k;
                    }
                } else {
                    for c in p.iter_mut() {
                        *c = *c * (1.0 - k) + k;
                    }
                }
                a = a * (1.0 - k) + k;
            }
            if d > 0.0 {
                let k = sharpen_ink(d);
                if dark {
                    for ch in 0..3 {
                        let base = srgb_to_linear(p[ch]);
                        p[ch] = linear_to_srgb(base * (1.0 - k) + dim_lin[ch] * k);
                    }
                } else {
                    for ch in 0..3 {
                        p[ch] = p[ch] * (1.0 - k) + dim_col[ch] * k;
                    }
                }
                a = a * (1.0 - k) + k;
            }
            if m > 0.0 {
                let k = sharpen_ink(m);
                if dark {
                    for ch in 0..3 {
                        let base = srgb_to_linear(p[ch]);
                        p[ch] = linear_to_srgb(base * (1.0 - k) + main_lin[ch] * k);
                    }
                } else {
                    for ch in 0..3 {
                        p[ch] = p[ch] * (1.0 - k) + main_col[ch] * k;
                    }
                }
                a = a * (1.0 - k) + k;
            }
            for ch in 0..3 {
                out[o + ch] = (p[ch] * 255.0).round().clamp(0.0, 255.0) as u8;
            }
            out[o + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// sRGB 基色（BT.709），面积即 SRGB_AREA。
    const SRGB_PRIMARIES: [(f32, f32); 3] = [(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)];
    /// D65 白点，用于把基色三角形按比例向内收缩。
    const WHITE: (f32, f32) = (0.3127, 0.3290);

    /// 按 EDID 1.3/1.4 的编码写入六个基色坐标：
    /// 高 8 位在字节 27..=32，低 2 位在字节 25/26 的对应位域。
    fn edid_with_primaries(primaries: [(f32, f32); 3]) -> Vec<u8> {
        let mut edid = vec![0u8; 128];
        edid[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
        let put = |low: &mut u8, shift: u8, high: &mut u8, v: f32| {
            let bits = (v * 1024.0).round().clamp(0.0, 1023.0) as u16;
            *low |= ((bits & 0b11) as u8) << shift;
            *high = (bits >> 2) as u8;
        };
        let [(rx, ry), (gx, gy), (bx, by)] = primaries;
        let (mut b25, mut b26) = (0u8, 0u8);
        put(&mut b25, 6, &mut edid[27], rx);
        put(&mut b25, 4, &mut edid[28], ry);
        put(&mut b25, 2, &mut edid[29], gx);
        put(&mut b25, 0, &mut edid[30], gy);
        put(&mut b26, 6, &mut edid[31], bx);
        put(&mut b26, 4, &mut edid[32], by);
        edid[25] = b25;
        edid[26] = b26;
        edid
    }

    /// 把基色三角形朝白点收缩 k 倍，面积按 k² 缩小。
    fn shrink(primaries: [(f32, f32); 3], k: f32) -> [(f32, f32); 3] {
        primaries.map(|(x, y)| (WHITE.0 + (x - WHITE.0) * k, WHITE.1 + (y - WHITE.1) * k))
    }

    fn profile_with(gamut: Option<f32>) -> DisplayProfile {
        DisplayProfile {
            bits_per_pixel: 32,
            dpi: 96,
            width: 1920,
            height: 1080,
            gamut,
            monitors: Vec::new(),
        }
    }

    #[test]
    fn srgb_primaries_give_full_coverage() {
        let edid = edid_with_primaries(SRGB_PRIMARIES);
        let (_, coverage) = parse_edid(&edid).expect("应能解析");
        assert!((coverage - 1.0).abs() < 0.01, "coverage = {coverage}");
        let profile = profile_with(Some(coverage));
        assert_eq!(profile.auto_tier(), Tier::High);
        assert!(!profile.low_gamut());
    }

    #[test]
    fn ntsc45_primaries_land_in_medium() {
        // 45% NTSC 的色域面积约为 sRGB 的 63.5%。
        let edid = edid_with_primaries(shrink(SRGB_PRIMARIES, 0.635f32.sqrt()));
        let (_, coverage) = parse_edid(&edid).expect("应能解析");
        assert!((coverage - 0.635).abs() < 0.02, "coverage = {coverage}");
        let profile = profile_with(Some(coverage));
        assert_eq!(profile.auto_tier(), Tier::Medium);
        assert!(profile.low_gamut());
    }

    #[test]
    fn very_low_gamut_lands_in_low() {
        let edid = edid_with_primaries(shrink(SRGB_PRIMARIES, 0.45f32.sqrt()));
        let (_, coverage) = parse_edid(&edid).expect("应能解析");
        assert!(coverage < VERY_LOW_GAMUT, "coverage = {coverage}");
        assert_eq!(profile_with(Some(coverage)).auto_tier(), Tier::Low);
    }

    #[test]
    fn unreadable_edid_stays_high() {
        assert!(parse_edid(&[0u8; 128]).is_none());
        assert!(parse_edid(&[0u8; 64]).is_none());
        let profile = profile_with(None);
        assert_eq!(profile.auto_tier(), Tier::High);
        assert!(!profile.low_gamut());
    }

    #[test]
    fn low_bit_depth_falls_back_to_low() {
        let mut profile = profile_with(Some(1.0));
        profile.bits_per_pixel = 16;
        assert_eq!(profile.auto_tier(), Tier::Low);
    }

    /// 转储本机真实 EDID，用于确认注册表路径与解码结果。
    /// 运行：cargo test -- --ignored --nocapture dump_real_display
    #[test]
    #[ignore = "依赖真实显示器，手动运行"]
    fn dump_real_display() {
        for edid in unsafe { monitor_edids() } {
            let hex: Vec<String> = edid[..edid.len().min(128)].iter().map(|b| format!("{b:02x}")).collect();
            println!("EDID {} 字节: {}", edid.len(), hex.join(" "));
            println!("  解析结果: {:?}", parse_edid(&edid));
        }
        println!("本机: {}", DisplayProfile::detect().describe());
    }

    #[test]
    fn backdrop_is_recovered_from_a_visible_window() {
        let (w, h) = (24usize, 16usize);
        let mut backdrop = vec![0u8; w * h * 4];
        let mut frame = vec![0u8; w * h * 4];
        let mut screen = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                backdrop[i] = (40 + x * 6) as u8;
                backdrop[i + 1] = (60 + y * 8) as u8;
                backdrop[i + 2] = 150;
                backdrop[i + 3] = 255;
                // 外圈全透明、中间半透明玻璃、一小块不透明“文字”。
                let alpha: u32 = if x < 2 || y < 2 || x >= w - 2 || y >= h - 2 {
                    0
                } else if (10..13).contains(&x) && (6..9).contains(&y) {
                    255
                } else {
                    140
                };
                frame[i] = (30 * alpha / 255) as u8;
                frame[i + 1] = (50 * alpha / 255) as u8;
                frame[i + 2] = (70 * alpha / 255) as u8;
                frame[i + 3] = alpha as u8;
                for c in 0..3 {
                    screen[i + c] = (frame[i + c] as u32
                        + backdrop[i + c] as u32 * (255 - alpha) / 255)
                        .min(255) as u8;
                }
                screen[i + 3] = 255;
            }
        }
        let out = recover_backdrop(&screen, &frame, w, h).expect("应能还原背景");
        for i in 0..(w * h) {
            let alpha = frame[i * 4 + 3];
            for c in 0..3 {
                let got = out[i * 4 + c] as i32;
                let want = backdrop[i * 4 + c] as i32;
                let tolerance = if alpha == 0 { 0 } else { 6 };
                assert!(
                    (got - want).abs() <= tolerance,
                    "像素 {i} 通道 {c}：alpha={alpha} 还原 {got}，实际 {want}"
                );
            }
        }
    }
}
