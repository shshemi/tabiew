use anyhow::anyhow;
use unicode_width::UnicodeWidthStr;

use crate::{
    AppResult,
    sql::{
        db::{Database, Query, Type, ValueRef},
        ops::{
            fetchers::table_slice::TableSlice,
            reply::{Receiver, channel},
        },
        worker::submit,
    },
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Widths {
    widths: Vec<u16>,
}

impl Widths {
    pub fn new(widths: Vec<u16>) -> Self {
        Self { widths }
    }

    pub fn get(&self, col: usize) -> Option<u16> {
        self.widths.get(col).copied()
    }

    pub fn iter(&self) -> impl Iterator<Item = u16> {
        self.widths.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.widths.len()
    }

    pub fn is_empty(&self) -> bool {
        self.widths.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct Fetcher {
    query: Query,
}

impl Fetcher {
    pub fn new(query: Query) -> Self {
        Self { query }
    }

    pub fn run(&self) -> Receiver<Widths> {
        let this = self.clone();
        let (send, recv) = channel();
        submit(move |db| send.send(this.fetch(db)));
        recv
    }

    fn fetch(&self, db: &Database) -> AppResult<Widths> {
        let sql = self.query.as_str();
        let columns = self.columns(db, sql)?;
        let select = columns
            .iter()
            .enumerate()
            .map(|(idx, (_, dtype))| widest(idx + 1, dtype))
            .collect::<Vec<_>>()
            .join(", ");
        let mut stmt = db.prepare(&format!("SELECT {select} FROM ({sql})"))?;
        let mut rows = stmt.query([])?;
        let row = rows
            .next()?
            .ok_or_else(|| anyhow!("widths query returned no rows"))?;
        let mut widths = Vec::with_capacity(columns.len());
        for (idx, (name, _)) in columns.iter().enumerate() {
            widths.push(width(name, row.get_ref(idx)?));
        }
        Ok(Widths::new(widths))
    }

    fn columns(&self, db: &Database, sql: &str) -> AppResult<Vec<(String, Type)>> {
        let mut stmt = db.prepare(&format!("SELECT * FROM ({sql}) LIMIT 0"))?;
        let rows = stmt.query([])?;
        let mut columns = Vec::with_capacity(rows.column_count());
        for (idx, name) in rows.column_names().into_iter().enumerate() {
            columns.push((name, rows.column_type(idx)?));
        }
        Ok(columns)
    }
}

fn widest(position: usize, dtype: &Type) -> String {
    let column = format!("#{position}");
    let weight = match dtype {
        Type::Null => return "NULL::VARCHAR".to_owned(),
        Type::Text | Type::Enum => {
            format!("length(split_part(CAST({column} AS VARCHAR), chr(10), 1))")
        }
        Type::Blob | Type::Geometry => format!("octet_length(CAST({column} AS BLOB))"),
        Type::List(_) => format!("len({column})"),
        Type::Map(..) => format!("cardinality({column})"),
        Type::Boolean
        | Type::TinyInt
        | Type::SmallInt
        | Type::Int
        | Type::BigInt
        | Type::HugeInt
        | Type::UHugeInt
        | Type::UTinyInt
        | Type::USmallInt
        | Type::UInt
        | Type::UBigInt
        | Type::Float
        | Type::Double
        | Type::Decimal
        | Type::Timestamp
        | Type::Date32
        | Type::Time64
        | Type::Interval
        | Type::Struct(_)
        | Type::Array(..)
        | Type::Union
        | Type::Variant
        | Type::Any => format!("length(CAST({column} AS VARCHAR))"),
    };
    format!("arg_max({column}, {weight})")
}

fn width(name: &str, value: ValueRef) -> u16 {
    let mut slice = TableSlice::default();
    slice.insert(0, 0, value);
    let width = slice
        .get(0, 0)
        .map_or(0, UnicodeWidthStr::width)
        .max(name.width());
    u16::try_from(width).unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{db::DatabaseConfig, ops::Next};

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
    }

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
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

    fn widths(sql: &str) -> Vec<u16> {
        Fetcher::new(query(sql))
            .fetch(&db())
            .unwrap()
            .iter()
            .collect()
    }

    #[test]
    fn widths_methods() {
        let widths = Widths::new(vec![3, 7]);
        assert_eq!(widths.len(), 2);
        assert!(!widths.is_empty());
        assert_eq!(widths.get(1), Some(7));
        assert_eq!(widths.get(2), None);
        assert_eq!(widths.iter().collect::<Vec<_>>(), [3, 7]);
        assert!(Widths::default().is_empty());
    }

    #[test]
    fn integers_use_the_widest_of_min_and_max() {
        assert_eq!(
            widths("SELECT * FROM (VALUES (5), (-1234), (99)) v(n)"),
            [5]
        );
    }

    #[test]
    fn names_wider_than_values_win() {
        assert_eq!(widths("SELECT 1 AS long_name"), [9]);
    }

    #[test]
    fn empty_results_use_the_names() {
        assert_eq!(widths("SELECT 12345 AS abc WHERE false"), [3]);
    }

    #[test]
    fn nulls_are_empty() {
        assert_eq!(widths("SELECT NULL AS n, NULL::INTEGER AS m"), [1, 1]);
    }

    #[test]
    fn text_uses_the_widest_first_line() {
        assert_eq!(
            widths("SELECT * FROM (VALUES ('ab' || chr(10) || 'cdefghij'), ('abcd'), (NULL)) v(s)"),
            [4]
        );
    }

    #[test]
    fn wide_characters_take_two_cells() {
        assert_eq!(widths("SELECT '日本' AS s"), [4]);
    }

    #[test]
    fn enums_use_their_widest_value() {
        assert_eq!(
            widths("SELECT unnest(['x', 'yyy'])::ENUM ('x', 'yyy') AS e"),
            [3]
        );
    }

    #[test]
    fn booleans_use_their_widest_value() {
        assert_eq!(widths("SELECT * FROM (VALUES (true), (false)) v(b)"), [5]);
        assert_eq!(widths("SELECT true AS b"), [4]);
    }

    #[test]
    fn floats_use_their_longest_text() {
        assert_eq!(
            widths(
                "SELECT * FROM (VALUES (1.5::DOUBLE), ('nan'::DOUBLE), ('-inf'::DOUBLE), (123.25::DOUBLE)) v(f)"
            ),
            [6]
        );
        assert_eq!(
            widths("SELECT * FROM (VALUES ('-inf'::DOUBLE), ('nan'::DOUBLE)) v(f)"),
            [4]
        );
    }

    #[test]
    fn temporals_use_their_format() {
        assert_eq!(
            widths(
                "SELECT DATE '2024-03-05' AS d, TIME '04:05:06' AS t, TIMESTAMP '2024-03-05 04:05:06' AS ts"
            ),
            [10, 8, 19]
        );
    }

    #[test]
    fn intervals_use_their_widest_value() {
        assert_eq!(
            widths(
                "SELECT * FROM (VALUES (INTERVAL '1 day'), (INTERVAL '1 year 2 months 3 days 04:05:06')) v(i)"
            ),
            [31]
        );
    }

    #[test]
    fn composites_use_their_size() {
        assert_eq!(
            widths(
                "SELECT * FROM (VALUES \
                 ([1, 2, 3, 4, 5, 6, 7, 8, 9, 10], MAP {'k': 1}, {'a': 1, 'b': 'x'}, '\\xAA\\xBB'::BLOB, [1, 2]::INTEGER[2]), \
                 ([1], MAP {'k': 1, 'l': 2}, NULL, NULL, NULL)) \
                 v(l, m, s, b, a)"
            ),
            [10, 11, 10, 9, 9]
        );
    }

    #[test]
    fn duplicate_names_are_measured_separately() {
        assert_eq!(widths("SELECT 1 AS a, 12345 AS a"), [1, 5]);
    }

    #[test]
    fn source_ending_in_a_line_comment_is_wrapped() {
        assert_eq!(widths("SELECT 12345 AS a -- five digits"), [5]);
    }

    #[test]
    fn run_returns_the_widths_through_the_worker() {
        let widths =
            wait(&Fetcher::new(query("SELECT range AS n FROM range(1000)")).run()).unwrap();
        assert_eq!(widths.iter().collect::<Vec<_>>(), [3]);
    }
}
