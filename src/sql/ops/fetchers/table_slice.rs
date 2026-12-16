use std::collections::BTreeMap;
use std::fmt::{Display, Write};
use std::num::NonZeroUsize;
use std::ops::Range;

use chrono::{DateTime, Datelike, Timelike};
use duckdb::{
    arrow::array::{Array, StringArray},
    types::{Decimal, EnumType, ListType, TimeUnit, Value},
};

use crate::{
    AppResult,
    misc::config::config,
    sql::{
        db::{Database, Query, Type, ValueRef},
        ops::reply::{Receiver, channel},
        worker::submit,
    },
};

#[derive(Debug, Default)]
pub struct TableSlice {
    idx: BTreeMap<Position, Span>,
    buf: String,
}

impl TableSlice {
    pub fn get(&self, row: usize, col: usize) -> Option<&str> {
        self.idx
            .get(&Position { row, col })
            .and_then(|span| self.buf.get(span.start..span.end))
    }

    pub fn insert(&mut self, row: usize, col: usize, value: ValueRef) -> bool {
        let fp_prec = config().fp_precision();
        let start = self.buf.len();
        match value {
            ValueRef::Null => {}
            ValueRef::Text(s) => {
                push_untabbed(&mut self.buf, first_line(&String::from_utf8_lossy(s)))
            }
            ValueRef::Enum(dict, idx) => {
                push_untabbed(&mut self.buf, first_line(enum_str(dict, idx)))
            }
            ValueRef::Blob(b) | ValueRef::Geometry(b) => {
                let _ = write!(self.buf, "[{} bytes]", b.len());
            }
            ValueRef::List(list, idx) => {
                let _ = write!(self.buf, "[{} items]", list_len(list, idx));
            }
            ValueRef::Array(arr, _) => {
                let _ = write!(self.buf, "[{} items]", arr.value_length());
            }
            ValueRef::Struct(arr, _) => {
                let _ = write!(self.buf, "{{{} fields}}", arr.num_columns());
            }
            ValueRef::Map(arr, idx) => {
                let _ = write!(self.buf, "{{{} entries}}", arr.value_length(idx));
            }
            ValueRef::Union(..) => push_owned(&mut self.buf, fp_prec, &to_owned(value), false),
            ValueRef::Boolean(b) => push_display(&mut self.buf, if b { "true" } else { "false" }),
            ValueRef::TinyInt(i) => push_int(&mut self.buf, i),
            ValueRef::SmallInt(i) => push_int(&mut self.buf, i),
            ValueRef::Int(i) => push_int(&mut self.buf, i),
            ValueRef::BigInt(i) => push_int(&mut self.buf, i),
            ValueRef::HugeInt(i) => push_int(&mut self.buf, i),
            ValueRef::UTinyInt(u) => push_int(&mut self.buf, u),
            ValueRef::USmallInt(u) => push_int(&mut self.buf, u),
            ValueRef::UInt(u) => push_int(&mut self.buf, u),
            ValueRef::UBigInt(u) => push_int(&mut self.buf, u),
            ValueRef::UHugeInt(u) => push_int(&mut self.buf, u),
            ValueRef::Float(f) => push_float(&mut self.buf, fp_prec, f),
            ValueRef::Double(f) => push_float(&mut self.buf, fp_prec, f),
            ValueRef::Decimal(d) => push_decimal(&mut self.buf, d),
            ValueRef::Date32(days) => push_date(&mut self.buf, days),
            ValueRef::Time64(unit, t) => push_time(&mut self.buf, to_nanos(unit, t)),
            ValueRef::Timestamp(unit, t) => push_datetime(&mut self.buf, unit, t),
            ValueRef::Interval {
                months,
                days,
                nanos,
            } => push_interval(&mut self.buf, months, days, nanos),
        }
        let span = Span {
            start,
            end: self.buf.len(),
        };
        self.idx.insert(Position { row, col }, span).is_some()
    }

    pub fn positions(&self) -> impl Iterator<Item = (usize, usize)> {
        self.idx.keys().map(|position| (position.row, position.col))
    }

