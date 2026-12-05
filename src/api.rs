use crate::config::{Config, DEFAULT_SYSTEM_PROMPT};
use base64::Engine as _;
use serde_json::{json, Value};
use std::ffi::c_void;
use std::time::Duration;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_CONNECTION_ERROR,
    ERROR_WINHTTP_NAME_NOT_RESOLVED, ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_TIMEOUT,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

pub enum Input {
    Text(String),
    Png(Vec<u8>),
}

pub fn chat(config: &Config, input: &Input) -> Result<String, String> {
    if config.api_key.trim().is_empty() {
        return Err("尚未填写 API Key，请点“设置”配置。".to_string());
    }
    if config.api_key.contains('\r') || config.api_key.contains('\n') {
        return Err("API Key 含有换行符，请重新填写。".to_string());
    }
    if config.model.trim().is_empty() {
        return Err("尚未填写模型名称，请点“设置”配置。".to_string());
    }
    let endpoint = config.endpoint()?;
    let body = build_body(config, input)?;
    let body_bytes = serde_json::to_vec(&body).map_err(|e| format!("构造请求失败：{e}"))?;
    let response = post_json(
        &endpoint,
        &config.api_key,
        &body_bytes,
        Duration::from_secs(config.timeout_secs),
    )?;
    parse_content(&response)
}

fn build_body(config: &Config, input: &Input) -> Result<Value, String> {
    let user_content = match input {
        Input::Text(text) => Value::String(text.clone()),
        Input::Png(png) => {
            if png.len() > 15 * 1024 * 1024 {
                return Err("截图太大，无法发送给模型。".to_string());
            }
            let b64 = base64::engine::general_purpose::STANDARD.encode(png);
            json!([
                {
                    "type": "image_url",
                    "image_url": {
                        "url": format!("data:image/png;base64,{b64}"),
                        "detail": "high"
                    }
                }
            ])
        }
    };
    let mut body = json!({
        "model": config.model.trim(),
        "messages": [
            {"role": "system", "content": DEFAULT_SYSTEM_PROMPT},
            {"role": "user", "content": user_content}
        ],
        "stream": false
    });
    if !config.reasoning_effort.trim().is_empty() {
        body["reasoning_effort"] = Value::String(config.reasoning_effort.trim().to_string());
    }
    Ok(body)
}

pub fn parse_content(body: &[u8]) -> Result<String, String> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| "模型接口返回的内容不是有效 JSON。".to_string())?;
    let content = value
        .get("choices")
        .and_then(|v| v.get(0))
        .and_then(|v| v.get("message"))
        .and_then(|v| v.get("content"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if content.is_empty() {
        return Err("模型没有返回文本内容，请重试。".to_string());
    }
    Ok(content.to_string())
}

fn post_json(
    endpoint: &str,
    api_key: &str,
    body: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let url = url::Url::parse(endpoint).map_err(|_| "模型接口地址格式无效。".to_string())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("模型接口只支持 http/https。".to_string());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "模型接口缺少主机名。".to_string())?
        .to_string();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "模型接口缺少端口。".to_string())?;
    let mut path = if url.path().is_empty() {
        "/".to_string()
    } else {
        url.path().to_string()
    };
    if let Some(q) = url.query() {
        path.push('?');
        path.push_str(q);
    }
    let secure = url.scheme() == "https";
    let loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]");
    let access_type = if loopback {
        WINHTTP_ACCESS_TYPE_NO_PROXY
    } else {
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
    };
    let timeout_ms = timeout.as_millis().clamp(1_000, 600_000) as i32;
    let connect_timeout = timeout_ms.min(15_000);

    unsafe {
        let session = WinHttpOpen(
            windows::core::w!("ScreenWord/1.0"),
            access_type,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err(winhttp_message(last_error_code()));
        }
        let session = Handle(session);
        let _ = WinHttpSetTimeouts(
            session.0,
            connect_timeout,
            connect_timeout,
            timeout_ms,
            timeout_ms,
        );

        let host_w = wide(&host);
        let connect = WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), port, 0);
        if connect.is_null() {
            return Err(winhttp_message(last_error_code()));
        }
        let connect = Handle(connect);

        let verb = wide("POST");
        let path_w = wide(&path);
        let flags = if secure { WINHTTP_FLAG_SECURE } else { Default::default() };
        let request = WinHttpOpenRequest(
            connect.0,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if request.is_null() {
            return Err(winhttp_message(last_error_code()));
        }
        let request = Handle(request);

        let headers = format!(
            "Content-Type: application/json; charset=utf-8\r\nAuthorization: Bearer {}\r\nAccept: application/json\r\n",
            api_key.trim()
        );
        let headers_w: Vec<u16> = headers.encode_utf16().collect();
        WinHttpSendRequest(
            request.0,
            Some(&headers_w),
            Some(body.as_ptr() as *const c_void),
            body.len() as u32,
            body.len() as u32,
            0,
        )
        .map_err(|e| winhttp_message(error_code(&e)))?;

        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|e| winhttp_message(error_code(&e)))?;

        let mut status = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(|e| winhttp_message(error_code(&e)))?;

        let mut response = Vec::new();
        loop {
            let mut available = 0u32;
            WinHttpQueryDataAvailable(request.0, &mut available)
                .map_err(|e| winhttp_message(error_code(&e)))?;
            if available == 0 {
                break;
            }
            let to_read = available.min(64 * 1024);
            let mut chunk = vec![0u8; to_read as usize];
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr() as *mut c_void,
                to_read,
                &mut read,
            )
            .map_err(|e| winhttp_message(error_code(&e)))?;
            if read == 0 {
                break;
            }
            response.extend_from_slice(&chunk[..read as usize]);
            if response.len() > MAX_RESPONSE_BYTES {
                return Err("模型接口返回内容过大。".to_string());
            }
        }

        if !(200..300).contains(&status) {
            return Err(http_status_message(status));
        }
        if response.is_empty() {
            return Err("模型接口返回了空响应。".to_string());
        }
        Ok(response)
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn error_code(err: &windows::core::Error) -> u32 {
    (err.code().0 as u32) & 0xffff
}

