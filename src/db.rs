use crate::util::{format_local_time, now_unix};
use rusqlite::{params, Connection};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: i64,
    pub source: String,
    pub translation: String,
    pub created_at: i64,
    pub time_text: String,
    pub screenshot_path: Option<String>,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| format!("打开历史数据库失败：{e}"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS history (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               source TEXT NOT NULL,
               translation TEXT NOT NULL,
               created_at INTEGER NOT NULL,
               screenshot_path TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_history_created
               ON history(created_at DESC, id DESC);",
        )
        .map_err(|e| format!("初始化历史数据库失败：{e}"))?;
        let has_screenshot_col: bool = {
            let mut stmt = conn
                .prepare("PRAGMA table_info(history)")
                .map_err(|e| format!("检查历史表结构失败：{e}"))?;
            let cols = stmt
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(|e| format!("读取历史表结构失败：{e}"))?;
            let found = cols.filter_map(Result::ok).any(|name| name == "screenshot_path");
            found
        };
        if !has_screenshot_col {
            conn.execute("ALTER TABLE history ADD COLUMN screenshot_path TEXT", [])
                .map_err(|e| format!("迁移历史数据库失败：{e}"))?;
        }
        conn.execute_batch("PRAGMA user_version=2;")
            .map_err(|e| format!("更新历史数据库版本失败：{e}"))?;
        Ok(Self { conn })
    }

    pub fn add(&self, source: &str, translation: &str) -> Result<Entry, String> {
        self.add_with_screenshot(source, translation, None)
    }

    pub fn add_with_screenshot(
        &self,
        source: &str,
        translation: &str,
        screenshot_path: Option<&str>,
    ) -> Result<Entry, String> {
        let created_at = now_unix();
        let shot = screenshot_path.map(str::trim).filter(|s| !s.is_empty());
        self.conn
            .execute(
                "INSERT INTO history(source, translation, created_at, screenshot_path) VALUES (?1, ?2, ?3, ?4)",
                params![source, translation, created_at, shot],
            )
            .map_err(|e| format!("写入历史记录失败：{e}"))?;
        Ok(Entry {
            id: self.conn.last_insert_rowid(),
            source: source.to_string(),
            translation: translation.to_string(),
            created_at,
            time_text: format_local_time(created_at),
            screenshot_path: shot.map(str::to_owned),
        })
    }

    pub fn list(&self, query: &str, limit: usize) -> Result<Vec<Entry>, String> {
        let q = query.trim();
        let mut out = Vec::new();
        if q.is_empty() {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, source, translation, created_at, screenshot_path
                     FROM history ORDER BY created_at DESC, id DESC LIMIT ?1",
                )
                .map_err(|e| format!("读取历史失败：{e}"))?;
            let rows = stmt
                .query_map(params![limit as i64], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                })
                .map_err(|e| format!("读取历史失败：{e}"))?;
            for row in rows {
                let (id, source, translation, created_at, screenshot_path) =
                    row.map_err(|e| format!("读取历史失败：{e}"))?;
                out.push(Entry {
                    id,
                    source,
                    translation,
                    created_at,
                    time_text: format_local_time(created_at),
                    screenshot_path,
                });
            }
        } else {
            let pattern = format!("%{q}%");
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, source, translation, created_at, screenshot_path
                     FROM history
                     WHERE source LIKE ?1 OR translation LIKE ?1
                     ORDER BY created_at DESC, id DESC LIMIT ?2",
                )
                .map_err(|e| format!("读取历史失败：{e}"))?;
            let rows = stmt
                .query_map(params![pattern, limit as i64], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                })
                .map_err(|e| format!("读取历史失败：{e}"))?;
            for row in rows {
                let (id, source, translation, created_at, screenshot_path) =
                    row.map_err(|e| format!("读取历史失败：{e}"))?;
                out.push(Entry {
                    id,
                    source,
                    translation,
                    created_at,
                    time_text: format_local_time(created_at),
                    screenshot_path,
                });
            }
        }
        Ok(out)
    }

    pub fn count(&self) -> Result<i64, String> {
        self.conn
            .query_row("SELECT COUNT(*) FROM history", [], |row| row.get(0))
            .map_err(|e| format!("读取历史数量失败：{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_list_search_and_persist() {
        let dir = std::env::temp_dir().join(format!(
            "screenword-db-test-{}-{}",
            std::process::id(),
            crate::util::now_unix()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        {
            let store = Store::open(&path).unwrap();
            store.add("Ancient relic", "古代遗物").unwrap();
            store.add("Golden Savanna", "金色草原").unwrap();
            let all = store.list("", 100).unwrap();
            assert_eq!(all.len(), 2);
            assert_eq!(all[0].source, "Golden Savanna");
            let found = store.list("relic", 100).unwrap();
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].translation, "古代遗物");
            assert_eq!(store.count().unwrap(), 2);
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.count().unwrap(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_v1_database_and_persists_screenshot_path() {
        let dir = std::env::temp_dir().join(format!(
            "screenword-db-mig-{}-{}",
            std::process::id(),
            crate::util::now_unix()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("v1.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE history (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   source TEXT NOT NULL,
                   translation TEXT NOT NULL,
                   created_at INTEGER NOT NULL
                 );
                 INSERT INTO history(source, translation, created_at) VALUES ('old', '旧记录', 100);
                 PRAGMA user_version=1;",
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        store
            .add_with_screenshot("new", "新记录", Some("screenshots/20261206-142000-0001.png"))
            .unwrap();
        let all = store.list("", 10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(
            all[0].screenshot_path.as_deref(),
            Some("screenshots/20261206-142000-0001.png")
        );
        assert_eq!(all[1].source, "old");
        assert_eq!(all[1].screenshot_path, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
