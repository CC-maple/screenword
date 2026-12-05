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
               created_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_history_created
               ON history(created_at DESC, id DESC);
             PRAGMA user_version=1;",
        )
        .map_err(|e| format!("初始化历史数据库失败：{e}"))?;
        Ok(Self { conn })
    }

    pub fn add(&self, source: &str, translation: &str) -> Result<Entry, String> {
        let created_at = now_unix();
        self.conn
            .execute(
                "INSERT INTO history(source, translation, created_at) VALUES (?1, ?2, ?3)",
                params![source, translation, created_at],
            )
            .map_err(|e| format!("写入历史记录失败：{e}"))?;
        Ok(Entry {
            id: self.conn.last_insert_rowid(),
            source: source.to_string(),
            translation: translation.to_string(),
            created_at,
            time_text: format_local_time(created_at),
        })
    }

    pub fn list(&self, query: &str, limit: usize) -> Result<Vec<Entry>, String> {
        let q = query.trim();
        let mut out = Vec::new();
        if q.is_empty() {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, source, translation, created_at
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
                    ))
                })
                .map_err(|e| format!("读取历史失败：{e}"))?;
            for row in rows {
                let (id, source, translation, created_at) =
                    row.map_err(|e| format!("读取历史失败：{e}"))?;
                out.push(Entry {
                    id,
                    source,
                    translation,
                    created_at,
                    time_text: format_local_time(created_at),
                });
            }
        } else {
            let pattern = format!("%{q}%");
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, source, translation, created_at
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
                    ))
                })
                .map_err(|e| format!("读取历史失败：{e}"))?;
            for row in rows {
                let (id, source, translation, created_at) =
                    row.map_err(|e| format!("读取历史失败：{e}"))?;
                out.push(Entry {
                    id,
                    source,
                    translation,
                    created_at,
                    time_text: format_local_time(created_at),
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
}