fn last_error_code() -> u32 {
    unsafe { GetLastError().0 }
}

fn winhttp_message(code: u32) -> String {
    match code {
        ERROR_WINHTTP_TIMEOUT => "模型接口超时，请稍后重试或调大“请求超时”。".to_string(),
        ERROR_WINHTTP_CANNOT_CONNECT | ERROR_WINHTTP_CONNECTION_ERROR => {
            "无法连接模型接口，请检查 Base URL 和本机 ACP 服务是否已启动。".to_string()
        }
        ERROR_WINHTTP_NAME_NOT_RESOLVED => "无法解析模型接口的主机名。".to_string(),
        ERROR_WINHTTP_SECURE_FAILURE => {
            "安全连接失败（证书或 TLS 错误），请检查 Base URL。".to_string()
        }
        12006 => "模型接口地址无效。".to_string(),
        _ => format!("网络请求失败（WinHTTP {code}）。"),
    }
}

fn http_status_message(status: u32) -> String {
    match status {
        401 | 403 => format!("API Key 无效或没有权限（HTTP {status}）。"),
        404 => format!("接口路径不存在（HTTP 404），请检查 Base URL 是否包含 /v1。"),
        429 => "接口请求过于频繁（HTTP 429），请稍后再试。".to_string(),
        500..=599 => format!("模型服务暂时不可用（HTTP {status}）。"),
        _ => format!("模型接口返回 HTTP {status}。"),
    }
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

// Keep the import used on all windows-rs versions where PWSTR is required by generated helpers.
#[allow(dead_code)]
fn _pwstr_type_anchor(_: PWSTR) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_response() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":" 你好 "}}]}"#.as_bytes();
        assert_eq!(parse_content(body).unwrap(), "你好");
    }

    #[test]
    fn rejects_missing_content() {
        let body = br#"{"choices":[{"message":{"content":null}}]}"#;
        assert!(parse_content(body).is_err());
        let body = br#"{"choices":[]}"#;
        assert!(parse_content(body).is_err());
    }

    #[test]
    fn text_request_has_expected_shape() {
        let cfg = Config {
            api_key: "sk-test".into(),
            ..Config::default()
        };
        let body = build_body(&cfg, &Input::Text("hello".into())).unwrap();
        assert_eq!(body["stream"], false);
        assert_eq!(body["reasoning_effort"], "medium");
        assert_eq!(body["messages"][1]["content"], "hello");
        assert_eq!(
            body["messages"][0]["content"].as_str().unwrap(),
            DEFAULT_SYSTEM_PROMPT
        );
    }

    #[test]
    fn image_request_uses_data_url() {
        let cfg = Config::default();
        let body = build_body(&cfg, &Input::Png(vec![137, 80, 78, 71])).unwrap();
        let url = body["messages"][1]["content"][0]["image_url"]["url"]
            .as_str()
            .unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
    }
}

