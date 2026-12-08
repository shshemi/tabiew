use anyhow::anyhow;

use crate::AppResult;
use crate::sql::db::Query;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Select {
    columns: String,
}

impl Select {
    pub fn new(columns: impl Into<String>) -> Self {
        Self {
            columns: columns.into(),
        }
    }

    pub fn build(&self, query: &Query) -> AppResult<Query> {
        match self.columns.trim() {
            "" => Err(anyhow!("selected columns are empty")),
            columns => Query::new(format!("SELECT {columns}\nFROM ({}\n)", query.as_str())),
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

    fn texts(db: &Database, sql: &str) -> Vec<String> {
        let mut stmt = db.prepare(sql).unwrap();
        let mut rows = stmt.query([]).unwrap();
        let mut texts = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            texts.push(match row.get_ref(0).unwrap() {
                ValueRef::Null => "NULL".to_owned(),
                ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                other => panic!("expected text, got {other:?}"),
            });
        }
        texts
    }

    fn columns(db: &Database, query: &Query) -> Vec<String> {
        texts(
            db,
            &format!(
                "SELECT string_agg(column_name, ',') FROM (DESCRIBE {})",
                query.as_str()
            ),
        )
    }

    const SOURCE: &str = "SELECT * FROM (VALUES (10, 2, 'x'), (9, 3, 'y')) t(price, area, name)";

    #[test]
    fn build_wraps_the_query_in_a_select_list() {
        assert_eq!(
            Select::new("a")
                .build(&query("SELECT 1 AS a"))
                .unwrap()
                .as_str(),
            "SELECT a\nFROM (SELECT 1 AS a\n)"
        );
    }

    #[test]
    fn build_keeps_the_listed_columns_in_order() {
        let selected = Select::new("name, price").build(&query(SOURCE)).unwrap();
        assert_eq!(columns(&db(), &selected), ["name,price"]);
    }

    #[test]
    fn build_allows_expressions_and_aliases() {
        let db = db();
        let selected = Select::new("name, price / area AS per_area")
            .build(&query(SOURCE))
            .unwrap();
        assert_eq!(columns(&db, &selected), ["name,per_area"]);
        assert_eq!(
            texts(
                &db,
                &format!("SELECT per_area::VARCHAR FROM ({})", selected.as_str())
            ),
            ["5.0", "3.0"]
        );
    }

    #[test]
    fn line_comments_do_not_swallow_the_source() {
        let selected = Select::new("name -- just names")
            .build(&query(SOURCE))
            .unwrap();
        assert_eq!(columns(&db(), &selected), ["name"]);
    }

    #[test]
    fn empty_columns_fail() {
        assert!(Select::new(" ").build(&query(SOURCE)).is_err());
    }

    #[test]
    fn extra_statements_fail() {
        assert!(
            Select::new("1; DROP TABLE t; SELECT 1")
                .build(&query(SOURCE))
                .is_err()
        );
    }
}
