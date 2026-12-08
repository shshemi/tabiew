use crate::AppResult;
use crate::sql::db::Query;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Slice {
    offset: Option<u64>,
    limit: Option<u64>,
}

impl Slice {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_offset(mut self, offset: u64) -> Self {
        self.offset = Some(offset);
        self
    }

    pub fn with_limit(mut self, limit: u64) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn build(&self, query: &Query) -> AppResult<Query> {
        let sql = query.as_str();
        Query::new(match (self.limit, self.offset) {
            (Some(limit), Some(offset)) => {
                format!("SELECT * FROM ({sql}\n) LIMIT {limit} OFFSET {offset}")
            }
            (Some(limit), None) => format!("SELECT * FROM ({sql}\n) LIMIT {limit}"),
            (None, Some(offset)) => format!("SELECT * FROM ({sql}\n) OFFSET {offset}"),
            (None, None) => format!("SELECT * FROM ({sql}\n)"),
        })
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

    #[test]
    fn build_wraps_the_query() {
        let source = query("SELECT * FROM t;");
        assert_eq!(
            Slice::new().build(&source).unwrap().as_str(),
            "SELECT * FROM (SELECT * FROM t\n)"
        );
        assert_eq!(
            Slice::new().with_limit(5).build(&source).unwrap().as_str(),
            "SELECT * FROM (SELECT * FROM t\n) LIMIT 5"
        );
        assert_eq!(
            Slice::new().with_offset(3).build(&source).unwrap().as_str(),
            "SELECT * FROM (SELECT * FROM t\n) OFFSET 3"
        );
        assert_eq!(
            Slice::new()
                .with_offset(3)
                .with_limit(5)
                .build(&source)
                .unwrap()
                .as_str(),
            "SELECT * FROM (SELECT * FROM t\n) LIMIT 5 OFFSET 3"
        );
    }

    #[test]
    fn build_selects_rows() {
        let db = db();
        let source = query("SELECT range FROM range(10)");
        assert_eq!(
            numbers(
                &db,
                &Slice::new()
                    .with_offset(3)
                    .with_limit(2)
                    .build(&source)
                    .unwrap()
            ),
            [3, 4]
        );
        assert_eq!(
            numbers(&db, &Slice::new().with_limit(2).build(&source).unwrap()),
            [0, 1]
        );
        assert_eq!(
            numbers(&db, &Slice::new().with_offset(8).build(&source).unwrap()),
            [8, 9]
        );
        assert_eq!(
            numbers(&db, &Slice::new().with_offset(20).build(&source).unwrap()),
            Vec::<i64>::new()
        );
    }

    #[test]
    fn source_ending_in_a_line_comment_is_wrapped() {
        let sliced = Slice::new()
            .with_limit(1)
            .build(&query("SELECT range FROM range(10) -- all of them"))
            .unwrap();
        assert_eq!(numbers(&db(), &sliced), [0]);
    }

    #[test]
    fn default_is_new() {
        assert_eq!(Slice::default(), Slice::new());
    }
}
