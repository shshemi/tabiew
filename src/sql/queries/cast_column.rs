use crate::AppResult;
use crate::sql::{
    db::{Query, Type},
    queries::util::quote_ident,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastColumn {
    column: String,
    target: Type,
}

impl CastColumn {
    pub fn new(column: impl Into<String>, target: Type) -> Self {
        Self {
            column: column.into(),
            target,
        }
    }

    pub fn build(&self, query: &Query) -> AppResult<Query> {
        let column = quote_ident(&self.column);
        Query::new(format!(
            "SELECT * REPLACE (TRY_CAST({column} AS {}) AS {column}) FROM ({}\n)",
            self.target.to_sql()?,
            query.as_str()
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

    const SOURCE: &str =
        "SELECT * FROM (VALUES ('1', 'x'), ('22', 'y'), ('oops', 'z'), (NULL, 'w')) t(a, b)";

    #[test]
    fn build_replaces_the_column_in_a_derived_table() {
        assert_eq!(
            CastColumn::new("a", Type::BigInt)
                .build(&query("SELECT 1 AS a"))
                .unwrap()
                .as_str(),
            "SELECT * REPLACE (TRY_CAST(\"a\" AS BIGINT) AS \"a\") FROM (SELECT 1 AS a\n)"
        );
    }

    #[test]
    fn build_changes_the_column_type() {
        let cast = CastColumn::new("a", Type::BigInt)
            .build(&query(SOURCE))
            .unwrap();
        assert_eq!(
            texts(
                &db(),
                &format!("SELECT DISTINCT typeof(a) FROM ({})", cast.as_str())
            ),
            vec!["BIGINT"]
        );
    }

    #[test]
    fn build_turns_values_that_do_not_convert_into_null() {
        let cast = CastColumn::new("a", Type::BigInt)
            .build(&query(SOURCE))
            .unwrap();
        assert_eq!(
            texts(
                &db(),
                &format!("SELECT a::VARCHAR FROM ({})", cast.as_str())
            ),
            vec!["1", "22", "NULL", "NULL"]
        );
    }

    #[test]
    fn build_keeps_other_columns_and_their_order() {
        let db = db();
        let cast = CastColumn::new("a", Type::BigInt)
            .build(&query(SOURCE))
            .unwrap();
        assert_eq!(
            texts(
                &db,
                &format!(
                    "SELECT string_agg(column_name, ',') FROM (DESCRIBE {})",
                    cast.as_str()
                )
            ),
            vec!["a,b"]
        );
        assert_eq!(
            texts(&db, &format!("SELECT b FROM ({})", cast.as_str())),
            vec!["x", "y", "z", "w"]
        );
    }

    #[test]
    fn build_supports_the_common_target_types() {
        let db = db();
        for (target, value, expected) in [
            (Type::Boolean, "true", "BOOLEAN"),
            (Type::Date32, "2024-01-31", "DATE"),
            (Type::Timestamp, "2024-01-31 10:20:30", "TIMESTAMP"),
            (Type::Double, "1.5", "DOUBLE"),
            (Type::BigInt, "7", "BIGINT"),
            (Type::Text, "abc", "VARCHAR"),
        ] {
            let cast = CastColumn::new("a", target)
                .build(&query(&format!("SELECT '{value}' AS a")))
                .unwrap();
            assert_eq!(
                texts(
                    &db,
                    &format!(
                        "SELECT typeof(a) || ':' || a::VARCHAR FROM ({})",
                        cast.as_str()
                    )
                ),
                vec![format!("{expected}:{value}")]
            );
        }
    }

    #[test]
    fn build_can_be_chained() {
        let first = CastColumn::new("a", Type::BigInt)
            .build(&query("SELECT '1' AS a, '2.5' AS b"))
            .unwrap();
        let second = CastColumn::new("b", Type::Double).build(&first).unwrap();
        assert_eq!(
            texts(
                &db(),
                &format!(
                    "SELECT typeof(a) || ',' || typeof(b) FROM ({})",
                    second.as_str()
                )
            ),
            vec!["BIGINT,DOUBLE"]
        );
    }

    #[test]
    fn build_to_a_type_without_a_name_fails() {
        assert!(
            CastColumn::new("a", Type::Any)
                .build(&query(SOURCE))
                .is_err()
        );
    }

    #[test]
    fn missing_column_fails_when_prepared() {
        let cast = CastColumn::new("missing", Type::BigInt)
            .build(&query(SOURCE))
            .unwrap();
        assert!(db().prepare(cast.as_str()).is_err());
    }

    #[test]
    fn build_quotes_the_column() {
        let cast = CastColumn::new("we\"ird", Type::BigInt)
            .build(&query("SELECT '3' AS \"we\"\"ird\""))
            .unwrap();
        assert_eq!(
            texts(
                &db(),
                &format!("SELECT \"we\"\"ird\"::VARCHAR FROM ({})", cast.as_str())
            ),
            vec!["3"]
        );
    }
}
