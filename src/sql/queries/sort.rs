use anyhow::anyhow;

use crate::AppResult;
use crate::sql::db::Query;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sort {
    order_by: String,
}

impl Sort {
    pub fn new(order_by: impl Into<String>) -> Self {
        Self {
            order_by: order_by.into(),
        }
    }

    pub fn build(&self, query: &Query) -> AppResult<Query> {
        match self.order_by.trim() {
            "" => Err(anyhow!("sort order is empty")),
            order_by => Query::new(format!(
                "SELECT * FROM ({}\n) ORDER BY {order_by}",
                query.as_str()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::{
        db::{Database, DatabaseConfig, ValueRef},
        queries::Slice,
    };

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
    }

    fn numbers(db: &Database, query: &Query, col: usize) -> Vec<i64> {
        let mut stmt = db.prepare(query.as_str()).unwrap();
        let mut rows = stmt.query([]).unwrap();
        let mut values = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            match row.get_ref(col).unwrap() {
                ValueRef::BigInt(n) => values.push(n),
                other => panic!("unexpected value: {other:?}"),
            }
        }
        values
    }

    const SOURCE: &str = "SELECT range AS n, range % 2 AS parity FROM range(6)";

    #[test]
    fn build_wraps_the_query_in_an_order_by_clause() {
        assert_eq!(
            Sort::new("a DESC")
                .build(&query("SELECT 1 AS a"))
                .unwrap()
                .as_str(),
            "SELECT * FROM (SELECT 1 AS a\n) ORDER BY a DESC"
        );
    }

    #[test]
    fn build_sorts_rows() {
        let sorted = Sort::new("n DESC").build(&query(SOURCE)).unwrap();
        assert_eq!(numbers(&db(), &sorted, 0), [5, 4, 3, 2, 1, 0]);
    }

    #[test]
    fn build_sorts_by_several_columns() {
        let sorted = Sort::new("parity, n DESC").build(&query(SOURCE)).unwrap();
        assert_eq!(numbers(&db(), &sorted, 0), [4, 2, 0, 5, 3, 1]);
    }

    #[test]
    fn order_survives_a_slice() {
        let sorted = Sort::new("n DESC").build(&query(SOURCE)).unwrap();
        let sliced = Slice::new()
            .with_offset(1)
            .with_limit(3)
            .build(&sorted)
            .unwrap();
        assert_eq!(numbers(&db(), &sliced, 0), [4, 3, 2]);
    }

    #[test]
    fn trailing_line_comments_are_allowed() {
        let sorted = Sort::new("n DESC -- newest first")
            .build(&query(SOURCE))
            .unwrap();
        let sliced = Slice::new().with_limit(2).build(&sorted).unwrap();
        assert_eq!(numbers(&db(), &sliced, 0), [5, 4]);
    }

    #[test]
    fn empty_order_fails() {
        assert!(Sort::new("").build(&query(SOURCE)).is_err());
    }

    #[test]
    fn extra_statements_fail() {
        assert!(Sort::new("n; DROP TABLE t").build(&query(SOURCE)).is_err());
    }
}
