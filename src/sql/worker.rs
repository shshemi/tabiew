use std::{
    sync::{
        OnceLock,
        mpsc::{Sender, channel},
    },
    thread::JoinHandle,
};

use super::db::{Database, DatabaseConfig};
use crate::misc::paths::temp_dir_path;

pub fn submit(req: impl FnOnce(&mut Database) + Send + 'static) {
    static INSTANCE: OnceLock<Worker> = OnceLock::new();
    INSTANCE.get_or_init(Worker::default).submit(req);
}

type BoxedAction = Box<dyn FnOnce(&mut Database) + Send + 'static>;

#[derive(Debug)]
struct Worker {
    send: Option<Sender<BoxedAction>>,
    hndl: Option<JoinHandle<()>>,
}

impl Worker {
    fn submit(&self, req: impl FnOnce(&mut Database) + Send + 'static) {
        if let Some(send) = self.send.as_ref() {
            send.send(Box::new(req)).unwrap();
        }
    }
}

impl Default for Worker {
    fn default() -> Self {
        let mut db = DatabaseConfig::default()
            .with_temp_directory(temp_dir_path())
            .open_in_memory()
            .unwrap();
        let (send, recv) = channel::<BoxedAction>();
        let hndl = Some(std::thread::spawn(move || {
            loop {
                let Ok(req) = recv.recv() else {
                    break;
                };
                req(&mut db);
            }
        }));
        Self {
            send: Some(send),
            hndl,
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.send.take();
        if let Some(hndl) = self.hndl.take() {
            let _ = hndl.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::mpsc, time::Duration};

    use super::*;
    use crate::sql::db::ValueRef;

    fn text(db: &Database, sql: &str) -> String {
        let mut stmt = db.prepare(sql).unwrap();
        let mut rows = stmt.query([]).unwrap();
        let row = rows.next().unwrap().expect("query returned no rows");
        match row.get_ref(0).unwrap() {
            ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
            other => panic!("expected text, got {other:?}"),
        }
    }

    #[test]
    fn worker_database_spills_to_the_temp_directory() {
        let (send, recv) = mpsc::channel();
        submit(move |db| {
            let _ = send.send(text(db, "SELECT current_setting('temp_directory')"));
        });
        let setting = recv.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(PathBuf::from(setting), temp_dir_path());
    }
}
