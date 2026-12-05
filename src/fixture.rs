use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Debug, Deserialize)]
pub struct Fixture {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub translation: String,
    #[serde(default)]
    pub error: Option<String>,
}

impl Fixture {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("读取样例失败 {}：{e}", path.display()))?;
        let mut fixture: Fixture =
            serde_json::from_str(&text).map_err(|e| format!("解析样例 JSON 失败：{e}"))?;
        if fixture.error.is_none() && fixture.translation.is_empty() {
            return Err("样例缺少 translation 或 error 字段。".to_string());
        }
        if fixture.status.is_empty() {
            fixture.status = if fixture.error.is_some() {
                "查词失败".to_string()
            } else {
                "查词完成，已保存到历史。".to_string()
            };
        }
        Ok(fixture)
    }

    pub fn display_translation(&self) -> &str {
        self.error.as_deref().unwrap_or(&self.translation)
    }
}
