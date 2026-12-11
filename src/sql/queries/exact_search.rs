use crate::AppResult;
use crate::sql::{db::Query, queries::util::quote_literal};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactSearch {
    pattern: String,
}

impl ExactSearch {
    pub fn new(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
        }
    }

    pub fn build(&self, query: &Query) -> AppResult<Query> {
        Query::new(&format!(
            "SELECT * FROM ({}) WHERE contains(concat_ws(chr(0), *COLUMNS(*)), {})",
            query.as_str(),
            quote_literal(&self.pattern)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::db::{Database, DatabaseConfig, ValueRef};

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
    }

    fn numbers(db: &Database, query: &Query) -> Vec<i64> {
        let mut stmt = db
            .prepare(&format!("SELECT n::BIGINT FROM ({})", query.as_str()))
            .unwrap();
        let mut rows = stmt.query([]).unwrap();
        let mut values = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            match row.get_ref(0).unwrap() {
                ValueRef::BigInt(n) => values.push(n),
                other => panic!("unexpected value: {other:?}"),
            }
        }
        values
    }

    fn search(sql: &str, pattern: &str) -> Vec<i64> {
        numbers(
            &db(),
            &ExactSearch::new(pattern).build(&query(sql)).unwrap(),
        )
    }

    const FRUITS: &str = "SELECT * FROM (VALUES \
        (1, 'apple', NULL), \
        (2, 'pear', 'xapx'), \
        (3, 'kiwi', NULL), \
        (42, NULL, 'Apple')) v(n, s, z)";

    #[test]
    fn build_wraps_the_source_query() {
        assert_eq!(
            ExactSearch::new("x")
                .build(&query("SELECT 1 AS a"))
                .unwrap()
                .as_str(),
            "SELECT * FROM (SELECT 1 AS a) WHERE contains(concat_ws(chr(0), UNPACK(COLUMNS(*))), 'x')"
        );
    }

    #[test]
    fn matches_any_column() {
        assert_eq!(search(FRUITS, "ap"), [1, 2]);
    }

    #[test]
    fn numbers_match_by_text() {
        assert_eq!(search(FRUITS, "4"), [42]);
    }

    #[test]
    fn matching_is_case_sensitive() {
        assert_eq!(search(FRUITS, "Apple"), [42]);
    }

    #[test]
    fn matches_do_not_span_columns() {
        assert_eq!(search(FRUITS, "1apple"), Vec::<i64>::new());
        assert_eq!(search(FRUITS, "applexapx"), Vec::<i64>::new());
    }

    #[test]
    fn empty_pattern_matches_every_row() {
        assert_eq!(search(FRUITS, ""), [1, 2, 3, 42]);
    }

    #[test]
    fn no_matches_return_no_rows() {
        assert_eq!(search(FRUITS, "banana"), Vec::<i64>::new());
    }

    #[test]
    fn quotes_in_the_pattern_are_literal() {
        assert_eq!(
            search(
                "SELECT * FROM (VALUES (1, 'it''s'), (2, 'its')) v(n, s)",
                "it's"
            ),
            [1]
        );
    }

    #[test]
    fn source_ending_in_a_line_comment_is_wrapped() {
        assert_eq!(search(&format!("{FRUITS} -- fruits"), "kiwi"), [3]);
    }
}
