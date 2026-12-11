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
pub struct Parquet {
    compression: Option<Value>,
    compression_level: Option<Value>,
    row_group_size: Option<Value>,
    row_group_size_bytes: Option<Value>,
    parquet_version: Option<Value>,
    dictionary_size_limit: Option<Value>,
    string_dictionary_page_size_limit: Option<Value>,
    write_bloom_filter: Option<Value>,
    bloom_filter_false_positive_ratio: Option<Value>,
}

impl Parquet {
    pub fn new(_token: Token<extensions::Parquet>) -> Self {
        Self {
            compression: None,
            compression_level: None,
            row_group_size: None,
            row_group_size_bytes: None,
            parquet_version: None,
            dictionary_size_limit: None,
            string_dictionary_page_size_limit: None,
            write_bloom_filter: None,
            bloom_filter_false_positive_ratio: None,
        }
    }

    pub fn with_compression(mut self, compression: ParquetCompression) -> Self {
        self.compression = Some(Value::Text(compression.as_sql().to_owned()));
        self
    }

    pub fn with_compression_level(mut self, compression_level: i64) -> Self {
        self.compression_level = Some(Value::BigInt(compression_level));
        self
    }

    pub fn with_row_group_size(mut self, row_group_size: i64) -> Self {
        self.row_group_size = Some(Value::BigInt(row_group_size));
        self
    }

    pub fn with_row_group_size_bytes(mut self, row_group_size_bytes: i64) -> Self {
        self.row_group_size_bytes = Some(Value::BigInt(row_group_size_bytes));
        self
    }

    pub fn with_parquet_version(mut self, parquet_version: ParquetVersion) -> Self {
        self.parquet_version = Some(Value::Text(parquet_version.as_sql().to_owned()));
        self
    }

    pub fn with_dictionary_size_limit(mut self, dictionary_size_limit: i64) -> Self {
        self.dictionary_size_limit = Some(Value::BigInt(dictionary_size_limit));
        self
    }

    pub fn with_string_dictionary_page_size_limit(
        mut self,
        string_dictionary_page_size_limit: i64,
    ) -> Self {
        self.string_dictionary_page_size_limit =
            Some(Value::BigInt(string_dictionary_page_size_limit));
        self
    }

    pub fn with_write_bloom_filter(mut self, write_bloom_filter: bool) -> Self {
        self.write_bloom_filter = Some(Value::Boolean(write_bloom_filter));
        self
    }

    pub fn with_bloom_filter_false_positive_ratio(
        mut self,
        bloom_filter_false_positive_ratio: f64,
    ) -> Self {
        self.bloom_filter_false_positive_ratio =
            Some(Value::Double(bloom_filter_false_positive_ratio));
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

        let mut sql = format!("COPY ({}) TO ? (FORMAT parquet", query.as_str());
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
            ("compression", &self.compression),
            ("compression_level", &self.compression_level),
            ("row_group_size", &self.row_group_size),
            ("row_group_size_bytes", &self.row_group_size_bytes),
            ("parquet_version", &self.parquet_version),
            ("dictionary_size_limit", &self.dictionary_size_limit),
            (
                "string_dictionary_page_size_limit",
                &self.string_dictionary_page_size_limit,
            ),
            ("write_bloom_filter", &self.write_bloom_filter),
            (
                "bloom_filter_false_positive_ratio",
                &self.bloom_filter_false_positive_ratio,
            ),
        ]
        .into_iter()
        .filter_map(|(option, value)| Some((option, value.clone()?)))
        .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParquetCompression {
    Uncompressed,
    Snappy,
    Gzip,
    Zstd,
    Brotli,
    Lz4,
    Lz4Raw,
}

impl ParquetCompression {
    pub fn as_sql(&self) -> &'static str {
        match self {
            ParquetCompression::Uncompressed => "uncompressed",
            ParquetCompression::Snappy => "snappy",
            ParquetCompression::Gzip => "gzip",
            ParquetCompression::Zstd => "zstd",
            ParquetCompression::Brotli => "brotli",
            ParquetCompression::Lz4 => "lz4",
            ParquetCompression::Lz4Raw => "lz4_raw",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParquetVersion {
    V1,
    V2,
}

impl ParquetVersion {
    pub fn as_sql(&self) -> &'static str {
        match self {
            ParquetVersion::V1 => "V1",
            ParquetVersion::V2 => "V2",
        }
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

    fn token() -> Token<extensions::Parquet> {
        wait(&IsInstalled::new().run::<extensions::Parquet>())
            .unwrap()
            .expect("parquet is built in")
    }

    #[test]
    fn export_keeps_values_and_types() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.parquet");
        let mut db = db();
        Parquet::new(token())
            .export(
                &mut db,
                &query(
                    "SELECT * FROM (VALUES (1, 'x', DATE '2024-01-02'), (2, NULL, NULL)) t(a, b, d)",
                ),
                &path,
            )
            .unwrap();
        assert_eq!(
            read(
                &db,
                "SELECT string_agg(column_name || ':' || column_type, ',') \
                 FROM (DESCRIBE SELECT * FROM read_parquet(?))",
                &path
            ),
            "a:INTEGER,b:VARCHAR,d:DATE"
        );
        assert_eq!(
            read(
                &db,
                "SELECT string_agg(concat_ws('|', a, coalesce(b, 'NULL'), coalesce(d::VARCHAR, 'NULL')), ',' ORDER BY a) \
                 FROM read_parquet(?)",
                &path
            ),
            "1|x|2024-01-02,2|NULL|NULL"
        );
    }

    #[test]
    fn export_applies_compression() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.parquet");
        let mut db = db();
        Parquet::new(token())
            .with_compression(ParquetCompression::Zstd)
            .with_compression_level(3)
            .export(&mut db, &query("SELECT 'x' AS a"), &path)
            .unwrap();
        assert_eq!(
            read(
                &db,
                "SELECT DISTINCT compression FROM parquet_metadata(?)",
                &path
            ),
            "ZSTD"
        );
    }

