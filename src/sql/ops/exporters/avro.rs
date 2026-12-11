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
pub struct Avro {
    codec: Option<Value>,
    root_name: Option<Value>,
}

impl Avro {
    pub fn new(_token: Token<extensions::Avro>) -> Self {
        Self {
            codec: None,
            root_name: None,
        }
    }

    pub fn with_codec(mut self, codec: AvroCodec) -> Self {
        self.codec = Some(Value::Text(codec.as_sql().to_owned()));
        self
    }

    pub fn with_root_name(mut self, root_name: impl Into<String>) -> Self {
        self.root_name = Some(Value::Text(root_name.into()));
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

        db.prepare("LOAD avro")?.execute([])?;

        let mut sql = format!("COPY ({}\n) TO ? (FORMAT avro", query.as_str());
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
        [("codec", &self.codec), ("root_name", &self.root_name)]
            .into_iter()
            .filter_map(|(option, value)| Some((option, value.clone()?)))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvroCodec {
    Null,
    Deflate,
    Snappy,
}

impl AvroCodec {
    pub fn as_sql(&self) -> &'static str {
        match self {
            AvroCodec::Null => "null",
            AvroCodec::Deflate => "deflate",
            AvroCodec::Snappy => "snappy",
        }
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

    fn token() -> Token<extensions::Avro> {
        if let Some(token) = wait(&IsInstalled::new().run::<extensions::Avro>()).unwrap() {
            return token;
        }
        wait(&Install::new().run::<extensions::Avro>()).unwrap();
        wait(&IsInstalled::new().run::<extensions::Avro>())
            .unwrap()
            .expect("avro should be installed now")
    }

    #[test]
    fn codec_as_sql() {
        assert_eq!(AvroCodec::Null.as_sql(), "null");
        assert_eq!(AvroCodec::Deflate.as_sql(), "deflate");
        assert_eq!(AvroCodec::Snappy.as_sql(), "snappy");
    }

    #[test]
    #[ignore = "needs the avro extension, which may be downloaded"]
    fn export_reads_back_with_read_avro() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.avro");
        let mut db = db();
        Avro::new(token())
            .export(
                &mut db,
                &query("SELECT * FROM (VALUES (1, 'a'), (2, NULL)) t(n, s)"),
                &path,
            )
            .unwrap();
        assert_eq!(
            read(
                &db,
                "SELECT string_agg(n || ':' || coalesce(s, 'NULL'), ',' ORDER BY n) FROM read_avro(?)",
                &path
            ),
            "1:a,2:NULL"
        );
    }

    #[test]
    #[ignore = "needs the avro extension, which may be downloaded"]
    fn export_applies_codec_and_root_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.avro");
        let mut db = db();
        Avro::new(token())
            .with_codec(AvroCodec::Deflate)
            .with_root_name("record")
            .export(&mut db, &query("SELECT 'x' AS a"), &path)
            .unwrap();
        let header = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
        assert!(header.contains("deflate"), "{header}");
        assert!(header.contains("\"name\":\"record\""), "{header}");
        assert_eq!(read(&db, "SELECT a FROM read_avro(?)", &path), "x");
    }

    #[test]
    #[ignore = "needs the avro extension, which may be downloaded"]
    fn run_exports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.avro");
        wait(&Avro::new(token()).run(query("SELECT 'x' AS a"), &path)).unwrap();
        assert!(path.exists());
    }

    #[test]
    #[ignore = "needs the avro extension, which may be downloaded"]
    fn source_ending_in_a_line_comment_is_wrapped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.avro");
        let mut db = db();
        Avro::new(token())
            .export(
                &mut db,
                &query("SELECT * FROM (VALUES (1, 'a')) t(n, s) -- one row"),
                &path,
            )
            .unwrap();
        assert_eq!(
            read(&db, "SELECT count(*)::VARCHAR FROM read_avro(?)", &path),
            "1"
        );
    }
}
