use std::path::Path;

use duckdb::types::Value;

use crate::{
    AppResult,
    sql::{
        db::{Database, Query},
        ops::{
            extensions::{self, Token},
            reply::{Receiver, channel},
            util::utf8_path,
        },
        worker::submit,
    },
};

#[derive(Debug, Clone)]
pub struct Excel {
    sheet: Option<Value>,
    header: Option<Value>,
    sheet_row_limit: Option<Value>,
}

impl Excel {
    pub fn new(_token: Token<extensions::Excel>) -> Self {
        Self {
            sheet: None,
            header: None,
            sheet_row_limit: None,
        }
    }

    pub fn with_sheet(mut self, sheet: impl Into<String>) -> Self {
        self.sheet = Some(Value::Text(sheet.into()));
        self
    }

    pub fn with_header(mut self, header: bool) -> Self {
        self.header = Some(Value::Boolean(header));
        self
    }

    pub fn with_sheet_row_limit(mut self, sheet_row_limit: i64) -> Self {
        self.sheet_row_limit = Some(Value::BigInt(sheet_row_limit));
        self
    }

    pub fn run(&self, query: Query, path: impl AsRef<Path>) -> Receiver<()> {
        let this = self.clone();
        let path = path.as_ref().to_path_buf();
        let (send, recv) = channel();
        submit(move |db| send.send(this.export(db, &query, &path)));
        recv
    }

    fn export(&self, db: &mut Database, query: &Query, path: &Path) -> AppResult<()> {
        let path = utf8_path(path)?;

        db.prepare("LOAD excel")?.execute([])?;

        let mut sql = format!("COPY ({}\n) TO ? (FORMAT xlsx", query.as_str());
        let mut params = vec![Value::Text(path.to_owned())];
        for (option, value) in self.options() {
            sql.push_str(", ");
            sql.push_str(option);
            sql.push_str(" ?");
            params.push(value);
        }
        sql.push(')');

        db.prepare(&sql)?
            .execute(duckdb::params_from_iter(params))?;
        Ok(())
    }

    fn options(&self) -> Vec<(&'static str, Value)> {
        [
            ("sheet", &self.sheet),
            ("header", &self.header),
            ("sheet_row_limit", &self.sheet_row_limit),
        ]
        .into_iter()
        .filter_map(|(option, value)| Some((option, value.clone()?)))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{
        db::{DatabaseConfig, ValueRef},
        ops::{
            Next,
            extensions::{Install, IsInstalled},
        },
    };

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
    }

    fn read(db: &Database, sql: &str, path: &Path) -> String {
        let mut stmt = db.prepare(sql).unwrap();
        let mut rows = stmt.query([path.to_str().unwrap()]).unwrap();
        let row = rows.next().unwrap().expect("query returned no rows");
        match row.get_ref(0).unwrap() {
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

    fn token() -> Token<extensions::Excel> {
        if let Some(token) = wait(&IsInstalled::new().run::<extensions::Excel>()).unwrap() {
            return token;
        }
        wait(&Install::new().run::<extensions::Excel>()).unwrap();
        wait(&IsInstalled::new().run::<extensions::Excel>())
            .unwrap()
            .expect("excel should be installed now")
    }

    #[test]
    #[ignore = "needs the excel extension, which may be downloaded"]
    fn export_reads_back_with_read_xlsx() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.xlsx");
        let mut db = db();
        Excel::new(token())
            .with_header(true)
            .export(
                &mut db,
                &query("SELECT * FROM (VALUES (1, 'a'), (2, 'b')) t(n, s)"),
                &path,
            )
            .unwrap();
        assert_eq!(
            read(
                &db,
                "SELECT string_agg(n || ':' || s, ',' ORDER BY n) FROM read_xlsx(?)",
                &path
            ),
            "1.0:a,2.0:b"
        );
    }

    #[test]
    #[ignore = "needs the excel extension, which may be downloaded"]
    fn export_names_the_sheet() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.xlsx");
        let mut db = db();
        Excel::new(token())
            .with_sheet("data")
            .with_header(true)
            .export(&mut db, &query("SELECT 'x' AS a"), &path)
            .unwrap();
        let mut stmt = db
            .prepare("SELECT a FROM read_xlsx(?, sheet = 'data')")
            .unwrap();
        let mut rows = stmt.query([path.to_str().unwrap()]).unwrap();
        let row = rows.next().unwrap().unwrap();
        assert!(matches!(row.get_ref(0).unwrap(), ValueRef::Text(b"x")));
    }

    #[test]
    #[ignore = "needs the excel extension, which may be downloaded"]
    fn export_writes_no_header_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.xlsx");
        let mut db = db();
        Excel::new(token())
            .export(&mut db, &query("SELECT 'x' AS a"), &path)
            .unwrap();
        assert_eq!(
            read(&db, "SELECT A1 FROM read_xlsx(?, header = false)", &path),
            "x"
        );
    }

    #[test]
    #[ignore = "needs the excel extension, which may be downloaded"]
    fn export_over_sheet_row_limit_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            Excel::new(token())
                .with_sheet_row_limit(1)
                .export(
                    &mut db(),
                    &query("SELECT * FROM range(5)"),
                    &dir.path().join("out.xlsx")
                )
                .is_err()
        );
    }

    #[test]
    #[ignore = "needs the excel extension, which may be downloaded"]
    fn run_exports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.xlsx");
        wait(&Excel::new(token()).run(query("SELECT 'x' AS a"), &path)).unwrap();
        assert!(path.exists());
    }

    #[test]
    #[ignore = "needs the excel extension, which may be downloaded"]
    fn source_ending_in_a_line_comment_is_wrapped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.xlsx");
        let mut db = db();
        Excel::new(token())
            .with_header(true)
            .export(
                &mut db,
                &query("SELECT * FROM (VALUES (1, 'a')) t(n, s) -- one row"),
                &path,
            )
            .unwrap();
        assert_eq!(
            read(&db, "SELECT count(*)::VARCHAR FROM read_xlsx(?)", &path),
            "1"
        );
    }
}