    pub fn len(&self) -> usize {
        self.idx.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn mem_usage(&self) -> usize {
        self.idx.len() * size_of::<usize>() * 4 + self.buf.capacity()
    }

    pub fn merge(&mut self, other: TableSlice) {
        let offset = self.buf.len();
        for (pos, span) in other.idx {
            self.idx.insert(pos, span.offset(offset));
        }
        self.buf.push_str(&other.buf);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Position {
    row: usize,
    col: usize,
}

#[derive(Debug)]
struct Span {
    start: usize,
    end: usize,
}

impl Span {
    fn offset(self, offset: usize) -> Self {
        Span {
            start: offset + self.start,
            end: offset + self.end,
        }
    }
}

impl Display for crate::sql::db::Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut buf = String::new();
        match Value::from(self.clone()) {
            Value::Text(text) | Value::Enum(text) => push_untabbed(&mut buf, first_line(&text)),
            value => push_owned(&mut buf, config().fp_precision(), &value, false),
        }
        f.write_str(&buf)
    }
}

fn push_scalar(buf: &mut String, fp_prec: Option<usize>, value: ValueRef) {
    match value {
        ValueRef::Null => {}
        ValueRef::Boolean(b) => push_display(buf, if b { "true" } else { "false" }),
        ValueRef::TinyInt(i) => push_int(buf, i),
        ValueRef::SmallInt(i) => push_int(buf, i),
        ValueRef::Int(i) => push_int(buf, i),
        ValueRef::BigInt(i) => push_int(buf, i),
        ValueRef::HugeInt(i) => push_int(buf, i),
        ValueRef::UTinyInt(u) => push_int(buf, u),
        ValueRef::USmallInt(u) => push_int(buf, u),
        ValueRef::UInt(u) => push_int(buf, u),
        ValueRef::UBigInt(u) => push_int(buf, u),
        ValueRef::UHugeInt(u) => push_int(buf, u),
        ValueRef::Float(f) => push_float(buf, fp_prec, f),
        ValueRef::Double(f) => push_float(buf, fp_prec, f),
        ValueRef::Decimal(d) => push_decimal(buf, d),
        ValueRef::Date32(days) => push_date(buf, days),
        ValueRef::Time64(unit, t) => push_time(buf, to_nanos(unit, t)),
        ValueRef::Timestamp(unit, t) => push_datetime(buf, unit, t),
        ValueRef::Interval {
            months,
            days,
            nanos,
        } => push_interval(buf, months, days, nanos),
        ValueRef::Text(s) => push_display(buf, String::from_utf8_lossy(s)),
        ValueRef::Enum(dict, idx) => push_display(buf, enum_str(dict, idx)),
        ValueRef::Blob(b) | ValueRef::Geometry(b) => push_bytes(buf, b),
        ValueRef::List(..)
        | ValueRef::Array(..)
        | ValueRef::Struct(..)
        | ValueRef::Map(..)
        | ValueRef::Union(..) => push_owned(buf, fp_prec, &to_owned(value), false),
    }
}

fn push_owned(buf: &mut String, fp_prec: Option<usize>, value: &Value, nested: bool) {
    match value {
        Value::Null if nested => push_display(buf, "NULL"),
        Value::Text(s) | Value::Enum(s) if nested => {
            let _ = write!(buf, "{s:?}");
        }
        Value::Enum(s) => push_display(buf, s),
        Value::List(items) | Value::Array(items) => {
            push_display(buf, '[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    push_display(buf, ", ");
                }
                push_owned(buf, fp_prec, item, true);
            }
            push_display(buf, ']');
        }
        Value::Struct(fields) => {
            push_display(buf, '{');
            for (i, (name, item)) in fields.iter().enumerate() {
                if i > 0 {
                    push_display(buf, ", ");
                }
                let _ = write!(buf, "{name}: ");
                push_owned(buf, fp_prec, item, true);
            }
            push_display(buf, '}');
        }
        Value::Map(entries) => {
            push_display(buf, '{');
            for (i, (key, item)) in entries.iter().enumerate() {
                if i > 0 {
                    push_display(buf, ", ");
                }
                push_owned(buf, fp_prec, key, true);
                push_display(buf, ": ");
                push_owned(buf, fp_prec, item, true);
            }
            push_display(buf, '}');
        }
        Value::Union(inner) => push_owned(buf, fp_prec, inner, nested),
        scalar => push_scalar(buf, fp_prec, duckdb::types::ValueRef::from(scalar).into()),
    }
}

