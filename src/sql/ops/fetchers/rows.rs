use std::{collections::BTreeMap, ops::Range};

use serde::Serialize;

use crate::{
    AppResult,
    sql::{
        db::{self, Database, Query},
        ops::reply::{Receiver, channel},
        worker::submit,
    },
};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    String(String),
    Array(Vec<Value>),
    Object(BTreeMap<String, Value>),
}

impl Value {
    fn new(value: db::Value) -> Self {
        match value {
            db::Value::Null => Value::Null,
            db::Value::Boolean(b) => Value::Bool(b),
            db::Value::TinyInt(i) => Value::Int(i.into()),
            db::Value::SmallInt(i) => Value::Int(i.into()),
            db::Value::Int(i) => Value::Int(i.into()),
            db::Value::BigInt(i) => Value::Int(i),
            db::Value::HugeInt(i) => {
                i64::try_from(i).map_or_else(|_| Value::String(i.to_string()), Value::Int)
            }
            db::Value::UTinyInt(u) => Value::UInt(u.into()),
            db::Value::USmallInt(u) => Value::UInt(u.into()),
            db::Value::UInt(u) => Value::UInt(u.into()),
            db::Value::UBigInt(u) => Value::UInt(u),
            db::Value::UHugeInt(u) => {
                u64::try_from(u).map_or_else(|_| Value::String(u.to_string()), Value::UInt)
            }
            db::Value::Float(f) => Value::float(f.into()),
            db::Value::Double(f) => Value::float(f),
            db::Value::Text(text) | db::Value::Enum(text) => Value::String(text),
            db::Value::Blob(bytes) | db::Value::Geometry(bytes) => Value::String(hex(&bytes)),
            db::Value::Decimal(_)
            | db::Value::Timestamp(..)
            | db::Value::Date32(_)
            | db::Value::Time64(..)
            | db::Value::Interval { .. } => Value::String(value.to_string()),
            db::Value::List(items) | db::Value::Array(items) => {
                Value::Array(items.into_iter().map(Value::new).collect())
            }
            db::Value::Struct(fields) => Value::Object(
                fields
                    .into_iter()
                    .map(|(name, value)| (name, Value::new(value)))
                    .collect(),
            ),
            db::Value::Map(entries) => Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key_text(Value::new(key)), Value::new(value)))
                    .collect(),
            ),
            db::Value::Union(inner) => Value::new(*inner),
        }
    }

    fn float(f: f64) -> Self {
        match f.is_finite() {
            true => Value::Float(f),
            false => Value::Null,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Fetcher {
    query: Query,
    rows: Range<usize>,
}

impl Fetcher {
    pub fn new(query: Query, rows: Range<usize>) -> Self {
        Self { query, rows }
    }

    pub fn run(&self) -> Receiver<Vec<Value>> {
        let this = self.clone();
        let (send, recv) = channel();
        submit(move |db| send.send(this.fetch(db)));
        recv
    }

    fn fetch(&self, db: &Database) -> AppResult<Vec<Value>> {
        let sql = self.query.as_str();
        let mut stmt = db.prepare(&format!("SELECT * FROM ({sql}) LIMIT ? OFFSET ?"))?;
        let mut rows = stmt.query([
            u64::try_from(self.rows.len())?,
            u64::try_from(self.rows.start)?,
        ])?;
        let names = rows.column_names();
        let mut values = Vec::new();
        while let Some(row) = rows.next()? {
            let mut fields = BTreeMap::new();
            for (col, name) in names.iter().enumerate() {
                fields.insert(name.clone(), Value::new(row.get_ref(col)?.into()));
            }
            values.push(Value::Object(fields));
        }
        Ok(values)
    }
}

fn key_text(key: Value) -> String {
    match key {
        Value::String(text) => text,
        Value::Null
        | Value::Bool(_)
        | Value::Int(_)
        | Value::UInt(_)
        | Value::Float(_)
        | Value::Array(_)
        | Value::Object(_) => serde_json::to_string(&key).unwrap_or_default(),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{db::DatabaseConfig, ops::Next};

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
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

    fn json(sql: &str, row: usize) -> Option<String> {
        Fetcher::new(query(sql), row..row + 1)
            .fetch(&db())
            .unwrap()
            .first()
            .map(|value| serde_json::to_string(value).unwrap())
    }

    fn value(expr: &str) -> String {
        json(&format!("SELECT {expr} AS v"), 0).unwrap()
    }

    #[test]
    fn row_is_picked_by_its_index() {
        let sql = "SELECT range AS n FROM range(10) ORDER BY range DESC";
        assert_eq!(json(sql, 0).unwrap(), r#"{"n":9}"#);
        assert_eq!(json(sql, 9).unwrap(), r#"{"n":0}"#);
        assert_eq!(json(sql, 10), None);
    }

    #[test]
    fn scalars_keep_their_type() {
        assert_eq!(value("NULL"), r#"{"v":null}"#);
        assert_eq!(value("NULL::INTEGER"), r#"{"v":null}"#);
        assert_eq!(value("true"), r#"{"v":true}"#);
        assert_eq!(value("-5"), r#"{"v":-5}"#);
        assert_eq!(
            value("18446744073709551615::UBIGINT"),
            r#"{"v":18446744073709551615}"#
        );
        assert_eq!(value("1.5::DOUBLE"), r#"{"v":1.5}"#);
        assert_eq!(value("'x'::ENUM ('x')"), r#"{"v":"x"}"#);
    }

    #[test]
    fn values_json_cannot_hold_are_kept_as_text_or_null() {
        assert_eq!(
            value("170141183460469231731687303715884105727::HUGEINT"),
            r#"{"v":"170141183460469231731687303715884105727"}"#
        );
        assert_eq!(value("'nan'::DOUBLE"), r#"{"v":null}"#);
        assert_eq!(value("1.50::DECIMAL(5, 2)"), r#"{"v":"1.50"}"#);
        assert_eq!(value("'\\xAA\\x0B'::BLOB"), r#"{"v":"aa 0b"}"#);
    }

    #[test]
    fn temporals_look_like_they_do_in_the_table() {
        assert_eq!(value("DATE '2024-01-02'"), r#"{"v":"2024-01-02"}"#);
        assert_eq!(value("TIME '03:04:05'"), r#"{"v":"03:04:05"}"#);
        assert_eq!(
            value("TIMESTAMP '2024-01-02 03:04:05'"),
            r#"{"v":"2024-01-02 03:04:05"}"#
        );
        assert_eq!(value("INTERVAL 2 DAY"), r#"{"v":"2 days"}"#);
    }

    #[test]
    fn text_keeps_every_line() {
        assert_eq!(
            value("'a' || chr(10) || chr(9) || 'b'"),
            r#"{"v":"a\n\tb"}"#
        );
    }

    #[test]
    fn nested_values_are_kept_whole() {
        assert_eq!(value("[1, NULL, 3]"), r#"{"v":[1,null,3]}"#);
        assert_eq!(value("[1, 2]::INTEGER[2]"), r#"{"v":[1,2]}"#);
        assert_eq!(
            value("{'a': 1, 'b': [DATE '2024-01-02']}"),
            r#"{"v":{"a":1,"b":["2024-01-02"]}}"#
        );
        assert_eq!(value("MAP {'k': 1}"), r#"{"v":{"k":1}}"#);
        assert_eq!(value("MAP {7: 'x'}"), r#"{"v":{"7":"x"}}"#);
        assert_eq!(value("union_value(n := 1)"), r#"{"v":1}"#);
    }

    #[test]
    fn duplicate_names_are_all_kept() {
        assert_eq!(
            json("SELECT 1 AS a, 2 AS a", 0).unwrap(),
            r#"{"a":1,"a_1":2}"#
        );
    }

    #[test]
    fn ranges_return_several_rows() {
        let rows = |range| {
            Fetcher::new(query("SELECT range AS n FROM range(5)"), range)
                .fetch(&db())
                .unwrap()
                .len()
        };
        assert_eq!(rows(1..4), 3);
        assert_eq!(rows(3..9), 2);
        assert_eq!(rows(2..2), 0);
    }

    #[test]
    fn run_returns_the_rows_through_the_worker() {
        let rows = wait(&Fetcher::new(query("SELECT 1 AS a"), 0..1).run()).unwrap();
        assert_eq!(serde_json::to_string(&rows).unwrap(), r#"[{"a":1}]"#);
    }
}
