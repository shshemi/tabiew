use std::path::PathBuf;

use anyhow::anyhow;
use duckdb::Connection;

use crate::{
    AppResult,
    sql::db::{Database, functions},
};

#[derive(Debug, Clone, Default)]
pub struct DatabaseConfig {
    autoinstall: bool,
    memory_limit: Option<u64>,
    temp_directory: Option<PathBuf>,
}

impl DatabaseConfig {
    pub fn with_autoinstall(mut self, autoinstall: bool) -> Self {
        self.autoinstall = autoinstall;
        self
    }

    pub fn with_memory_limit(mut self, bytes: u64) -> Self {
        self.memory_limit = Some(bytes);
        self
    }

    pub fn with_temp_directory(mut self, path: impl Into<PathBuf>) -> Self {
        self.temp_directory = Some(path.into());
        self
    }

    pub fn open_in_memory(self) -> AppResult<Database> {
        let conn = Connection::open_in_memory_with_flags(self.to_duckdb()?)?;
        functions::register(&conn)?;
        Ok(Database { conn })
    }

    fn to_duckdb(&self) -> AppResult<duckdb::Config> {
        let mut config = duckdb::Config::default()
            .with("autoinstall_known_extensions", self.autoinstall.to_string())?;
        if let Some(bytes) = self.memory_limit {
            config = config.with("memory_limit", format!("{bytes}B"))?;
        }
        if let Some(path) = &self.temp_directory {
            let path = path
                .to_str()
                .ok_or_else(|| anyhow!("non UTF-8 path: {}", path.display()))?;
            config = config.with("temp_directory", path)?;
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::db::ValueRef;

    fn text(db: &Database, sql: &str) -> String {
        let mut stmt = db.prepare(sql).unwrap();
        let mut rows = stmt.query([]).unwrap();
        let row = rows.next().unwrap().expect("query returned no rows");
        match row.get_ref(0).unwrap() {
            ValueRef::Null => "NULL".to_owned(),
            ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn memory_limit_is_applied() {
        let db = DatabaseConfig::default()
            .with_memory_limit(256 * 1024 * 1024)
            .open_in_memory()
            .unwrap();
        assert_eq!(
            text(&db, "SELECT current_setting('memory_limit')"),
            "256.0 MiB"
        );
    }

    #[test]
    fn temp_directory_is_applied() {
        let dir = tempfile::tempdir().unwrap();
        let db = DatabaseConfig::default()
            .with_temp_directory(dir.path())
            .open_in_memory()
            .unwrap();
        assert_eq!(
            text(&db, "SELECT current_setting('temp_directory')"),
            dir.path().to_str().unwrap()
        );
    }

    #[test]
    fn tables_larger_than_memory_limit_spill_to_temp_directory() {
        let dir = tempfile::tempdir().unwrap();
        let spill = dir.path().join("spill");
        let db = DatabaseConfig::default()
            .with_memory_limit(32 * 1024 * 1024)
            .with_temp_directory(&spill)
            .open_in_memory()
            .unwrap();
        db.execute(
            "CREATE TABLE t AS SELECT i, md5(i::VARCHAR) AS s FROM range(2000000) r(i)",
            [],
        )
        .unwrap();
        assert_eq!(text(&db, "SELECT count(*)::VARCHAR FROM t"), "2000000");
        assert!(std::fs::read_dir(&spill).unwrap().next().is_some());
    }

    #[test]
    fn defaults_keep_duckdb_settings() {
        let db = DatabaseConfig::default().open_in_memory().unwrap();
        assert_eq!(
            text(&db, "SELECT current_setting('temp_directory')"),
            ".tmp"
        );
    }
}