    #[test]
    fn export_applies_row_group_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.parquet");
        let mut db = db();
        Parquet::new(token())
            .with_row_group_size(2048)
            .export(&mut db, &query("SELECT * FROM range(10000)"), &path)
            .unwrap();
        let groups = read(
            &db,
            "SELECT count(DISTINCT row_group_id)::VARCHAR FROM parquet_metadata(?)",
            &path,
        );
        assert!(groups.parse::<usize>().unwrap() > 1, "{groups}");
    }

    #[test]
    fn export_accepts_all_options() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.parquet");
        let mut db = db();
        Parquet::new(token())
            .with_compression(ParquetCompression::Lz4Raw)
            .with_row_group_size_bytes(1_000_000)
            .with_parquet_version(ParquetVersion::V2)
            .with_dictionary_size_limit(1000)
            .with_string_dictionary_page_size_limit(1000)
            .with_write_bloom_filter(true)
            .with_bloom_filter_false_positive_ratio(0.01)
            .export(&mut db, &query("SELECT 'x' AS a"), &path)
            .unwrap();
        assert_eq!(read(&db, "SELECT a FROM read_parquet(?)", &path), "x");
    }

    #[test]
    fn enums_as_sql() {
        assert_eq!(ParquetCompression::Uncompressed.as_sql(), "uncompressed");
        assert_eq!(ParquetCompression::Lz4Raw.as_sql(), "lz4_raw");
        assert_eq!(ParquetVersion::V2.as_sql(), "V2");
    }

    #[test]
    fn export_to_missing_directory_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            Parquet::new(token())
                .export(
                    &mut db(),
                    &query("SELECT 1 AS a"),
                    &dir.path().join("missing").join("out.parquet")
                )
                .is_err()
        );
    }

    #[test]
    fn run_exports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.parquet");
        wait(&Parquet::new(token()).run(query("SELECT 'x' AS a"), &path)).unwrap();
        assert_eq!(read(&db(), "SELECT a FROM read_parquet(?)", &path), "x");
    }

    #[test]
    fn source_ending_in_a_line_comment_is_wrapped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.parquet");
        let mut db = db();
        Parquet::new(token())
            .export(
                &mut db,
                &query("SELECT range AS n FROM range(3) -- three rows"),
                &path,
            )
            .unwrap();
        assert_eq!(
            read(&db, "SELECT count(*)::VARCHAR FROM read_parquet(?)", &path),
            "3"
        );
    }
}
