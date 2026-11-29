use anyhow::anyhow;

use crate::AppResult;
use crate::sql::{
    db::{Database, ValueRef},
    ops::{
        reply::{Receiver, channel},
        util::quote_ident,
    },
    worker::submit,
};

#[derive(Debug, Clone)]
pub struct DropTableOrView {
    name: String,
    if_exists: bool,
}

impl DropTableOrView {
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
        match (self.kind(db)?, self.if_exists) {
            (Some(kind), _) => {
                db.execute(&self.sql(kind), [])?;
                Ok(())
            }
            (None, true) => Ok(()),
            (None, false) => Err(anyhow!("table or view {} does not exist", self.name)),
        }
    }

    fn kind(&self, db: &Database) -> AppResult<Option<Kind>> {
        let mut stmt = db.prepare(
            "SELECT 'table' FROM duckdb_tables() \
             WHERE database_name = current_database() AND schema_name = current_schema() \
             AND lower(table_name) = lower(?) \
             UNION ALL \
             SELECT 'view' FROM duckdb_views() \
             WHERE database_name = current_database() AND schema_name = current_schema() \
             AND lower(view_name) = lower(?)",
        )?;
        let mut rows = stmt.query([&self.name, &self.name])?;
        match rows.next()? {
            Some(row) => match row.get_ref(0)? {
                ValueRef::Text(b"table") => Ok(Some(Kind::Table)),
                ValueRef::Text(b"view") => Ok(Some(Kind::View)),
                other => Err(anyhow!("unexpected object kind {other:?}")),
            },
            None => Ok(None),
        }
    }

    fn sql(&self, kind: Kind) -> String {
        match kind {
            Kind::Table => format!("DROP TABLE {}", quote_ident(&self.name)),
            Kind::View => format!("DROP VIEW {}", quote_ident(&self.name)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Table,
    View,
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{db::DatabaseConfig, ops::Next};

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

    fn objects(db: &Database) -> String {
        text(
            db,
            "SELECT count(*)::VARCHAR FROM information_schema.tables WHERE table_schema = 'main'",
        )
    }

    #[test]
    fn sql_matches_kind() {
        assert_eq!(
            DropTableOrView::new("t").sql(Kind::Table),
            "DROP TABLE \"t\""
        );
        assert_eq!(DropTableOrView::new("v").sql(Kind::View), "DROP VIEW \"v\"");
    }

    #[test]
    fn kind_detects_tables_and_views() {
        let db = db();
        db.execute_batch("CREATE TABLE t (a INTEGER); CREATE VIEW v AS SELECT 1")
            .unwrap();
        assert_eq!(
            DropTableOrView::new("t").kind(&db).unwrap(),
            Some(Kind::Table)
        );
        assert_eq!(
            DropTableOrView::new("v").kind(&db).unwrap(),
            Some(Kind::View)
        );
        assert_eq!(DropTableOrView::new("missing").kind(&db).unwrap(), None);
    }

    #[test]
    fn drop_removes_a_view() {
        let mut db = db();
        db.execute("CREATE VIEW v AS SELECT 1", []).unwrap();
        DropTableOrView::new("v").drop(&mut db).unwrap();
        assert_eq!(objects(&db), "0");
    }

    #[test]
    fn drop_removes_a_table() {
        let mut db = db();
        db.execute("CREATE TABLE t (a INTEGER)", []).unwrap();
        DropTableOrView::new("t").drop(&mut db).unwrap();
        assert_eq!(objects(&db), "0");
    }

    #[test]
    fn drop_view_keeps_the_source_table() {
        let mut db = db();
        db.execute_batch(
            "CREATE TABLE t (a VARCHAR); INSERT INTO t VALUES ('x'); CREATE VIEW v AS SELECT a FROM t",
        )
        .unwrap();
        DropTableOrView::new("v").drop(&mut db).unwrap();
        assert_eq!(text(&db, "SELECT a FROM t"), "x");
    }

    #[test]
    fn drop_matches_names_case_insensitively() {
        let mut db = db();
        db.execute("CREATE TABLE \"Sales\" (a INTEGER)", [])
            .unwrap();
        DropTableOrView::new("sales").drop(&mut db).unwrap();
        assert_eq!(objects(&db), "0");
    }

    #[test]
    fn drop_missing_fails() {
        let err = DropTableOrView::new("missing").drop(&mut db()).unwrap_err();
        assert!(err.to_string().contains("does not exist"), "{err}");
    }

    #[test]
    fn drop_missing_with_if_exists_succeeds() {
        DropTableOrView::new("missing")
            .with_if_exists(true)
            .drop(&mut db())
            .unwrap();
    }

    #[test]
    fn drop_ignores_tables_in_attached_databases() {
        let mut db = db();
        db.execute_batch("ATTACH ':memory:' AS other; CREATE TABLE other.t (a INTEGER)")
            .unwrap();
        assert!(DropTableOrView::new("t").drop(&mut db).is_err());
        assert_eq!(
            text(
                &db,
                "SELECT count(*)::VARCHAR FROM duckdb_tables() WHERE database_name = 'other'"
            ),
            "1"
        );
    }

    #[test]
    fn drop_quotes_names() {
        let mut db = db();
        db.execute_batch(
            "CREATE TABLE \"it's \"\"odd\"\"\" (a INTEGER); CREATE VIEW \"a \"\"v\"\"\" AS SELECT 1",
        )
        .unwrap();
        DropTableOrView::new("it's \"odd\"").drop(&mut db).unwrap();
        DropTableOrView::new("a \"v\"").drop(&mut db).unwrap();
        assert_eq!(objects(&db), "0");
    }

    #[test]
    fn run_drops_through_the_worker() {
        wait(
            &DropTableOrView::new("drop_run_through_worker")
                .with_if_exists(true)
                .run(),
        )
        .unwrap();
    }
}
