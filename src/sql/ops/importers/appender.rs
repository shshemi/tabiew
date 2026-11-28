use crate::{
    AppResult,
    sql::{
        db::{Database, Value},
        ops::{
            fetchers::schema::Schema,
            reply::{Receiver, channel},
            util::quote_ident,
        },
        worker::submit,
    },
};

#[derive(Debug, Clone, Default)]
pub(super) struct Appender {}

impl Appender {
    pub(super) fn new() -> Self {
        Self {}
    }

    pub(super) fn run(&self, source: impl Source) -> Receiver<()> {
        let this = self.clone();
        let (send, recv) = channel();
        submit(move |db| send.send(this.import(db, source)));
        recv
    }

    fn import(&self, db: &mut Database, source: impl Source) -> AppResult<()> {
        db.execute("BEGIN TRANSACTION", [])?;
        match self.append(db, source) {
            Ok(()) => {
                db.execute("COMMIT", [])?;
                Ok(())
            }
            Err(err) => {
                db.execute("ROLLBACK", [])?;
                Err(err)
            }
        }
    }

    fn append(&self, db: &Database, source: impl Source) -> AppResult<()> {
        for table in source.tables() {
            let table = table?;
            db.execute(&create_table_sql(table.name(), table.schema())?, [])?;

            let name = table.name().to_owned();
            let mut appender = db.appender(&name)?;
            for row in table.rows() {
                appender.append_row(row?)?;
            }
            appender.flush()?;
        }
        Ok(())
    }
}

fn create_table_sql(name: &str, schema: &Schema) -> AppResult<String> {
    let mut sql = format!("CREATE TABLE {} (", quote_ident(name));
    for (idx, (column, dtype)) in schema.iter().enumerate() {
        if idx > 0 {
            sql.push_str(", ");
        }
        sql.push_str(&quote_ident(column));
        sql.push(' ');
        sql.push_str(&dtype.to_sql()?);
    }
    sql.push(')');
    Ok(sql)
}

pub(super) trait Source: Send + 'static {
    type Item: Table;

    fn tables(self) -> impl Iterator<Item = AppResult<Self::Item>>;
}

pub(super) trait Table {
    fn name(&self) -> &str;

    fn schema(&self) -> &Schema;

    fn rows(self) -> impl Iterator<Item = AppResult<Row>>;
}

