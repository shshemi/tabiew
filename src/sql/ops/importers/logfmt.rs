use std::path::Path;

use crate::{
    AppResult,
    sql::{
        db::Database,
        ops::{
            reply::{Receiver, channel},
            util::{quote_ident, table_name, utf8_path},
        },
        worker::submit,
    },
};

#[derive(Debug, Clone, Default)]
pub struct Logfmt {}

impl Logfmt {
    pub fn new() -> Self {
        Self {}
    }

    pub fn run(&self, path: impl AsRef<Path>) -> Receiver<()> {
        let this = self.clone();
        let path = path.as_ref().to_path_buf();
        let (send, recv) = channel();
        submit(move |db| send.send(this.import(db, &path)));
        recv
    }

    fn import(&self, db: &mut Database, path: &Path) -> AppResult<()> {
        let name = table_name(path)?;
        let path = utf8_path(path)?;
        db.prepare(&format!(
            "CREATE TABLE {} AS SELECT * FROM read_logfmt(?)",
            quote_ident(&name)
        ))?
        .execute([path])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::sql::{
        db::{DatabaseConfig, ValueRef},
        ops::Next,
    };

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn write(dir: &Path, name: &str, contents: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        path
    }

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

    fn wait<T>(recv: &Receiver<T>) -> AppResult<T> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match recv.recv() {
                Next::Value(value) => return value,
                Next::Done => panic!("sender dropped without sending a value"),
                Next::Empty if Instant::now() > deadline => panic!("timed out waiting for a value"),
                Next::Empty => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    #[test]
    fn import_creates_a_table_named_after_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "app.log", "level=info msg=a\nlevel=error\n");
        let mut db = db();
        Logfmt::new().import(&mut db, &path).unwrap();
        assert_eq!(
            text(
                &db,
                "SELECT string_agg(level || ':' || coalesce(msg, 'NULL'), ',' ORDER BY level) FROM app"
            ),
            "error:NULL,info:a"
        );
    }

    #[test]
    fn import_missing_file_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            Logfmt::new()
                .import(&mut db(), &dir.path().join("missing.log"))
                .is_err()
        );
    }

    #[test]
    fn import_quotes_names_and_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "it's \"odd\".log", "a=1\n");
        let mut db = db();
        Logfmt::new().import(&mut db, &path).unwrap();
        assert_eq!(text(&db, "SELECT a FROM \"it's \"\"odd\"\"\""), "1");
    }

    #[test]
    fn run_imports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "logfmt_run_through_worker.log", "a=1\n");
        wait(&Logfmt::new().run(&path)).unwrap();
    }
}
