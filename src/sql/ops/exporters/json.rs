use std::path::Path;

use duckdb::types::Value;

use crate::{
    AppResult,
    sql::{
        db::{Database, Query},
        ops::{
            extensions::{self, Token},
            importers::Compression,
            reply::{Receiver, channel},
            util::utf8_path,
        },
        worker::submit,
    },
};

#[derive(Debug, Clone)]
pub struct Json {
    array: Option<Value>,
    date_format: Option<Value>,
    timestamp_format: Option<Value>,
    compression: Option<Value>,
}

impl Json {
    pub fn new(_token: Token<extensions::Json>) -> Self {
        Self {
            array: None,
            date_format: None,
            timestamp_format: None,
            compression: None,
        }
    }

    pub fn with_array(mut self, array: bool) -> Self {
        self.array = Some(Value::Boolean(array));
        self
    }

    pub fn with_date_format(mut self, date_format: impl Into<String>) -> Self {
        self.date_format = Some(Value::Text(date_format.into()));
        self
    }

    pub fn with_timestamp_format(mut self, timestamp_format: impl Into<String>) -> Self {
        self.timestamp_format = Some(Value::Text(timestamp_format.into()));
        self
    }

    pub fn with_compression(mut self, compression: Compression) -> Self {
        self.compression = Some(Value::Text(compression.as_sql().to_owned()));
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

        let mut sql = format!("COPY ({}) TO ? (FORMAT json", query.as_str());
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
            ("array", &self.array),
            ("dateformat", &self.date_format),
            ("timestampformat", &self.timestamp_format),
            ("compression", &self.compression),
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
        ops::{Next, extensions::IsInstalled},
    };

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
    }

    fn export(json: Json, sql: &str) -> AppResult<String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.json");
        json.export(&mut db(), &query(sql), &path)?;
        Ok(std::fs::read_to_string(&path).unwrap())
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

    fn token() -> Token<extensions::Json> {
        wait(&IsInstalled::new().run::<extensions::Json>())
            .unwrap()
            .expect("json is built in")
    }

    #[test]
    fn export_writes_newline_delimited_by_default() {
        assert_eq!(
            export(
                Json::new(token()),
                "SELECT * FROM (VALUES (1, 'x'), (2, NULL)) t(a, b)"
            )
            .unwrap(),
            "{\"a\":1,\"b\":\"x\"}\n{\"a\":2,\"b\":null}\n"
        );
    }

    #[test]
    fn export_writes_array() {
        assert_eq!(
            export(
                Json::new(token()).with_array(true),
                "SELECT * FROM (VALUES (1), (2)) t(a)"
            )
            .unwrap(),
            "[\n\t{\"a\":1},\n\t{\"a\":2}\n]\n"
        );
    }

    #[test]
    fn export_formats_dates_and_timestamps() {
        let json = Json::new(token())
            .with_date_format("%d/%m/%Y")
            .with_timestamp_format("%Y%m%d %H%M");
        assert_eq!(
            export(
                json,
                "SELECT DATE '2024-01-02' AS d, TIMESTAMP '2024-01-02 03:04:05' AS t"
            )
            .unwrap(),
            "{\"d\":\"02/01/2024\",\"t\":\"20240102 0304\"}\n"
        );
    }

    #[test]
    fn export_keeps_nested_values() {
        assert_eq!(
            export(Json::new(token()), "SELECT [1, 2] AS l, {'k': 'v'} AS s").unwrap(),
            "{\"l\":[1,2],\"s\":{\"k\":\"v\"}}\n"
        );
    }

    #[test]
    fn export_gzip_compressed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.json.gz");
        let mut db = db();
        Json::new(token())
            .with_compression(Compression::Gzip)
            .export(&mut db, &query("SELECT 'x' AS a"), &path)
            .unwrap();
        assert_eq!(&std::fs::read(&path).unwrap()[..2], &[0x1f, 0x8b]);
        assert_eq!(read(&db, "SELECT a FROM read_json(?)", &path), "x");
    }

    #[test]
    fn export_reads_back_with_read_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("round.json");
        let mut db = db();
        Json::new(token())
            .with_array(true)
            .export(
                &mut db,
                &query("SELECT * FROM (VALUES (1, 'a'), (2, 'b')) t(n, s)"),
                &path,
            )
            .unwrap();
        assert_eq!(
            read(
                &db,
                "SELECT string_agg(n || ':' || s, ',' ORDER BY n) FROM read_json(?)",
                &path
            ),
            "1:a,2:b"
        );
    }

    #[test]
    fn export_to_missing_directory_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            Json::new(token())
                .export(
                    &mut db(),
                    &query("SELECT 1 AS a"),
                    &dir.path().join("missing").join("out.json")
                )
                .is_err()
        );
    }

    #[test]
    fn run_exports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.json");
        wait(&Json::new(token()).run(query("SELECT 1 AS a"), &path)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":1}\n");
    }

    #[test]
    fn source_ending_in_a_line_comment_is_wrapped() {
        assert_eq!(
            export(
                Json::new(token()),
                "SELECT * FROM (VALUES (1, 'x')) t(a, b) -- one row"
            )
            .unwrap(),
            "{\"a\":1,\"b\":\"x\"}\n"
        );
    }
}