pub(super) type Row = Vec<Value>;

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use anyhow::anyhow;

    use super::*;
    use crate::sql::{
        db::{DatabaseConfig, Type, ValueRef},
        ops::Next,
    };

    struct TestSource {
        tables: Vec<AppResult<TestTable>>,
    }

    struct TestTable {
        name: String,
        schema: Schema,
        rows: Vec<AppResult<Row>>,
    }

    impl Source for TestSource {
        type Item = TestTable;

        fn tables(self) -> impl Iterator<Item = AppResult<Self::Item>> {
            self.tables.into_iter()
        }
    }

    impl Table for TestTable {
        fn name(&self) -> &str {
            &self.name
        }

        fn schema(&self) -> &Schema {
            &self.schema
        }

        fn rows(self) -> impl Iterator<Item = AppResult<Row>> {
            self.rows.into_iter()
        }
    }

    fn table(name: &str, columns: &[(&str, Type)], rows: Vec<AppResult<Row>>) -> TestTable {
        TestTable {
            name: name.to_owned(),
            schema: Schema::new(
                columns
                    .iter()
                    .map(|(name, dtype)| ((*name).to_owned(), dtype.clone()))
                    .collect(),
            ),
            rows,
        }
    }

    fn source(tables: Vec<AppResult<TestTable>>) -> TestSource {
        TestSource { tables }
    }

    fn people() -> TestTable {
        table(
            "people",
            &[
                ("id", Type::BigInt),
                ("name", Type::Text),
                ("score", Type::Double),
            ],
            vec![
                Ok(vec![
                    Value::BigInt(1),
                    Value::Text("ann".into()),
                    Value::Double(1.5),
                ]),
                Ok(vec![Value::BigInt(2), Value::Null, Value::Double(2.5)]),
            ],
        )
    }

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn text(db: &Database, sql: &str) -> String {
        let mut stmt = db.prepare(sql).unwrap();
        let mut rows = stmt.query([]).unwrap();
        let row = rows.next().unwrap().expect("query returned no rows");
        match row.get_ref(0).unwrap() {
            ValueRef::Null => "NULL".to_owned(),
            ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            other => panic!("expected text, got {other:?}"),
        }
    }

    fn table_count(db: &Database) -> String {
        text(db, "SELECT COUNT(*)::VARCHAR FROM duckdb_tables()")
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
    fn create_table_sql_quotes_names_and_types() {
        let schema = Schema::new(vec![
            ("a b".to_owned(), Type::BigInt),
            ("l".to_owned(), Type::List(Box::new(Type::Text))),
        ]);
        assert_eq!(
            create_table_sql("my \"t\"", &schema).unwrap(),
            "CREATE TABLE \"my \"\"t\"\"\" (\"a b\" BIGINT, \"l\" VARCHAR[])"
        );
    }

    #[test]
    fn create_table_sql_rejects_unsupported_types() {
        let schema = Schema::new(vec![("e".to_owned(), Type::Enum)]);
        assert!(create_table_sql("t", &schema).is_err());
    }

    #[test]
    fn rows_are_appended_with_their_types() {
        let mut db = db();
        Appender::new()
            .import(&mut db, source(vec![Ok(people())]))
            .unwrap();
        assert_eq!(
            text(
                &db,
                "SELECT string_agg(type, ',' ORDER BY cid) FROM pragma_table_info('people')"
            ),
            "BIGINT,VARCHAR,DOUBLE"
        );
        assert_eq!(
            text(
                &db,
                "SELECT string_agg(id || ':' || coalesce(name, 'NULL') || ':' || score, ',' ORDER BY id) FROM people"
            ),
            "1:ann:1.5,2:NULL:2.5"
        );
    }

    #[test]
    fn every_table_is_created() {
        let mut db = db();
        let tags = table(
            "tags",
            &[("tag", Type::Text)],
            vec![Ok(vec![Value::Text("x".into())])],
        );
        Appender::new()
            .import(&mut db, source(vec![Ok(people()), Ok(tags)]))
            .unwrap();
        assert_eq!(text(&db, "SELECT count(*)::VARCHAR FROM people"), "2");
        assert_eq!(text(&db, "SELECT tag FROM tags"), "x");
    }

    #[test]
    fn tables_without_rows_are_empty() {
        let mut db = db();
        Appender::new()
            .import(
                &mut db,
                source(vec![Ok(table("empty", &[("a", Type::Int)], vec![]))]),
            )
            .unwrap();
        assert_eq!(text(&db, "SELECT count(*)::VARCHAR FROM empty"), "0");
    }

    #[test]
    fn nested_values_are_appended() {
        let mut db = db();
        let nested = table(
            "nested",
            &[
                ("l", Type::List(Box::new(Type::Int))),
                (
                    "s",
                    Type::Struct(vec![("a".into(), Type::Int), ("b".into(), Type::Text)]),
                ),
            ],
            vec![Ok(vec![
                Value::List(vec![Value::Int(1), Value::Int(2)]),
                Value::Struct(vec![
                    ("a".into(), Value::Int(3)),
                    ("b".into(), Value::Text("x".into())),
                ]),
            ])],
        );
        Appender::new()
            .import(&mut db, source(vec![Ok(nested)]))
            .unwrap();
        assert_eq!(
            text(&db, "SELECT l::VARCHAR || ' ' || s::VARCHAR FROM nested"),
            "[1, 2] {'a': 3, 'b': x}"
        );
    }

    #[test]
    fn names_are_quoted() {
        let mut db = db();
        let odd = table(
            "my \"odd\" table",
            &[("a b", Type::Text)],
            vec![Ok(vec![Value::Text("v".into())])],
        );
        Appender::new()
            .import(&mut db, source(vec![Ok(odd)]))
            .unwrap();
        assert_eq!(
            text(&db, "SELECT \"a b\" FROM \"my \"\"odd\"\" table\""),
            "v"
        );
    }

    #[test]
    fn row_errors_roll_back_every_table() {
        let mut db = db();
        let broken = table(
            "broken",
            &[("a", Type::Int)],
            vec![Ok(vec![Value::Int(1)]), Err(anyhow!("bad line"))],
        );
        let err = Appender::new()
            .import(&mut db, source(vec![Ok(people()), Ok(broken)]))
            .unwrap_err();
        assert_eq!(err.to_string(), "bad line");
        assert_eq!(table_count(&db), "0");
    }

    #[test]
    fn source_errors_roll_back_every_table() {
        let mut db = db();
        let err = Appender::new()
            .import(
                &mut db,
                source(vec![Ok(people()), Err(anyhow!("bad file"))]),
            )
            .unwrap_err();
        assert_eq!(err.to_string(), "bad file");
        assert_eq!(table_count(&db), "0");
    }

    #[test]
    fn rows_of_the_wrong_length_fail() {
        let mut db = db();
        let short = table(
            "short",
            &[("a", Type::Int), ("b", Type::Int)],
            vec![Ok(vec![Value::Int(1)])],
        );
        assert!(
            Appender::new()
                .import(&mut db, source(vec![Ok(short)]))
                .is_err()
        );
        assert_eq!(table_count(&db), "0");
    }

    #[test]
    fn unsupported_column_types_fail() {
        let mut db = db();
        let bad = table("bad", &[("e", Type::Enum)], vec![]);
        assert!(
            Appender::new()
                .import(&mut db, source(vec![Ok(bad)]))
                .is_err()
        );
        assert_eq!(table_count(&db), "0");
    }

    #[test]
    fn existing_tables_fail() {
        let mut db = db();
        db.execute("CREATE TABLE people (x INTEGER)", []).unwrap();
        assert!(
            Appender::new()
                .import(&mut db, source(vec![Ok(people())]))
                .is_err()
        );
        assert_eq!(table_count(&db), "1");
    }

    #[test]
    fn database_is_usable_after_a_failure() {
        let mut db = db();
        let bad = table("bad", &[("e", Type::Enum)], vec![]);
        assert!(
            Appender::new()
                .import(&mut db, source(vec![Ok(bad)]))
                .is_err()
        );
        Appender::new()
            .import(&mut db, source(vec![Ok(people())]))
            .unwrap();
        assert_eq!(text(&db, "SELECT count(*)::VARCHAR FROM people"), "2");
    }

    #[test]
    fn run_imports_through_the_worker() {
        let worker_table = table(
            "appender_run_through_worker",
            &[("a", Type::Int)],
            vec![Ok(vec![Value::Int(7)])],
        );
        wait(&Appender::new().run(source(vec![Ok(worker_table)]))).unwrap();
    }
}
