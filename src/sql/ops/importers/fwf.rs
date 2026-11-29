use std::path::Path;

use duckdb::types::Value;

use crate::{
    AppResult,
    sql::{
        db::Database,
        ops::{
            reply::{Receiver, channel},
            util::{quote_ident, table_name, utf8_path},
        },
        worker::submit,
    },
};

#[derive(Debug, Clone, Default)]
pub struct Fwf {
    widths: Option<Value>,
    header: Option<Value>,
    separator_length: Option<Value>,
    flexible_width: Option<Value>,
}

impl Fwf {
    pub fn new() -> Self {
        Self {
            widths: None,
            header: None,
            separator_length: None,
            flexible_width: None,
        }
    }

    pub fn with_widths(mut self, widths: Vec<u64>) -> Self {
        self.widths = Some(Value::List(
            widths.into_iter().map(Value::UBigInt).collect(),
        ));
        self
    }

    pub fn with_header(mut self, header: bool) -> Self {
        self.header = Some(Value::Boolean(header));
        self
    }

    pub fn with_separator_length(mut self, separator_length: u64) -> Self {
        self.separator_length = Some(Value::UBigInt(separator_length));
        self
    }

    pub fn with_flexible_width(mut self, flexible_width: bool) -> Self {
        self.flexible_width = Some(Value::Boolean(flexible_width));
        self
    }

    pub fn run(&self, path: impl AsRef<Path>) -> Receiver<()> {
        let this = self.clone();
        let path = path.as_ref().to_path_buf();
        let (send, recv) = channel();
        submit(move |db| send.send(this.import(db, &path)));
        recv
    }

    fn import(&self, db: &mut Database, path: &Path) -> AppResult<()> {
        let name = table_name(path)?;
        let path = utf8_path(path)?;

        let mut sql = format!(
            "CREATE TABLE {} AS SELECT * FROM read_fwf(?",
            quote_ident(&name)
        );
        let mut params = vec![Value::Text(path.to_owned())];
        for (option, value) in self.options() {
            sql.push_str(", ");
            sql.push_str(option);
            sql.push_str(" := ?");
            params.push(value);
        }
        sql.push(')');

        db.prepare(&sql)?
            .execute(duckdb::params_from_iter(params))?;
        Ok(())
    }

    fn options(&self) -> Vec<(&'static str, Value)> {
        [
            ("widths", &self.widths),
            ("header", &self.header),
            ("separator_length", &self.separator_length),
            ("flexible_width", &self.flexible_width),
        ]
        .into_iter()
        .filter_map(|(option, value)| Some((option, value.clone()?)))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::sql::{
        db::{DatabaseConfig, ValueRef},
        ops::Next,
    };

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn write(dir: &Path, name: &str, contents: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        path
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
    fn options_are_empty_by_default() {
        assert!(Fwf::new().options().is_empty());
    }

    #[test]
    fn options_follow_setters() {
        let fwf = Fwf::new()
            .with_widths(vec![2, 3])
            .with_header(false)
            .with_separator_length(0)
            .with_flexible_width(false);
        assert_eq!(
            fwf.options(),
            vec![
                (
                    "widths",
                    Value::List(vec![Value::UBigInt(2), Value::UBigInt(3)])
                ),
                ("header", Value::Boolean(false)),
                ("separator_length", Value::UBigInt(0)),
                ("flexible_width", Value::Boolean(false)),
            ]
        );
    }

    #[test]
    fn import_infers_widths_and_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "people.txt", "name  age\nann   31\nbob   4\n");
        let mut db = db();
        Fwf::new().import(&mut db, &path).unwrap();
        assert_eq!(
            text(
                &db,
                "SELECT string_agg(name || ':' || age, ',' ORDER BY name) FROM people"
            ),
            "ann:31,bob:4"
        );
    }

    #[test]
    fn import_uses_explicit_options() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "codes.txt", "AB12\nCD34\n");
        let mut db = db();
        Fwf::new()
            .with_widths(vec![2, 2])
            .with_header(false)
            .with_separator_length(0)
            .import(&mut db, &path)
            .unwrap();
        assert_eq!(
            text(
                &db,
                "SELECT string_agg(column_1 || '-' || column_2, ',' ORDER BY column_1) FROM codes"
            ),
            "AB-12,CD-34"
        );
    }

    #[test]
    fn import_missing_file_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            Fwf::new()
                .import(&mut db(), &dir.path().join("missing.txt"))
                .is_err()
        );
    }

    #[test]
    fn run_imports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "fwf_run_through_worker.txt", "a  b\n1  2\n");
        wait(&Fwf::new().run(&path)).unwrap();
    }
}
