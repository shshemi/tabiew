use std::path::Path;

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
pub struct Arrow {}

impl Arrow {
    pub fn new() -> Self {
        Self {}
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
        db.prepare(&format!(
            "CREATE TABLE {} AS SELECT * FROM read_arrow_ipc(?)",
            quote_ident(&name)
        ))?
        .execute([path])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    use arrow_ipc::writer::FileWriter;
    use duckdb::arrow::{
        array::{Int64Array, StringArray},
        datatypes::{DataType, Field, Schema},
        record_batch::RecordBatch,
    };

    use super::*;
    use crate::sql::{
        db::{DatabaseConfig, ValueRef},
        ops::Next,
    };

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn write(dir: &Path, name: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        let schema = Arc::new(Schema::new(vec![
            Field::new("n", DataType::Int64, false),
            Field::new("s", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(Int64Array::from(vec![1, 2])),
                Arc::new(StringArray::from(vec![Some("a"), None])),
            ],
        )
        .unwrap();
        let mut writer =
            FileWriter::try_new(std::fs::File::create(&path).unwrap(), &schema).unwrap();
        writer.write(&batch).unwrap();
        writer.finish().unwrap();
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
    fn import_keeps_types_and_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "events.arrow");
        let mut db = db();
        Arrow::new().import(&mut db, &path).unwrap();
        assert_eq!(
            text(
                &db,
                "SELECT string_agg(type, ',' ORDER BY cid) FROM pragma_table_info('events')"
            ),
            "BIGINT,VARCHAR"
        );
        assert_eq!(
            text(
                &db,
                "SELECT string_agg(n || ':' || coalesce(s, 'NULL'), ',' ORDER BY n) FROM events"
            ),
            "1:a,2:NULL"
        );
    }

    #[test]
    fn import_missing_file_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            Arrow::new()
                .import(&mut db(), &dir.path().join("missing.arrow"))
                .is_err()
        );
    }

    #[test]
    fn run_imports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "arrow_run_through_worker.arrow");
        wait(&Arrow::new().run(&path)).unwrap();
    }
}