fn to_owned(value: ValueRef) -> Value {
    duckdb::types::ValueRef::from(value).to_owned()
}

fn push_display(buf: &mut String, value: impl Display) {
    let _ = write!(buf, "{value}");
}

fn push_int(buf: &mut String, value: impl Display) {
    let _ = write!(buf, "{value}");
}

fn push_decimal(buf: &mut String, value: Decimal) {
    let _ = write!(buf, "{value}");
}

fn push_float(buf: &mut String, fp_prec: Option<usize>, value: impl Display) {
    match fp_prec {
        Some(prec) => {
            let _ = write!(buf, "{value:.prec$}");
        }
        None => push_display(buf, value),
    }
}

fn push_untabbed(buf: &mut String, text: &str) {
    for c in text.chars() {
        buf.push(if c == '\t' { ' ' } else { c });
    }
}

fn first_line(text: &str) -> &str {
    match text.find('\n') {
        Some(end) => text[..end].strip_suffix('\r').unwrap_or(&text[..end]),
        None => text,
    }
}

fn push_bytes(buf: &mut String, bytes: &[u8]) {
    for (i, byte) in bytes.iter().enumerate() {
        if i > 0 {
            push_display(buf, ' ');
        }
        let _ = write!(buf, "{byte:02x}");
    }
}

fn push_date(buf: &mut String, days: i32) {
    let date = DateTime::from_timestamp(i64::from(days) * 86_400, 0)
        .unwrap_or_default()
        .date_naive();
    let _ = write!(
        buf,
        "{:04}-{:02}-{:02}",
        date.year(),
        date.month(),
        date.day()
    );
}

fn push_time(buf: &mut String, nanos: i64) {
    let seconds = nanos / 1_000_000_000;
    let _ = write!(
        buf,
        "{:02}:{:02}:{:02}",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    );
}

fn push_datetime(buf: &mut String, unit: TimeUnit, value: i64) {
    let datetime = match unit {
        TimeUnit::Second => DateTime::from_timestamp(value, 0).unwrap_or_default(),
        TimeUnit::Millisecond => DateTime::from_timestamp_millis(value).unwrap_or_default(),
        TimeUnit::Microsecond => DateTime::from_timestamp_micros(value).unwrap_or_default(),
        TimeUnit::Nanosecond => DateTime::from_timestamp_nanos(value),
    };
    let _ = write!(
        buf,
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        datetime.year(),
        datetime.month(),
        datetime.day(),
        datetime.hour(),
        datetime.minute(),
        datetime.second()
    );
}

fn push_interval(buf: &mut String, months: i32, days: i32, nanos: i64) {
    let mut empty = true;
    for (n, unit) in [(months / 12, "year"), (months % 12, "month"), (days, "day")] {
        if n != 0 {
            if !empty {
                push_display(buf, ' ');
            }
            let _ = write!(buf, "{n} {unit}{}", if n.abs() == 1 { "" } else { "s" });
            empty = false;
        }
    }
    if nanos != 0 || empty {
        if !empty {
            push_display(buf, ' ');
        }
        if nanos < 0 {
            push_display(buf, '-');
        }
        push_time(buf, nanos.saturating_abs());
    }
}

fn to_nanos(unit: TimeUnit, value: i64) -> i64 {
    match unit {
        TimeUnit::Second => value.saturating_mul(1_000_000_000),
        TimeUnit::Millisecond => value.saturating_mul(1_000_000),
        TimeUnit::Microsecond => value.saturating_mul(1_000),
        TimeUnit::Nanosecond => value,
    }
}

fn enum_str<'a>(dict: EnumType<'a>, idx: usize) -> &'a str {
    let (values, key) = match dict {
        EnumType::UInt8(arr) => (arr.values(), arr.key(idx)),
        EnumType::UInt16(arr) => (arr.values(), arr.key(idx)),
        EnumType::UInt32(arr) => (arr.values(), arr.key(idx)),
    };
    match (values.as_any().downcast_ref::<StringArray>(), key) {
        (Some(values), Some(key)) => values.value(key),
        _ => "",
    }
}

fn list_len(list: ListType, idx: usize) -> i64 {
    match list {
        ListType::Regular(arr) => i64::from(arr.value_length(idx)),
        ListType::Large(arr) => arr.value_length(idx),
    }
}

