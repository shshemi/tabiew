use std::path::Path;

use duckdb::types::Value;

use crate::{
    AppResult,
    sql::{
        db::{Database, Query},
        ops::{
            importers::{Compression, NewLine},
            reply::{Receiver, channel},
            util::{quote_ident, utf8_path},
        },
        worker::submit,
    },
};

#[derive(Debug, Clone, Default)]
pub struct Csv {
    delim: Option<Value>,
    quote: Option<Value>,
    escape: Option<Value>,
    new_line: Option<Value>,
    header: Option<Value>,
    nullstr: Option<Value>,
    date_format: Option<Value>,
    timestamp_format: Option<Value>,
    prefix: Option<Value>,
    suffix: Option<Value>,
    compression: Option<Value>,
    force_quote: Option<ForceQuote>,
}

impl Csv {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_delim(mut self, delim: impl Into<String>) -> Self {
        self.delim = Some(Value::Text(delim.into()));
        self
    }

    pub fn with_quote(mut self, quote: char) -> Self {
        self.quote = Some(Value::Text(quote.to_string()));
        self
    }

    pub fn with_escape(mut self, escape: char) -> Self {
        self.escape = Some(Value::Text(escape.to_string()));
        self
    }

    pub fn with_new_line(mut self, new_line: NewLine) -> Self {
        self.new_line = Some(Value::Text(new_line.as_sql().to_owned()));
        self
    }

    pub fn with_header(mut self, header: bool) -> Self {
        self.header = Some(Value::Boolean(header));
        self
    }

    pub fn with_nullstr(mut self, nullstr: impl Into<String>) -> Self {
        self.nullstr = Some(Value::Text(nullstr.into()));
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

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = Some(Value::Text(prefix.into()));
        self
    }

    pub fn with_suffix(mut self, suffix: impl Into<String>) -> Self {
        self.suffix = Some(Value::Text(suffix.into()));
        self
    }

    pub fn with_compression(mut self, compression: Compression) -> Self {
        self.compression = Some(Value::Text(compression.as_sql().to_owned()));
        self
    }

    pub fn with_force_quote(mut self, force_quote: ForceQuote) -> Self {
        self.force_quote = Some(force_quote);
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

        let mut sql = format!("COPY ({}\n) TO ? (FORMAT csv", query.as_str());
        let mut params = vec![Value::Text(path.to_owned())];
        for (option, value) in self.options() {
            sql.push_str(", ");
            sql.push_str(option);
            sql.push_str(" ?");
            params.push(value);
        }
        if let Some(force_quote) = &self.force_quote {
            sql.push_str(", force_quote ");
            sql.push_str(&force_quote.as_sql());
        }
        sql.push(')');

        db.prepare(&sql)?
            .execute(duckdb::params_from_iter(params))?;
        Ok(())
    }

