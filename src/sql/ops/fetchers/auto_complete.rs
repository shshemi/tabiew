use anyhow::anyhow;
use duckdb::types::Value;

use crate::{
    AppResult,
    sql::{
        db::{Database, ValueRef},
        ops::{
            extensions::{self, Token},
            reply::{Receiver, channel},
        },
        worker::submit,
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuggestionType {
    Keyword,
    Catalog,
    Schema,
    Table,
    Column,
    Type,
    File,
    ScalarFunction,
    TableFunction,
    PragmaFunction,
    Setting,
    Other(String),
}

impl SuggestionType {
    fn from_sql(kind: &str) -> Self {
        match kind {
            "keyword" => SuggestionType::Keyword,
            "catalog" => SuggestionType::Catalog,
            "schema" => SuggestionType::Schema,
            "table" => SuggestionType::Table,
            "column" => SuggestionType::Column,
            "type" => SuggestionType::Type,
            "file_name" => SuggestionType::File,
            "scalar_function" => SuggestionType::ScalarFunction,
            "table_function" => SuggestionType::TableFunction,
            "pragma_function" => SuggestionType::PragmaFunction,
            "setting" => SuggestionType::Setting,
            other => SuggestionType::Other(other.to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    text: String,
    start: usize,
    kind: SuggestionType,
}

impl Suggestion {
    pub fn new(text: impl Into<String>, start: usize, kind: SuggestionType) -> Self {
        Self {
            text: text.into(),
            start,
            kind,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn start(&self) -> usize {
        self.start
    }

    pub fn kind(&self) -> &SuggestionType {
        &self.kind
    }
}

#[derive(Debug, Clone)]
pub struct Fetcher {
    input: String,
    limit: Option<u64>,
}

impl Fetcher {
    pub fn new(_token: Token<extensions::Autocomplete>, input: impl Into<String>) -> Self {
        Self {
            input: input.into(),
            limit: None,
        }
    }

    pub fn with_limit(mut self, limit: u64) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn run(&self) -> Receiver<Vec<Suggestion>> {
        let this = self.clone();
        let (send, recv) = channel();
        submit(move |db| send.send(this.fetch(db)));
        recv
    }

    fn fetch(&self, db: &Database) -> AppResult<Vec<Suggestion>> {
        let (sql, params) = match self.limit {
            Some(limit) => (
                "SELECT suggestion, suggestion_start, suggestion_type \
                 FROM sql_auto_complete(?) LIMIT ?",
                vec![Value::Text(self.input.clone()), Value::UBigInt(limit)],
            ),
            None => (
                "SELECT suggestion, suggestion_start, suggestion_type \
                 FROM sql_auto_complete(?)",
                vec![Value::Text(self.input.clone())],
            ),
        };
        let mut stmt = db.prepare(sql)?;
        let mut rows = stmt.query(duckdb::params_from_iter(params))?;
        let mut suggestions = Vec::new();
        while let Some(row) = rows.next()? {
            suggestions.push(Suggestion::new(
                text(row.get_ref(0)?)?,
                offset(row.get_ref(1)?)?,
                SuggestionType::from_sql(&text(row.get_ref(2)?)?),
            ));
        }
        Ok(suggestions)
    }
}

fn text(value: ValueRef) -> AppResult<String> {
    match value {
        ValueRef::Text(bytes) => Ok(String::from_utf8_lossy(bytes).into_owned()),
        other => Err(anyhow!("expected a suggestion text, got {other:?}")),
    }
}

fn offset(value: ValueRef) -> AppResult<usize> {
    match value {
        ValueRef::Int(start) => Ok(usize::try_from(start)?),
        ValueRef::BigInt(start) => Ok(usize::try_from(start)?),
        other => Err(anyhow!("expected a suggestion start, got {other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{
        db::DatabaseConfig,
        ops::{Next, extensions::IsInstalled},
    };

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn houses() -> Database {
        let db = db();
        db.execute(
            "CREATE TABLE houses (price INTEGER, \"Area Size\" INTEGER, bedrooms INTEGER)",
            [],
        )
        .unwrap();
        db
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

    fn token() -> Token<extensions::Autocomplete> {
        wait(&IsInstalled::new().run::<extensions::Autocomplete>())
            .unwrap()
            .expect("autocomplete is built into libduckdb")
    }

    fn complete(db: &Database, input: &str) -> Vec<Suggestion> {
        Fetcher::new(token(), input).fetch(db).unwrap()
    }

    #[test]
    fn kinds_are_read_from_their_sql_names() {
        for (name, kind) in [
            ("keyword", SuggestionType::Keyword),
            ("catalog", SuggestionType::Catalog),
            ("schema", SuggestionType::Schema),
            ("table", SuggestionType::Table),
            ("column", SuggestionType::Column),
            ("type", SuggestionType::Type),
            ("file_name", SuggestionType::File),
            ("scalar_function", SuggestionType::ScalarFunction),
            ("table_function", SuggestionType::TableFunction),
            ("pragma_function", SuggestionType::PragmaFunction),
            ("setting", SuggestionType::Setting),
        ] {
            assert_eq!(SuggestionType::from_sql(name), kind);
        }
        assert_eq!(
            SuggestionType::from_sql("something_new"),
            SuggestionType::Other("something_new".to_owned())
        );
    }

    #[test]
    fn keywords_complete_the_first_word() {
        assert_eq!(
            complete(&db(), "SEL")[0],
            Suggestion::new("SELECT ", 0, SuggestionType::Keyword)
        );
    }

    #[test]
    fn tables_come_from_the_catalog() {
        assert_eq!(
            complete(&houses(), "SELECT * FROM ho")[0],
            Suggestion::new("houses", 14, SuggestionType::Table)
        );
    }

    #[test]
    fn columns_come_from_the_table() {
        assert_eq!(
            complete(&houses(), "SELECT * FROM houses WHERE pr")[0],
            Suggestion::new("price", 27, SuggestionType::Column)
        );
    }

    #[test]
    fn names_that_need_quotes_are_quoted() {
        assert_eq!(
            complete(&houses(), "SELECT * FROM houses WHERE Ar")[0],
            Suggestion::new("\"Area Size\"", 27, SuggestionType::Column)
        );
    }

    #[test]
    fn start_is_a_byte_offset() {
        let input = "SELECT 'é', pri";
        let suggestion = complete(&houses(), input)[0].clone();
        assert_eq!(&input[suggestion.start()..], "pri");
        assert_eq!(suggestion.text(), "price");
    }

    #[test]
    fn empty_input_suggests_statements() {
        let suggestions = complete(&db(), "");
        assert!(!suggestions.is_empty());
        assert!(suggestions.iter().all(|suggestion| suggestion.start() == 0));
    }

    #[test]
    fn limit_keeps_the_best_suggestions() {
        let db = houses();
        let all = complete(&db, "SELECT * FROM houses WHERE ");
        let limited = Fetcher::new(token(), "SELECT * FROM houses WHERE ")
            .with_limit(3)
            .fetch(&db)
            .unwrap();
        assert_eq!(limited, all[..3]);
    }

    #[test]
    fn run_completes_through_the_worker() {
        let suggestions = wait(&Fetcher::new(token(), "SEL").run()).unwrap();
        assert_eq!(suggestions[0].text(), "SELECT ");
    }
}
