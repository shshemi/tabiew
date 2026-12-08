use anyhow::anyhow;

use crate::AppResult;
use crate::sql::db::Query;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    condition: String,
}

impl Filter {
    pub fn new(condition: impl Into<String>) -> Self {
        Self {
            condition: condition.into(),
        }
    }

    pub fn build(&self, query: &Query) -> AppResult<Query> {
        match self.condition.trim() {
            "" => Err(anyhow!("filter condition is empty")),
            condition => Query::new(format!(
                "SELECT * FROM ({}\n) WHERE ({condition}\n)",
                query.as_str()
            )),
        }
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
        let mut stmt = db.prepare(query.as_str()).unwrap();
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

    const SOURCE: &str = "SELECT range AS n FROM range(10)";

    #[test]
    fn build_wraps_the_query_in_a_where_clause() {
        assert_eq!(
            Filter::new("a > 1")
                .build(&query("SELECT 1 AS a"))
                .unwrap()
                .as_str(),
            "SELECT * FROM (SELECT 1 AS a\n) WHERE (a > 1\n)"
        );
    }

    #[test]
    fn build_keeps_matching_rows() {
        let filtered = Filter::new("n % 3 = 0 AND n > 0")
            .build(&query(SOURCE))
            .unwrap();
        assert_eq!(numbers(&db(), &filtered), [3, 6, 9]);
    }

    #[test]
    fn trailing_line_comments_do_not_swallow_the_clause() {
        let filtered = Filter::new("n < 2 -- small ones")
            .build(&query(SOURCE))
            .unwrap();
        assert_eq!(numbers(&db(), &filtered), [0, 1]);
    }

    #[test]
    fn empty_condition_fails() {
        assert!(Filter::new("  ").build(&query(SOURCE)).is_err());
    }

    #[test]
    fn extra_statements_fail() {
        assert!(
            Filter::new("true); DROP TABLE t; SELECT (1")
                .build(&query(SOURCE))
                .is_err()
        );
    }

    #[test]
    fn invalid_condition_fails() {
        assert!(Filter::new("n >").build(&query(SOURCE)).is_err());
    }
}
