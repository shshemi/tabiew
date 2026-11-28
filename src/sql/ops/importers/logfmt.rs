use std::path::{Path, PathBuf};

use indexmap::IndexSet;
use logfmt_zerocopy::Logfmt as _;

use crate::{
    AppResult,
    sql::{
        db::{Type, Value},
        ops::{
            fetchers::schema::Schema,
            importers::appender::{Appender, Row, Source, Table},
            reply::Receiver,
            util::table_name,
        },
    },
};

#[derive(Debug, Clone, Default)]
pub struct Logfmt {}

impl Logfmt {
    pub fn new() -> Self {
        Self {}
    }

    pub fn run(&self, path: impl AsRef<Path>) -> Receiver<()> {
        Appender::new().run(LogfmtSource {
            path: path.as_ref().to_path_buf(),
        })
    }
}

struct LogfmtSource {
    path: PathBuf,
}

impl Source for LogfmtSource {
    type Item = LogfmtTable;

    fn tables(self) -> impl Iterator<Item = AppResult<Self::Item>> {
        std::iter::once(self.read())
    }
}

impl LogfmtSource {
    fn read(&self) -> AppResult<LogfmtTable> {
        let name = table_name(&self.path)?;
        let contents = std::fs::read_to_string(&self.path)?;
        let mut keys = IndexSet::new();
        let mut lines = Vec::new();
        for line in contents.lines() {
            let mut pairs = Vec::new();
            for (key, value) in line.logfmt() {
                let idx = match keys.get_index_of(key) {
                    Some(idx) => idx,
                    None => keys.insert_full(key.to_owned()).0,
                };
                pairs.push((idx, value.to_owned()));
            }
            lines.push(pairs);
        }
        Ok(LogfmtTable {
            name,
            schema: Schema::new(keys.into_iter().map(|key| (key, Type::Text)).collect()),
            lines,
        })
    }
}

struct LogfmtTable {
    name: String,
    schema: Schema,
    lines: Vec<Vec<(usize, String)>>,
}

impl Table for LogfmtTable {
    fn name(&self) -> &str {
        &self.name
    }

    fn schema(&self) -> &Schema {
        &self.schema
    }

    fn rows(self) -> impl Iterator<Item = AppResult<Row>> {
        let width = self.schema.len();
        self.lines.into_iter().map(move |pairs| {
            let mut row = vec![Value::Null; width];
            for (idx, value) in pairs {
                row[idx] = Value::Text(value);
            }
            Ok(row)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{
        db::ValueRef,
        ops::{Next, reply::channel},
        worker::submit,
    };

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

    fn write(dir: &Path, name: &str, contents: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn table(path: PathBuf) -> (String, Vec<String>, Vec<Row>) {
        let mut tables = LogfmtSource { path }.tables();
        let table = tables.next().unwrap().unwrap();
        assert!(tables.next().is_none());
        let name = table.name().to_owned();
        let columns = table.schema().names().map(str::to_owned).collect();
        let rows = table.rows().map(Result::unwrap).collect();
        (name, columns, rows)
    }

    fn text(value: &str) -> Value {
        Value::Text(value.to_owned())
    }

    #[test]
    fn lines_become_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "app.log",
            "level=info msg=started\nlevel=warn msg=\"disk almost full\"\n",
        );
        assert_eq!(
            table(path),
            (
                "app".to_owned(),
                vec!["level".to_owned(), "msg".to_owned()],
                vec![
                    vec![text("info"), text("started")],
                    vec![text("warn"), text("disk almost full")],
                ],
            )
        );
    }

    #[test]
    fn columns_are_the_union_of_keys_in_first_seen_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "union.log", "a=1\nb=2 a=3\nc=4\n");
        let (_, columns, rows) = table(path);
        assert_eq!(columns, ["a", "b", "c"]);
        assert_eq!(
            rows,
            vec![
                vec![text("1"), Value::Null, Value::Null],
                vec![text("3"), text("2"), Value::Null],
                vec![Value::Null, Value::Null, text("4")],
            ]
        );
    }

    #[test]
    fn repeated_keys_keep_the_last_value() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "repeat.log", "a=1 a=2\n");
        assert_eq!(table(path).2, vec![vec![text("2")]]);
    }

    #[test]
    fn empty_lines_are_empty_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "gaps.log", "a=1\n\na=2\n");
        assert_eq!(
            table(path).2,
            vec![vec![text("1")], vec![Value::Null], vec![text("2")]]
        );
    }

    #[test]
    fn missing_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        let mut tables = LogfmtSource {
            path: dir.path().join("missing.log"),
        }
        .tables();
        assert!(tables.next().unwrap().is_err());
        assert!(tables.next().is_none());
    }

    #[test]
    fn run_imports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "logfmt_run_through_worker.log",
            "level=info msg=a\nlevel=error\n",
        );
        wait(&Logfmt::new().run(&path)).unwrap();

        let (send, recv) = channel();
        submit(move |db| {
            send.send((|| {
                let mut stmt = db.prepare(
                    "SELECT string_agg(level || ':' || coalesce(msg, 'NULL'), ',' ORDER BY level) \
                     FROM logfmt_run_through_worker",
                )?;
                let mut rows = stmt.query([])?;
                let row = rows.next()?.expect("query returned no rows");
                match row.get_ref(0)? {
                    ValueRef::Text(bytes) => Ok(String::from_utf8_lossy(bytes).into_owned()),
                    other => panic!("expected text, got {other:?}"),
                }
            })())
        });
        assert_eq!(wait(&recv).unwrap(), "error:NULL,info:a");
    }
}
