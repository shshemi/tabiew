use std::path::Path;

use crate::{
    AppResult,
    sql::{
        db::{Database, ValueRef},
        ops::{
            reply::{Receiver, channel},
            util::{quote_ident, table_name, utf8_path},
        },
        worker::submit,
    },
};

#[derive(Debug, Clone, Default)]
pub struct Html {}

impl Html {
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
        let stem = table_name(path)?;
        let path = utf8_path(path)?;
        let count = {
            let mut stmt = db.prepare("SELECT count(*) FROM html_tables(?)")?;
            let mut rows = stmt.query([path])?;
            let row = rows
                .next()?
                .ok_or_else(|| anyhow::anyhow!("table count query returned no rows"))?;
            match row.get_ref(0)? {
                ValueRef::BigInt(count) => count,
                other => return Err(anyhow::anyhow!("unexpected table count: {other:?}")),
            }
        };
        db.execute("BEGIN TRANSACTION", [])?;
        match self.create(db, path, &stem, count) {
            Ok(()) => {
                db.execute("COMMIT", [])?;
                Ok(())
            }
            Err(err) => {
                db.execute("ROLLBACK", [])?;
                Err(err)
            }
        }
    }

    fn create(&self, db: &Database, path: &str, stem: &str, count: i64) -> AppResult<()> {
        for idx in 1..=count {
            let name = if count == 1 {
                stem.to_owned()
            } else {
                format!("{stem}_{idx}")
            };
            db.prepare(&format!(
                "CREATE TABLE {} AS SELECT * FROM read_html(?, table_index := ?)",
                quote_ident(&name)
            ))?
            .execute(duckdb::params![path, idx])?;
        }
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
    use crate::sql::{db::DatabaseConfig, ops::Next};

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
    fn single_table_is_named_after_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "fruits.html", ONE);
        let mut db = db();
        Html::new().import(&mut db, &path).unwrap();
        assert_eq!(
            text(
                &db,
                "SELECT string_agg(name || ':' || color, ',' ORDER BY name) FROM fruits"
            ),
            "apple:red,kiwi:green"
        );
    }

    #[test]
    fn several_tables_are_numbered() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "doc.html", TWO);
        let mut db = db();
        Html::new().import(&mut db, &path).unwrap();
        assert_eq!(text(&db, "SELECT a FROM doc_1"), "1");
        assert_eq!(text(&db, "SELECT b FROM doc_2"), "2");
    }

    #[test]
    fn files_without_tables_create_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "prose.html", NONE);
        let mut db = db();
        Html::new().import(&mut db, &path).unwrap();
        assert_eq!(
            text(&db, "SELECT count(*)::VARCHAR FROM duckdb_tables()"),
            "0"
        );
    }

    #[test]
    fn failures_roll_back_every_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "doc.html", TWO);
        let mut db = db();
        db.execute("CREATE TABLE doc_2 (x INTEGER)", []).unwrap();
        assert!(Html::new().import(&mut db, &path).is_err());
        assert_eq!(
            text(&db, "SELECT count(*)::VARCHAR FROM duckdb_tables()"),
            "1"
        );
    }

    #[test]
    fn missing_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            Html::new()
                .import(&mut db(), &dir.path().join("missing.html"))
                .is_err()
        );
    }

    #[test]
    fn run_imports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "RUNHtml.html", ONE);
        wait(&Html::new().run(&path)).unwrap();
    }

    const ONE: &str = "<table><thead><tr><th>name</th><th>color</th></tr></thead><tr><td>apple</td><td>red</td></tr><tr><td>kiwi</td><td>green</td></tr></table>";
    const TWO: &str = "<table><thead><tr><th>a</th></tr></thead><tr><td>1</td></tr></table><table><thead><tr><th>b</th></tr></thead><tr><td>2</td></tr></table>";
    const NONE: &str = "<h1>Title</h1><p>Just text.</p>";
}
