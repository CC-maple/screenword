use crate::util::{format_local_time, now_unix};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 1024 * 1024;
const MAX_ARCHIVES: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error = 1,
    Info = 2,
    Debug = 3,
}

impl Level {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.to_ascii_lowercase().as_str() {
            "error" => Ok(Self::Error),
            "info" => Ok(Self::Info),
            "debug" => Ok(Self::Debug),
            _ => Err(format!("未知日志级别“{value}”，可用 error/info/debug。")),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct LastError {
    pub time: String,
    pub stage: String,
    pub message: String,
    pub request_id: u64,
}

struct Logger {
    path: PathBuf,
    dir: PathBuf,
    level: Level,
    file: File,
    bytes: u64,
}

static LOGGER: OnceLock<Mutex<Option<Logger>>> = OnceLock::new();

fn logger_cell() -> &'static Mutex<Option<Logger>> {
    LOGGER.get_or_init(|| Mutex::new(None))
}

pub fn init(dir: &Path, level: Level) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建日志目录失败：{e}"))?;
    let path = dir.join("screenword.log");
    let mut logger = open_logger(dir, path.clone(), level)?;
    if logger.bytes > MAX_LOG_BYTES {
        logger.rotate().map_err(|e| format!("轮转日志失败：{e}"))?;
    }
    if let Ok(mut slot) = logger_cell().lock() {
        *slot = Some(logger);
    }
    Ok(path)
}

pub fn log_path(dir: &Path) -> PathBuf {
    dir.join("screenword.log")
}

pub fn last_error_path(dir: &Path) -> PathBuf {
    dir.join("last-error.json")
}

fn open_logger(dir: &Path, path: PathBuf, level: Level) -> Result<Logger, String> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("打开日志失败：{e}"))?;
    let bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
    Ok(Logger {
        path,
        dir: dir.to_path_buf(),
        level,
        file,
        bytes,
    })
}

impl Logger {
    fn rotate(&mut self) -> std::io::Result<()> {
        let path = &self.path;
        let archive = |n: usize| -> PathBuf {
            let mut name = path.as_os_str().to_os_string();
            name.push(format!(".{n}"));
            PathBuf::from(name)
        };
        let oldest = archive(MAX_ARCHIVES);
        let _ = fs::remove_file(oldest);
        for n in (1..MAX_ARCHIVES).rev() {
            let from = archive(n);
            let to = archive(n + 1);
            if from.exists() {
                let _ = fs::rename(from, to);
            }
        }
        if path.exists() {
            let _ = fs::rename(path, archive(1));
        }
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.bytes = 0;
        Ok(())
    }

    fn append(&mut self, level: Level, req: u64, message: &str) {
        if level > self.level {
            return;
        }
        let one_line = message.replace(['\r', '\n'], " ");
        let req_part = if req == 0 {
            String::new()
        } else {
            format!(" [req={req:04}]")
        };
        let line = format!(
            "{} [{}]{} {}\r\n",
            timestamp(),
            level.label(),
            req_part,
            one_line
        );
        let bytes = line.as_bytes().len() as u64;
        if self.bytes + bytes > MAX_LOG_BYTES {
            if self.rotate().is_err() {
                return;
            }
        }
        if self.file.write_all(line.as_bytes()).is_ok() {
            self.bytes += bytes;
            let _ = self.file.flush();
        }
    }
}

fn timestamp() -> String {
    let now = SystemTime::now();
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_else(|_| now_unix());
    let millis = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_millis())
        .unwrap_or(0);
    format!("{}.{:03}", format_local_time(secs), millis)
}

fn append(level: Level, req: u64, message: &str) {
    if let Ok(mut slot) = logger_cell().lock() {
        if let Some(logger) = slot.as_mut() {
            logger.append(level, req, message);
        }
    }
}

pub fn info(req: u64, message: &str) {
    append(Level::Info, req, message);
}

pub fn debug(req: u64, message: &str) {
    append(Level::Debug, req, message);
}

pub fn error(req: u64, stage: &str, message: &str) {
    append(Level::Error, req, &format!("stage={stage} {message}"));
    let entry = LastError {
        time: timestamp(),
        stage: stage.to_string(),
        message: message.replace(['\r', '\n'], " "),
        request_id: req,
    };
    if let Ok(mut slot) = logger_cell().lock() {
        if let Some(logger) = slot.as_ref() {
            let path = last_error_path(&logger.dir);
            if let Ok(json) = serde_json::to_vec_pretty(&entry) {
                let tmp = path.with_extension("json.tmp");
                if fs::write(&tmp, json).is_ok() {
                    let _ = fs::rename(tmp, path);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_orders() {
        assert!(Level::Debug > Level::Info);
        assert!(Level::Info > Level::Error);
        assert_eq!(Level::parse("DEBUG").unwrap(), Level::Debug);
        assert!(Level::parse("trace").is_err());
    }
}
