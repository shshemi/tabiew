use crate::AppResult;
use crate::sql::{
    db::{Database, Query},
    ops::{
        reply::{Receiver, channel},
        util::quote_ident,
    },
    worker::submit,
};

#[derive(Debug, Clone)]
pub struct Create {
    name: String,
    query: Query,
    or_replace: bool,
}

impl Create {
    pub fn new(name: impl Into<String>, query: Query) -> Self {
        Self {
            name: name.into(),
            query,
            or_replace: false,
        }
    }

    pub fn with_or_replace(mut self, or_replace: bool) -> Self {
        self.or_replace = or_replace;
        self
    }

    pub fn run(&self) -> Receiver<()> {
        let this = self.clone();
        let (send, recv) = channel();
        submit(move |db| send.send(this.create(db)));
        recv
    }

    fn create(&self, db: &mut Database) -> AppResult<()> {
        db.execute(&self.sql(), [])?;
        Ok(())
    }

    fn sql(&self) -> String {
        match self.or_replace {
            true => format!(
                "CREATE OR REPLACE VIEW {} AS {}",
                quote_ident(&self.name),
                self.query.as_str()
            ),
            false => format!(
                "CREATE VIEW {} AS {}",
                quote_ident(&self.name),
                self.query.as_str()
            ),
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

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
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
    fn sql_without_options() {
        assert_eq!(
            Create::new("v", query("SELECT 1 AS a")).sql(),
            "CREATE VIEW \"v\" AS SELECT 1 AS a"
        );
    }

    #[test]
    fn sql_with_or_replace() {
        assert_eq!(
            Create::new("v", query("SELECT 1 AS a"))
                .with_or_replace(true)
                .sql(),
            "CREATE OR REPLACE VIEW \"v\" AS SELECT 1 AS a"
        );
    }

    #[test]
    fn create_makes_a_view() {
        let mut db = db();
        Create::new("v", query("SELECT 'x' AS a"))
            .create(&mut db)
            .unwrap();
        assert_eq!(text(&db, "SELECT a FROM v"), "x");
        assert_eq!(
            text(
                &db,
                "SELECT table_type FROM information_schema.tables WHERE table_name = 'v'"
            ),
            "VIEW"
        );
    }

    #[test]
    fn create_view_follows_its_source() {
        let mut db = db();
        db.execute_batch("CREATE TABLE t (a VARCHAR); INSERT INTO t VALUES ('x')")
            .unwrap();
        Create::new("v", query("SELECT a FROM t"))
            .create(&mut db)
            .unwrap();
        db.execute("UPDATE t SET a = 'y'", []).unwrap();
        assert_eq!(text(&db, "SELECT a FROM v"), "y");
    }

    #[test]
    fn create_existing_name_fails() {
        let mut db = db();
        let create = Create::new("v", query("SELECT 'x' AS a"));
        create.create(&mut db).unwrap();
        assert!(create.create(&mut db).is_err());
    }

    #[test]
    fn create_with_or_replace_replaces_existing_view() {
        let mut db = db();
        Create::new("v", query("SELECT 'x' AS a"))
            .create(&mut db)
            .unwrap();
        Create::new("v", query("SELECT 'y' AS a"))
            .with_or_replace(true)
            .create(&mut db)
            .unwrap();
        assert_eq!(text(&db, "SELECT a FROM v"), "y");
    }

    #[test]
    fn create_quotes_names() {
        let mut db = db();
        Create::new("it's \"odd\"", query("SELECT 'x' AS a"))
            .create(&mut db)
            .unwrap();
        assert_eq!(text(&db, "SELECT a FROM \"it's \"\"odd\"\"\""), "x");
    }

    #[test]
    fn create_with_missing_table_fails() {
        let mut db = db();
        assert!(
            Create::new("v", query("SELECT * FROM missing"))
                .create(&mut db)
                .is_err()
        );
    }

    #[test]
    fn run_creates_through_the_worker() {
        wait(&Create::new("views_create_run_through_worker", query("SELECT 1")).run()).unwrap();
    }
}