#[derive(Debug, Clone)]
pub struct Fetcher {
    query: Query,
    rows: Option<Range<usize>>,
    columns: Option<Range<usize>>,
    stream_size: Option<NonZeroUsize>,
}

impl Fetcher {
    pub fn new(query: Query) -> Self {
        Self {
            query,
            rows: None,
            columns: None,
            stream_size: None,
        }
    }

    pub fn with_rows(mut self, rows: Range<usize>) -> Self {
        self.rows = Some(rows);
        self
    }

    pub fn with_columns(mut self, columns: Range<usize>) -> Self {
        self.columns = Some(columns);
        self
    }

    pub fn with_stream_size(mut self, values: NonZeroUsize) -> Self {
        self.stream_size = Some(values);
        self
    }

    pub fn run(&self) -> Receiver<TableSlice> {
        let this = self.clone();
        let (send, recv) = channel();
        submit(move |db| {
            if let Err(err) = this.fetch(db, |slice| send.send(Ok(slice))) {
                send.send(Err(err));
            }
        });
        recv
    }

    fn fetch(&self, db: &Database, mut emit: impl FnMut(TableSlice)) -> AppResult<()> {
        let stream_size = self.stream_size.map(NonZeroUsize::get);
        let sql = self.query.as_str();
        let (sql, params, first_row) = match &self.rows {
            Some(rows) => (
                format!("SELECT * FROM ({sql}) LIMIT ? OFFSET ?"),
                vec![
                    Value::UBigInt(u64::try_from(rows.len())?),
                    Value::UBigInt(u64::try_from(rows.start)?),
                ],
                rows.start,
            ),
            None => (sql.to_owned(), Vec::new(), 0),
        };
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query(duckdb::params_from_iter(params))?;
        let columns = match &self.columns {
            Some(range) => {
                let column_count = rows.column_count();
                range.start.min(column_count)..range.end.min(column_count)
            }
            None => 0..rows.column_count(),
        };
        let columns = columns
            .map(|col| {
                (
                    col,
                    rows.column_type(col).is_ok_and(|dtype| dtype == Type::Null),
                )
            })
            .collect::<Vec<_>>();
        let mut slice = TableSlice::default();
        let mut emitted_atleast_once = false;
        let mut row_idx = first_row;
        while let Some(row) = rows.next()? {
            for &(col, null) in &columns {
                let value = if null {
                    ValueRef::Null
                } else {
                    row.get_ref(col)?
                };
                slice.insert(row_idx, col, value);
                if Some(slice.len()) == stream_size {
                    emit(std::mem::take(&mut slice));
                    emitted_atleast_once = true;
                }
            }
            row_idx += 1;
        }
        if !slice.is_empty() || !emitted_atleast_once {
            emit(slice);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{db::DatabaseConfig, ops::Next, queries::Slice};

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
    }

    fn insert(value: ValueRef) -> String {
        let mut pool = TableSlice::default();
        pool.insert(0, 0, value);
        assert_eq!(pool.get(0, 0), Some(pool.buf.as_str()));
        pool.buf
    }

    fn insert_sql(expr: &str) -> String {
        let db = DatabaseConfig::default().open_in_memory().unwrap();
        let mut stmt = db.prepare(&format!("SELECT {expr}")).unwrap();
        let mut rows = stmt.query([]).unwrap();
        let row = rows.next().unwrap().unwrap();
        insert(row.get_ref(0).unwrap())
    }

    #[test]
    fn scalars() {
        assert_eq!(insert(ValueRef::Int(42)), "42");
        assert_eq!(insert(ValueRef::UHugeInt(u128::MAX)), u128::MAX.to_string());
        assert_eq!(insert(ValueRef::Boolean(true)), "true");
        assert_eq!(insert_sql("12.50::DECIMAL(4, 2)"), "12.50");
        assert_eq!(insert_sql("DATE '2024-03-05'"), "2024-03-05");
        assert_eq!(insert_sql("TIME '04:05:06'"), "04:05:06");
        assert_eq!(
            insert_sql("TIMESTAMP '2024-03-05 04:05:06'"),
            "2024-03-05 04:05:06"
        );
        assert_eq!(
            insert_sql("INTERVAL '1 year 2 months 3 days 04:05:06'"),
            "1 year 2 months 3 days 04:05:06"
        );
    }

    #[test]
    fn null_is_empty() {
        assert_eq!(insert(ValueRef::Null), "");
    }

    #[test]
    fn text_keeps_the_first_line_untabbed() {
        assert_eq!(insert(ValueRef::Text(b"first\tline\nsecond")), "first line");
        assert_eq!(insert(ValueRef::Text(b"a\r\nb")), "a");
        assert_eq!(insert(ValueRef::Text(b"single")), "single");
    }

    #[test]
    fn enums() {
        assert_eq!(insert_sql("'x'::ENUM ('x', 'y')"), "x");
    }

    #[test]
    fn blobs_show_their_size() {
        assert_eq!(insert(ValueRef::Blob(&[0xde, 0xad])), "[2 bytes]");
    }

    #[test]
    fn composites_show_their_size() {
        assert_eq!(insert_sql("[1, 2, 3]"), "[3 items]");
        assert_eq!(insert_sql("[1, 2]::INTEGER[2]"), "[2 items]");
        assert_eq!(insert_sql("{'a': 1, 'b': 'x'}"), "{2 fields}");
        assert_eq!(insert_sql("MAP {'k': 1}"), "{1 entries}");
    }

    #[test]
    fn unions_show_their_value() {
        assert_eq!(insert_sql("union_value(n := 5)"), "5");
    }

    #[test]
    fn pool_returns_pushed_values() {
        let mut pool = TableSlice::default();
        pool.insert(0, 0, ValueRef::Int(7));
        pool.insert(0, 1, ValueRef::Text(b"a\nb"));
        pool.insert(1, 0, ValueRef::Blob(&[1]));
        assert_eq!(pool.get(0, 0), Some("7"));
        assert_eq!(pool.get(0, 1), Some("a"));
        assert_eq!(pool.get(1, 0), Some("[1 bytes]"));
        assert_eq!(pool.get(2, 0), None);
        assert_eq!(pool.len(), 3);
    }

    #[test]
    fn push_value_reports_overwrites() {
        let mut pool = TableSlice::default();
        assert!(!pool.insert(0, 0, ValueRef::Int(1)));
        assert!(pool.insert(0, 0, ValueRef::Int(2)));
        assert_eq!(pool.get(0, 0), Some("2"));
    }

    #[test]
    fn merge_keeps_spans_valid() {
        let mut a = TableSlice::default();
        a.insert(0, 0, ValueRef::Text(b"left"));
        let mut b = TableSlice::default();
        b.insert(1, 0, ValueRef::Text(b"right\nside"));
        a.merge(b);
        assert_eq!(a.get(0, 0), Some("left"));
        assert_eq!(a.get(1, 0), Some("right"));
    }

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    impl Fetcher {
        fn slices(&self, db: &Database) -> AppResult<Vec<TableSlice>> {
            let mut slices = Vec::new();
            self.fetch(db, |slice| slices.push(slice))?;
            Ok(slices)
        }

        fn slice(&self, db: &Database) -> AppResult<TableSlice> {
            let mut slices = self.slices(db)?;
            assert_eq!(slices.len(), 1);
            Ok(slices.remove(0))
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
    fn columns_are_formatted_by_type() {
        let pool = Fetcher::new(query(
            "SELECT 1 AS a, 'x' AS b, 2.5 AS c, DATE '2024-03-05' AS d, [1, 2] AS e",
        ))
        .slice(&db())
        .unwrap();
        assert_eq!(pool.get(0, 0), Some("1"));
        assert_eq!(pool.get(0, 1), Some("x"));
        assert_eq!(pool.get(0, 2), Some("2.5"));
        assert_eq!(pool.get(0, 3), Some("2024-03-05"));
        assert_eq!(pool.get(0, 4), Some("[2 items]"));
    }

    #[test]
    fn values_are_stored_by_row_and_column() {
        let pool = Fetcher::new(query("SELECT range AS n, range * 10 AS m FROM range(3)"))
            .slice(&db())
            .unwrap();
        assert_eq!(pool.len(), 6);
        assert_eq!(pool.get(2, 0), Some("2"));
        assert_eq!(pool.get(2, 1), Some("20"));
        assert_eq!(pool.get(3, 0), None);
    }

    #[test]
    fn positions_list_every_stored_cell() {
        let pool = Fetcher::new(query("SELECT range AS n, range * 10 AS m FROM range(2)"))
            .with_columns(1..2)
            .slice(&db())
            .unwrap();
        assert_eq!(pool.positions().collect::<Vec<_>>(), vec![(0, 1), (1, 1)]);
    }

    #[test]
    fn nulls_are_empty() {
        let pool = Fetcher::new(query("SELECT NULL::INTEGER AS a, 1 AS b"))
            .slice(&db())
            .unwrap();
        assert_eq!(pool.len(), 2);
        assert_eq!(pool.get(0, 0), Some(""));
        assert_eq!(pool.get(0, 1), Some("1"));
    }

    #[test]
    fn null_typed_columns_are_empty() {
        let pool = Fetcher::new(query("SELECT NULL AS a, 1 AS b"))
            .slice(&db())
            .unwrap();
        assert_eq!(pool.len(), 2);
        assert_eq!(pool.get(0, 0), Some(""));
        assert_eq!(pool.get(0, 1), Some("1"));
    }

    #[test]
    fn columns_keep_absolute_column_numbers() {
        let pool = Fetcher::new(query("SELECT 0 AS a, 1 AS b, 2 AS c, 3 AS d"))
            .with_columns(1..3)
            .slice(&db())
            .unwrap();
        assert_eq!(pool.len(), 2);
        assert_eq!(pool.get(0, 0), None);
        assert_eq!(pool.get(0, 1), Some("1"));
        assert_eq!(pool.get(0, 2), Some("2"));
        assert_eq!(pool.get(0, 3), None);
    }

    #[test]
    fn columns_past_the_end_are_clamped() {
        let pool = Fetcher::new(query("SELECT 0 AS a, 1 AS b"))
            .with_columns(1..10)
            .slice(&db())
            .unwrap();
        assert_eq!(pool.len(), 1);
        assert_eq!(pool.get(0, 1), Some("1"));

        let pool = Fetcher::new(query("SELECT 0 AS a, 1 AS b"))
            .with_columns(5..10)
            .slice(&db())
            .unwrap();
        assert!(pool.is_empty());
    }

    #[test]
    fn values_display_on_one_line() {
        use crate::sql::db::Value;
        assert_eq!(Value::Null.to_string(), "");
        assert_eq!(Value::Boolean(true).to_string(), "true");
        assert_eq!(Value::Text("a\tb\nc".to_owned()).to_string(), "a b");
        assert_eq!(Value::Date32(1).to_string(), "1970-01-02");
        assert_eq!(
            Value::List(vec![Value::Int(1), Value::Int(2)]).to_string(),
            "[1, 2]"
        );
    }

    #[test]
    fn rows_keep_absolute_row_numbers() {
        let pool = Fetcher::new(query("SELECT range AS a, range * 10 AS b FROM range(10)"))
            .with_rows(3..5)
            .slice(&db())
            .unwrap();
        assert_eq!(pool.len(), 4);
        assert_eq!(pool.get(2, 0), None);
        assert_eq!(pool.get(3, 0), Some("3"));
        assert_eq!(pool.get(4, 1), Some("40"));
        assert_eq!(pool.get(5, 0), None);
    }

    #[test]
    fn rows_past_the_end_are_clamped() {
        let pool = Fetcher::new(query("SELECT range AS a FROM range(3)"))
            .with_rows(1..10)
            .slice(&db())
            .unwrap();
        assert_eq!(pool.len(), 2);
        assert_eq!(pool.get(2, 0), Some("2"));

        let pool = Fetcher::new(query("SELECT range AS a FROM range(3)"))
            .with_rows(5..10)
            .slice(&db())
            .unwrap();
        assert!(pool.is_empty());
    }

    #[test]
    fn rows_keep_the_source_order() {
        let pool = Fetcher::new(query("SELECT range AS a FROM range(10) ORDER BY a DESC"))
            .with_rows(3..5)
            .slice(&db())
            .unwrap();
        assert_eq!(pool.get(3, 0), Some("6"));
        assert_eq!(pool.get(4, 0), Some("5"));
    }

    #[test]
    fn rows_and_columns_keep_absolute_positions() {
        let pool = Fetcher::new(query("SELECT range AS a, range * 10 AS b FROM range(10)"))
            .with_rows(3..5)
            .with_columns(1..2)
            .slice(&db())
            .unwrap();
        assert_eq!(pool.positions().collect::<Vec<_>>(), vec![(3, 1), (4, 1)]);
        assert_eq!(pool.get(3, 1), Some("30"));
        assert_eq!(pool.get(4, 1), Some("40"));
    }

    #[test]
    fn columns_and_rows_combine() {
        let pool = Fetcher::new(
            Slice::new()
                .with_offset(2)
                .with_limit(2)
                .build(&query("SELECT range AS a, range * 10 AS b FROM range(5)"))
                .unwrap(),
        )
        .with_columns(1..2)
        .slice(&db())
        .unwrap();
        assert_eq!(pool.len(), 2);
        assert_eq!(pool.get(0, 1), Some("20"));
        assert_eq!(pool.get(1, 1), Some("30"));
        assert_eq!(pool.get(0, 0), None);
    }

    #[test]
    fn empty_result_is_an_empty_pool() {
        let pool = Fetcher::new(query("SELECT 1 WHERE false"))
            .slice(&db())
            .unwrap();
        assert!(pool.is_empty());
    }

    #[test]
    fn stream_size_splits_values_into_slices() {
        let slices = Fetcher::new(query("SELECT range AS a, range * 10 AS b FROM range(3)"))
            .with_stream_size(NonZeroUsize::new(4).unwrap())
            .slices(&db())
            .unwrap();
        assert_eq!(
            slices.iter().map(TableSlice::len).collect::<Vec<_>>(),
            [4, 2]
        );
        assert_eq!(slices[0].get(1, 1), Some("10"));
        assert_eq!(slices[1].get(2, 0), Some("2"));
        assert_eq!(slices[1].get(2, 1), Some("20"));
    }

    #[test]
    fn slices_may_split_a_row() {
        let slices = Fetcher::new(query("SELECT 1 AS a, 2 AS b, 3 AS c"))
            .with_stream_size(NonZeroUsize::new(2).unwrap())
            .slices(&db())
            .unwrap();
        assert_eq!(slices.len(), 2);
        assert_eq!(slices[0].get(0, 1), Some("2"));
        assert_eq!(slices[1].get(0, 2), Some("3"));
    }

    #[test]
    fn exact_multiple_has_no_trailing_slice() {
        let slices = Fetcher::new(query("SELECT range AS a, range AS b FROM range(2)"))
            .with_stream_size(NonZeroUsize::new(2).unwrap())
            .slices(&db())
            .unwrap();
        assert_eq!(slices.len(), 2);
    }

    #[test]
    fn slices_keep_absolute_positions() {
        let slices = Fetcher::new(
            Slice::new()
                .with_offset(3)
                .with_limit(2)
                .build(&query(
                    "SELECT range AS a, range * 10 AS b, 0 AS c FROM range(10)",
                ))
                .unwrap(),
        )
        .with_columns(0..2)
        .with_stream_size(NonZeroUsize::new(3).unwrap())
        .slices(&db())
        .unwrap();
        assert_eq!(slices.len(), 2);
        assert_eq!(slices[0].get(0, 0), Some("3"));
        assert_eq!(slices[0].get(1, 0), Some("4"));
        assert_eq!(slices[1].get(1, 1), Some("40"));
    }

    #[test]
    fn empty_result_sends_one_empty_slice() {
        let slices = Fetcher::new(query("SELECT 1 WHERE false"))
            .with_stream_size(NonZeroUsize::new(2).unwrap())
            .slices(&db())
            .unwrap();
        assert_eq!(slices.len(), 1);
        assert!(slices[0].is_empty());
    }

    #[test]
    fn run_sends_every_slice_through_the_worker() {
        let recv = Fetcher::new(query("SELECT range FROM range(5)"))
            .with_stream_size(NonZeroUsize::new(2).unwrap())
            .run();
        let mut lens = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match recv.recv() {
                Next::Value(slice) => lens.push(slice.unwrap().len()),
                Next::Done => break,
                Next::Empty if Instant::now() > deadline => panic!("timed out waiting for slices"),
                Next::Empty => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        assert_eq!(lens, [2, 2, 1]);
    }

    #[test]
    fn run_returns_the_pool_through_the_worker() {
        let pool = wait(&Fetcher::new(query("SELECT 'hello'")).run()).unwrap();
        assert_eq!(pool.get(0, 0), Some("hello"));
    }
}
