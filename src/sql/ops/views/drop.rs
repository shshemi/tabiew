use crate::AppResult;
use crate::sql::{
    db::Database,
    ops::{
        reply::{Receiver, channel},
        util::quote_ident,
    },
    worker::submit,
};

#[derive(Debug, Clone)]
pub struct Drop {
    name: String,
    if_exists: bool,
}

impl Drop {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            if_exists: false,
        }
    }

    pub fn with_if_exists(mut self, if_exists: bool) -> Self {
        self.if_exists = if_exists;
        self
    }

    pub fn run(&self) -> Receiver<()> {
        let this = self.clone();
        let (send, recv) = channel();
        submit(move |db| send.send(this.drop(db)));
        recv
    }

    fn drop(&self, db: &mut Database) -> AppResult<()> {
        db.execute(&self.sql(), [])?;
        Ok(())
    }

    fn sql(&self) -> String {
        match self.if_exists {
            true => format!("DROP VIEW IF EXISTS {}", quote_ident(&self.name)),
            false => format!("DROP VIEW {}", quote_ident(&self.name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{
        db::{DatabaseConfig, ValueRef},
        ops::Next,
    };

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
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

    fn views(db: &Database) -> String {
        text(
            db,
            "SELECT count(*)::VARCHAR FROM information_schema.tables WHERE table_type = 'VIEW'",
        )
    }

    #[test]
    fn sql_without_options() {
        assert_eq!(Drop::new("v").sql(), "DROP VIEW \"v\"");
    }

    #[test]
    fn sql_with_if_exists() {
        assert_eq!(
            Drop::new("v").with_if_exists(true).sql(),
            "DROP VIEW IF EXISTS \"v\""
        );
    }

    #[test]
    fn drop_removes_the_view() {
        let mut db = db();
        db.execute("CREATE VIEW v AS SELECT 1", []).unwrap();
        Drop::new("v").drop(&mut db).unwrap();
        assert_eq!(views(&db), "0");
    }

    #[test]
    fn drop_keeps_the_source_table() {
        let mut db = db();
        db.execute_batch("CREATE TABLE t (a VARCHAR); INSERT INTO t VALUES ('x'); CREATE VIEW v AS SELECT a FROM t")
            .unwrap();
        Drop::new("v").drop(&mut db).unwrap();
        assert_eq!(text(&db, "SELECT a FROM t"), "x");
    }

    #[test]
    fn drop_missing_view_fails() {
        assert!(Drop::new("v").drop(&mut db()).is_err());
    }

    #[test]
    fn drop_missing_view_with_if_exists_succeeds() {
        Drop::new("v").with_if_exists(true).drop(&mut db()).unwrap();
    }

    #[test]
    fn drop_table_fails() {
        let mut db = db();
        db.execute("CREATE TABLE t (a INTEGER)", []).unwrap();
        assert!(Drop::new("t").drop(&mut db).is_err());
        assert_eq!(
            text(
                &db,
                "SELECT count(*)::VARCHAR FROM information_schema.tables WHERE table_name = 't'"
            ),
            "1"
        );
    }

    #[test]
    fn drop_quotes_names() {
        let mut db = db();
        db.execute("CREATE VIEW \"it's \"\"odd\"\"\" AS SELECT 1", [])
            .unwrap();
        Drop::new("it's \"odd\"").drop(&mut db).unwrap();
        assert_eq!(views(&db), "0");
    }

    #[test]
    fn run_drops_through_the_worker() {
        wait(
            &Drop::new("views_drop_run_through_worker")
                .with_if_exists(true)
                .run(),
        )
        .unwrap();
    }
}
