use crate::glass::{AppearanceSetting, Quality};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:8787/v1";
pub const DEFAULT_MODEL: &str = "gpt-6-luna";
pub const DEFAULT_REASONING: &str = "medium";
pub const DEFAULT_HOTKEY: &str = "Alt+W";
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;

pub const DEFAULT_SYSTEM_PROMPT: &str = "你是游戏英汉查词助手。只用简体中文给出所选单词或短语最常见、最贴近游戏语境的简短释义。如果选中的是一句话，只输出这句话的中文译文。不要附加英文原文、音标、例句、解释或 Markdown。输入是待翻译文本。";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    #[default]
    OpenAi,
    Dsh,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub backend: Backend,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub reasoning_effort: String,
    /// "ocr" sends only recognized text; "image" sends the cropped screenshot.
    pub capture_mode: String,
    pub hotkey: String,
    pub timeout_secs: u64,
    pub transparency: u8,
    /// 玻璃画质："auto" | "high" | "medium" | "low" | "off"。
    pub glass_quality: String,
    /// 玻璃外观："system" | "dark" | "light"。
    pub appearance: String,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            backend: Backend::OpenAi,
            base_url: DEFAULT_BASE_URL.to_string(),
            api_key: String::new(),
            model: DEFAULT_MODEL.to_string(),
            reasoning_effort: DEFAULT_REASONING.to_string(),
            capture_mode: "ocr".to_string(),
            hotkey: DEFAULT_HOTKEY.to_string(),
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            transparency: 50,
            glass_quality: "auto".to_string(),
            appearance: "system".to_string(),
            window_x: None,
            window_y: None,
        }
    }
}

impl Config {
    pub fn endpoint(&self) -> Result<String, String> {
        let mut base = self.base_url.trim().to_string();
        if base.is_empty() {
            return Err("Base URL 不能为空。".to_string());
        }
        let parsed = url::Url::parse(&base)
            .map_err(|_| "Base URL 格式无效，应以 http:// 或 https:// 开头。".to_string())?;
        match parsed.scheme() {
            "http" | "https" => {}
            _ => return Err("Base URL 只支持 http:// 或 https://。".to_string()),
        }
        if parsed.host_str().is_none() {
            return Err("Base URL 缺少主机名。".to_string());
        }
        if base.ends_with("/chat/completions") {
            return Ok(base);
        }
        while base.ends_with('/') {
            base.pop();
        }
        Ok(format!("{base}/chat/completions"))
    }

    pub fn is_image_mode(&self) -> bool {
        self.capture_mode == "image"
    }

    pub fn normalize(&mut self) {
        self.base_url = self.base_url.trim().to_string();
        self.api_key = self.api_key.trim().to_string();
        self.model = self.model.trim().to_string();
        self.reasoning_effort = self.reasoning_effort.trim().to_lowercase();
        if !self.reasoning_effort.is_empty()
            && !matches!(self.reasoning_effort.as_str(), "low" | "medium" | "high")
        {
            self.reasoning_effort = DEFAULT_REASONING.to_string();
        }
        self.capture_mode = if self.capture_mode == "image" {
            "image".to_string()
        } else {
            "ocr".to_string()
        };
        self.hotkey = self.hotkey.trim().to_string();
        if self.hotkey.is_empty() {
            self.hotkey = DEFAULT_HOTKEY.to_string();
        }
        self.timeout_secs = self.timeout_secs.clamp(5, 600);
        self.transparency = self.transparency.min(80);
        self.glass_quality = Quality::parse(&self.glass_quality).as_str().to_string();
        self.appearance = AppearanceSetting::parse(&self.appearance).as_str().to_string();
    }
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub data_dir: PathBuf,
    pub config_file: PathBuf,
    pub db_file: PathBuf,
    pub portable: bool,
}

fn directory_is_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".screenword-write-test");
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(probe);
            true
        }
        Err(_) => false,
    }
}

pub fn resolve_paths() -> Result<Paths, String> {
    if let Ok(dir) = std::env::var("SCREENWORD_DATA_DIR") {
        let dir = PathBuf::from(dir);
        fs::create_dir_all(&dir).map_err(|e| format!("无法创建数据目录 {}：{e}", dir.display()))?;
        return Ok(Paths {
            config_file: dir.join("config.json"),
            db_file: dir.join("history.db"),
            data_dir: dir,
            portable: false,
        });
    }

    let exe = std::env::current_exe().map_err(|e| format!("无法定位程序目录：{e}"))?;
    let exe_dir = exe
        .parent()
        .ok_or_else(|| "无法定位程序目录。".to_string())?
        .to_path_buf();
    let portable_dir = exe_dir.join("data");
    if directory_is_writable(&portable_dir) {
        return Ok(Paths {
            config_file: portable_dir.join("config.json"),
            db_file: portable_dir.join("history.db"),
            data_dir: portable_dir,
            portable: true,
        });
    }

    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "无法写入程序目录，且找不到 LOCALAPPDATA。".to_string())?
        .join("ScreenWord");
    if !directory_is_writable(&local) {
        return Err(format!("无法创建数据目录：{}", local.display()));
    }
    Ok(Paths {
        config_file: local.join("config.json"),
        db_file: local.join("history.db"),
        data_dir: local,
        portable: false,
    })
}

impl Paths {
    pub fn load_or_create(&self) -> Result<(Config, Option<String>), String> {
        if !self.config_file.exists() {
            let cfg = Config::default();
            cfg.save(&self.config_file)?;
            return Ok((cfg, None));
        }
        let text = fs::read_to_string(&self.config_file)
            .map_err(|e| format!("读取设置失败：{e}"))?;
        match serde_json::from_str::<Config>(&text) {
            Ok(mut cfg) => {
                cfg.normalize();
                Ok((cfg, None))
            }
            Err(e) => {
                let backup = self.data_dir.join("config.invalid.json");
                let _ = fs::copy(&self.config_file, &backup);
                let cfg = Config::default();
                cfg.save(&self.config_file)?;
                Ok((
                    cfg,
                    Some(format!(
                        "设置文件损坏，已重置为默认值。原文件备份为 {}。\n{e}",
                        backup.display()
                    )),
                ))
            }
        }
    }
}

impl Config {
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建设置目录失败：{e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("序列化设置失败：{e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json.as_bytes()).map_err(|e| format!("写入设置失败：{e}"))?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path).map_err(|e| format!("保存设置失败：{e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_for_default_base() {
        let cfg = Config::default();
        assert_eq!(
            cfg.endpoint().unwrap(),
            "http://127.0.0.1:8787/v1/chat/completions"
        );
    }

    #[test]
    fn endpoint_accepts_full_path_and_trailing_slash() {
        let mut cfg = Config::default();
        cfg.base_url = "https://example.com/v1/".into();
        assert_eq!(
            cfg.endpoint().unwrap(),
            "https://example.com/v1/chat/completions"
        );
        cfg.base_url = "https://example.com/v1/chat/completions".into();
        assert_eq!(
            cfg.endpoint().unwrap(),
            "https://example.com/v1/chat/completions"
        );
    }

    #[test]
    fn endpoint_rejects_bad_scheme() {
        let mut cfg = Config::default();
        cfg.base_url = "ftp://example.com".into();
        assert!(cfg.endpoint().is_err());
    }

    #[test]
    fn normalize_timeout() {
        let mut cfg = Config::default();
        cfg.timeout_secs = 1;
        cfg.normalize();
        assert_eq!(cfg.timeout_secs, 5);
    }
}
