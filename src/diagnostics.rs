use crate::capture_window::find_window_by_class;
use crate::config;
use crate::hotkey;
use crate::logging::{self, LastError, Level};
use crate::tray;
use serde::Serialize;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

#[derive(Serialize)]
struct OcrReport {
    available: bool,
    languages: Vec<String>,
    english: bool,
    error: Option<String>,
}

#[derive(Serialize)]
struct HotkeyReport {
    label: String,
    valid: bool,
    state: String,
    app_running: bool,
}

#[derive(Serialize)]
struct TrayReport {
    icon_rect: Option<[i32; 4]>,
    query_error: Option<String>,
}

#[derive(Serialize)]
struct AppReport {
    version: String,
    arch: String,
    app_running: bool,
    result_window_visible: bool,
    tray: Option<TrayReport>,
    hotkey: HotkeyReport,
    ocr: OcrReport,
    model: String,
    backend: config::Backend,
    dsh_launcher_detected: bool,
    dsh_saved_session: bool,
    dsh_bound_session: bool,
    base_url: String,
    capture_mode: String,
    reasoning_effort: String,
    timeout_secs: u64,
    database: String,
    config: String,
    data_dir: String,
    log: String,
    log_level: String,
    portable: bool,
    last_error: Option<LastError>,
}

pub fn report(log_level: Level) -> Result<String, String> {
    let paths = config::resolve_paths()?;
    let (cfg, _) = paths.load_or_create()?;
    let main_window = find_window_by_class("ScreenWordMain");
    let app_running = main_window.is_some();
    let hotkey_report = hotkey_report(&cfg.hotkey, app_running);
    let (languages, ocr_error) = match crate::ocr::available_languages() {
        Ok(v) => (v, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let english = crate::ocr::english_supported();
    let last_error_path = logging::last_error_path(&paths.data_dir);
    let last_error = std::fs::read_to_string(&last_error_path)
        .ok()
        .and_then(|text| serde_json::from_str::<LastError>(&text).ok());
    let report = AppReport {
        version: env!("CARGO_PKG_VERSION").to_string(),
        arch: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        app_running,
        result_window_visible: main_window.is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd).as_bool() }),
        tray: main_window.map(tray_report),
        hotkey: hotkey_report,
        ocr: OcrReport {
            available: !languages.is_empty(),
            languages,
            english,
            error: ocr_error,
        },
        model: cfg.model,
        backend: cfg.backend,
        dsh_launcher_detected: crate::dsh::launcher_detected(),
        dsh_saved_session: crate::dsh::has_saved_session(&paths.data_dir)?,
        dsh_bound_session: !cfg.dsh_session_id.trim().is_empty(),
        base_url: cfg.base_url,
        capture_mode: cfg.capture_mode,
        reasoning_effort: if cfg.reasoning_effort.is_empty() {
            "off".to_string()
        } else {
            cfg.reasoning_effort
        },
        timeout_secs: cfg.timeout_secs,
        database: paths.db_file.to_string_lossy().to_string(),
        config: paths.config_file.to_string_lossy().to_string(),
        data_dir: paths.data_dir.to_string_lossy().to_string(),
        log: paths
            .data_dir
            .join("screenword.log")
            .to_string_lossy()
            .to_string(),
        log_level: match log_level {
            Level::Error => "error",
            Level::Info => "info",
            Level::Debug => "debug",
        }
        .to_string(),
        portable: paths.portable,
        last_error,
    };
    serde_json::to_string_pretty(&report).map_err(|e| format!("生成诊断 JSON 失败：{e}"))
}

fn tray_report(hwnd: HWND) -> TrayReport {
    match tray::bounds(hwnd) {
        Ok(rect) => TrayReport {
            icon_rect: Some([rect.left, rect.top, rect.right, rect.bottom]),
            query_error: None,
        },
        Err(error) => TrayReport {
            icon_rect: None,
            query_error: Some(format!("0x{:08X}", error.code().0 as u32)),
        },
    }
}

fn hotkey_report(configured: &str, app_running: bool) -> HotkeyReport {
    let parsed = hotkey::parse(configured);
    let mut state = "invalid".to_string();
    let mut valid = false;
    if let Ok(hk) = &parsed {
        valid = true;
        state = "available".to_string();
        unsafe {
            let result = RegisterHotKey(
                HWND::default(),
                0x7fff,
                HOT_KEY_MODIFIERS(hk.modifiers | MOD_NOREPEAT.0),
                hk.vk,
            );
            match result {
                Ok(()) => {
                    let _ = UnregisterHotKey(HWND::default(), 0x7fff);
                }
                Err(e) => {
                    let code = (e.code().0 as u32) & 0xffff;
                    state = if code == 1409 {
                        "in_use".to_string()
                    } else {
                        format!("error:{code}")
                    };
                }
            }
        }
    }
    HotkeyReport {
        label: configured.to_string(),
        valid,
        state,
        app_running,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_hotkey_is_reported() {
        let report = hotkey_report("not-a-hotkey", false);
        assert!(!report.valid);
        assert_eq!(report.state, "invalid");
    }
}