    fn options(&self) -> Vec<(&'static str, Value)> {
        [
            ("delim", &self.delim),
            ("quote", &self.quote),
            ("escape", &self.escape),
            ("new_line", &self.new_line),
            ("header", &self.header),
            ("nullstr", &self.nullstr),
            ("dateformat", &self.date_format),
            ("timestampformat", &self.timestamp_format),
            ("prefix", &self.prefix),
            ("suffix", &self.suffix),
            ("compression", &self.compression),
        ]
        .into_iter()
        .filter_map(|(option, value)| Some((option, value.clone()?)))
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForceQuote {
    All,
    Columns(Vec<String>),
}

impl ForceQuote {
    pub fn as_sql(&self) -> String {
        match self {
            ForceQuote::All => "*".to_owned(),
            ForceQuote::Columns(columns) => format!(
                "({})",
                columns
                    .iter()
                    .map(|column| quote_ident(column))
                    .collect::<Vec<_>>()
                    .join(", ")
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

    fn export(csv: Csv, sql: &str) -> AppResult<String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.csv");
        csv.export(&mut db(), &query(sql), &path)?;
        Ok(std::fs::read_to_string(&path).unwrap())
    }

    fn read_csv(db: &Database, sql: &str, path: &Path) -> String {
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

    #[test]
    fn export_writes_header_and_rows() {
        assert_eq!(
            export(
                Csv::new(),
                "SELECT * FROM (VALUES (1, 'x'), (2, NULL)) t(a, b)"
            )
            .unwrap(),
            "a,b\n1,x\n2,\n"
        );
    }

    #[test]
    fn export_applies_options() {
        let csv = Csv::new()
            .with_delim(";")
            .with_header(false)
            .with_nullstr("NA")
            .with_new_line(NewLine::CrLf);
        assert_eq!(
            export(csv, "SELECT * FROM (VALUES (1, 'x'), (2, NULL)) t(a, b)").unwrap(),
            "1;x\r\n2;NA\r\n"
        );
    }

    #[test]
    fn export_quotes_values_that_need_it() {
        assert_eq!(
            export(Csv::new(), "SELECT 'a,b' AS a, 'say \"hi\"' AS b").unwrap(),
            "a,b\n\"a,b\",\"say \"\"hi\"\"\"\n"
        );
    }

    #[test]
    fn export_with_custom_quote_and_escape() {
        let csv = Csv::new().with_quote('\'').with_escape('\\');
        assert_eq!(
            export(csv, "SELECT 'it''s, ok' AS a").unwrap(),
            "a\n'it\\'s, ok'\n"
        );
    }

    #[test]
    fn export_formats_dates_and_timestamps() {
        let csv = Csv::new()
            .with_date_format("%d/%m/%Y")
            .with_timestamp_format("%Y%m%d %H%M");
        assert_eq!(
            export(
                csv,
                "SELECT DATE '2024-01-02' AS d, TIMESTAMP '2024-01-02 03:04:05' AS t"
            )
            .unwrap(),
            "d,t\n02/01/2024,20240102 0304\n"
        );
    }

    #[test]
    fn export_with_prefix_and_suffix() {
        let csv = Csv::new()
            .with_prefix("[")
            .with_suffix("]")
            .with_header(false);
        assert_eq!(
            export(csv, "SELECT * FROM (VALUES (1), (2)) t(a)").unwrap(),
            "[1\n2]"
        );
    }

    #[test]
    fn export_force_quotes_all_columns() {
        let csv = Csv::new().with_force_quote(ForceQuote::All);
        assert_eq!(
            export(csv, "SELECT 1 AS a, 'x' AS b").unwrap(),
            "\"a\",\"b\"\n\"1\",\"x\"\n"
        );
    }

    #[test]
    fn export_force_quotes_selected_columns() {
        let csv = Csv::new().with_force_quote(ForceQuote::Columns(vec!["it's \"b\"".to_owned()]));
        assert_eq!(
            export(csv, "SELECT 1 AS a, 'x' AS \"it's \"\"b\"\"\"").unwrap(),
            "a,\"it's \"\"b\"\"\"\n1,\"x\"\n"
        );
    }

    #[test]
    fn export_force_quote_missing_column_fails() {
        let csv = Csv::new().with_force_quote(ForceQuote::Columns(vec!["missing".to_owned()]));
        assert!(export(csv, "SELECT 1 AS a").is_err());
    }

    #[test]
    fn export_gzip_compressed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.csv.gz");
        let mut db = db();
        Csv::new()
            .with_compression(Compression::Gzip)
            .export(&mut db, &query("SELECT 'x' AS a"), &path)
            .unwrap();
        assert_eq!(&std::fs::read(&path).unwrap()[..2], &[0x1f, 0x8b]);
        assert_eq!(read_csv(&db, "SELECT a FROM read_csv(?)", &path), "x");
    }

    #[test]
    fn export_empty_result_writes_header_only() {
        assert_eq!(
            export(Csv::new(), "SELECT 1 AS a WHERE false").unwrap(),
            "a\n"
        );
    }

    #[test]
    fn export_overwrites_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.csv");
        std::fs::write(&path, "old contents\nmore\n").unwrap();
        Csv::new()
            .export(&mut db(), &query("SELECT 1 AS a"), &path)
            .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\n1\n");
    }

    #[test]
    fn export_reads_back_with_the_importer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("round.csv");
        let mut db = db();
        Csv::new()
            .with_delim("|")
            .export(
                &mut db,
                &query("SELECT * FROM (VALUES (1, 'a|b'), (2, 'c')) t(n, s)"),
                &path,
            )
            .unwrap();
        assert_eq!(
            read_csv(
                &db,
                "SELECT string_agg(n || ':' || s, ',' ORDER BY n) FROM read_csv(?)",
                &path
            ),
            "1:a|b,2:c"
        );
    }

    #[test]
    fn export_to_missing_directory_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            Csv::new()
                .export(
                    &mut db(),
                    &query("SELECT 1 AS a"),
                    &dir.path().join("missing").join("out.csv")
                )
                .is_err()
        );
    }

    #[test]
    fn run_exports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.csv");
        wait(&Csv::new().run(query("SELECT 1 AS a"), &path)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\n1\n");
    }

    #[test]
    fn source_ending_in_a_line_comment_is_wrapped() {
        assert_eq!(
            export(
                Csv::new(),
                "SELECT * FROM (VALUES (1, 'x')) t(a, b) -- one row"
            )
            .unwrap(),
            "a,b\n1,x\n"
        );
    }
}
