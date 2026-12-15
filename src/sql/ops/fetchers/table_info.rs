use anyhow::anyhow;
use unicode_width::UnicodeWidthStr;

use crate::{
    AppResult,
    sql::{
        db::{Database, Query, Type, ValueRef},
        ops::{
            fetchers::{shape::Shape, table_slice::TableSlice},
            reply::{Receiver, channel},
        },
        worker::submit,
    },
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableInfo {
    height: usize,
    columns: Vec<ColumnInfo>,
}

impl TableInfo {
    pub fn new(height: usize, columns: Vec<ColumnInfo>) -> Self {
        Self { height, columns }
    }

    pub fn shape(&self) -> Shape {
        Shape::new(self.height, self.columns.len())
    }

    pub fn get(&self, col: usize) -> Option<&ColumnInfo> {
        self.columns.get(col)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ColumnInfo> {
        self.columns.iter()
    }

    pub fn gutter_width(&self) -> u16 {
        u16::try_from(self.height.checked_ilog10().unwrap_or(0) + 1).unwrap_or(u16::MAX)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnInfo {
    name: String,
    dtype: Type,
    width: u16,
}

impl ColumnInfo {
    pub fn new(name: String, dtype: Type, width: u16) -> Self {
        Self { name, dtype, width }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn dtype(&self) -> &Type {
        &self.dtype
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn alignment(&self) -> Alignment {
        match self.dtype {
            Type::TinyInt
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
            | Type::Decimal => Alignment::Right,
            Type::Null
            | Type::Boolean
            | Type::Timestamp
            | Type::Text
            | Type::Blob
            | Type::Geometry
            | Type::Date32
            | Type::Time64
            | Type::Interval
            | Type::List(_)
            | Type::Enum
            | Type::Struct(_)
            | Type::Map(..)
            | Type::Array(..)
            | Type::Union
            | Type::Variant
            | Type::Any => Alignment::Left,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alignment {
    Left,
    Right,
}

#[derive(Debug, Clone)]
pub struct Fetcher {
    query: Query,
}

impl Fetcher {
    pub fn new(query: Query) -> Self {
        Self { query }
    }

    pub fn run(&self) -> Receiver<TableInfo> {
        let this = self.clone();
        let (send, recv) = channel();
        submit(move |db| send.send(this.fetch(db)));
        recv
    }

    fn fetch(&self, db: &Database) -> AppResult<TableInfo> {
        let sql = self.query.as_str();
        let columns = self.columns(db, sql)?;
        let select = std::iter::once("count(*)".to_owned())
            .chain(
                columns
                    .iter()
                    .enumerate()
                    .map(|(idx, (_, dtype))| widest(idx + 1, dtype)),
            )
            .collect::<Vec<_>>()
            .join(", ");
        let mut stmt = db.prepare(&format!("SELECT {select} FROM ({sql})"))?;
        let mut rows = stmt.query([])?;
        let row = rows
            .next()?
            .ok_or_else(|| anyhow!("table info query returned no rows"))?;
        let height = match row.get_ref(0)? {
            ValueRef::BigInt(count) => usize::try_from(count)?,
            other => return Err(anyhow!("unexpected row count: {other:?}")),
        };
        let mut infos = Vec::with_capacity(columns.len());
        for (idx, (name, dtype)) in columns.into_iter().enumerate() {
            let width = width(&name, row.get_ref(idx + 1)?);
            infos.push(ColumnInfo::new(name, dtype, width));
        }
        Ok(TableInfo::new(height, infos))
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

    fn info(sql: &str) -> TableInfo {
        Fetcher::new(query(sql)).fetch(&db()).unwrap()
    }

    fn widths(sql: &str) -> Vec<u16> {
        info(sql).iter().map(ColumnInfo::width).collect()
    }

    fn column(name: &str, dtype: Type, width: u16) -> ColumnInfo {
        ColumnInfo::new(name.to_owned(), dtype, width)
    }

    #[test]
    fn table_info_methods() {
        let info = TableInfo::new(
            12,
            vec![column("a", Type::Int, 3), column("b", Type::Text, 7)],
        );
        assert_eq!(info.shape(), Shape::new(12, 2));
        assert_eq!(info.get(1), Some(&column("b", Type::Text, 7)));
        assert_eq!(info.get(2), None);
        assert_eq!(
            info.iter().map(ColumnInfo::name).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(info.gutter_width(), 2);
        assert_eq!(TableInfo::default().shape(), Shape::new(0, 0));
    }

    #[test]
    fn column_info_methods() {
        let column = column("a", Type::Int, 3);
        assert_eq!(column.name(), "a");
        assert_eq!(column.dtype(), &Type::Int);
        assert_eq!(column.width(), 3);
        assert_eq!(column.alignment(), Alignment::Right);
    }

    #[test]
    fn gutter_width_counts_the_digits_of_the_height() {
        assert_eq!(TableInfo::new(0, Vec::new()).gutter_width(), 1);
        assert_eq!(TableInfo::new(9, Vec::new()).gutter_width(), 1);
        assert_eq!(TableInfo::new(10, Vec::new()).gutter_width(), 2);
        assert_eq!(TableInfo::new(99_999, Vec::new()).gutter_width(), 5);
        assert_eq!(TableInfo::new(100_000, Vec::new()).gutter_width(), 6);
        assert_eq!(TableInfo::new(usize::MAX, Vec::new()).gutter_width(), 20);
    }

    #[test]
    fn numbers_are_right_aligned() {
        let alignments = info(
            "SELECT 1::TINYINT AS a, 1::SMALLINT AS b, 1::INTEGER AS c, 1::BIGINT AS d, \
             1::HUGEINT AS e, 1::UHUGEINT AS f, 1::UTINYINT AS g, 1::USMALLINT AS h, \
             1::UINTEGER AS i, 1::UBIGINT AS j, 1::FLOAT AS k, 1::DOUBLE AS l, \
             1.5::DECIMAL(4, 1) AS m",
        )
        .iter()
        .map(ColumnInfo::alignment)
        .collect::<Vec<_>>();
        assert_eq!(alignments, [Alignment::Right; 13]);
    }

    #[test]
    fn everything_else_is_left_aligned() {
        let alignments = info(
            "SELECT NULL AS a, true AS b, 'x' AS c, 'x'::BLOB AS d, DATE '2024-01-01' AS e, \
             TIME '12:00:00' AS f, TIMESTAMP '2024-01-01' AS g, INTERVAL 1 DAY AS h, \
             [1] AS i, 'x'::ENUM ('x') AS j, {'a': 1} AS k, MAP {'k': 1} AS l, \
             [1]::INTEGER[1] AS m, union_value(n := 1) AS n",
        )
        .iter()
        .map(ColumnInfo::alignment)
        .collect::<Vec<_>>();
        assert_eq!(alignments, [Alignment::Left; 14]);
    }

    #[test]
    fn rows_are_counted() {
        assert_eq!(
            info("SELECT range AS n FROM range(1234)").shape(),
            Shape::new(1234, 1)
        );
    }

    #[test]
    fn names_and_types_are_kept_in_order() {
        assert_eq!(
            info("SELECT 1 AS a, 'xyz' AS b, 22 AS a"),
            TableInfo::new(
                1,
                vec![
                    column("a", Type::Int, 1),
                    column("b", Type::Text, 3),
                    column("a_1", Type::Int, 3),
                ]
            )
        );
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
        let info = info("SELECT 12345 AS abc WHERE false");
        assert_eq!(info.shape(), Shape::new(0, 1));
        assert_eq!(info.iter().map(ColumnInfo::width).collect::<Vec<_>>(), [3]);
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
    fn run_returns_the_table_info_through_the_worker() {
        let info = wait(&Fetcher::new(query("SELECT range AS n FROM range(1000)")).run()).unwrap();
        assert_eq!(info.shape(), Shape::new(1000, 1));
        assert_eq!(info.iter().map(ColumnInfo::width).collect::<Vec<_>>(), [3]);
    }
}
