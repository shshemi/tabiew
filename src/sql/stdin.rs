use std::{
    fs::File,
    io::{IsTerminal, Read},
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

use anyhow::anyhow;
use tempfile::TempDir;

use crate::AppResult;

static TEMP: OnceLock<Mutex<Result<TempDir, String>>> = OnceLock::new();

pub fn temp_path() -> AppResult<PathBuf> {
    let temp = TEMP.get_or_init(|| Mutex::new(capture().map_err(|err| err.to_string())));
    let guard = temp.lock().map_err(|_| anyhow!("stdin lock is poisoned"))?;
    match guard.as_ref() {
        Ok(dir) => Ok(dir.path().join("tabiew-stdin")),
        Err(err) => Err(anyhow!("{err}")),
    }
}

pub fn clean_up() {
    if let Some(temp) = TEMP.get()
        && let Ok(mut guard) = temp.lock()
    {
        *guard = Err("stdin was removed".to_owned());
    }
}

fn capture() -> AppResult<TempDir> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(anyhow!("stdin is a terminal"));
    }
    spool(stdin.lock())
}

fn spool(mut reader: impl Read) -> AppResult<TempDir> {
    let dir = tempfile::Builder::new().prefix("tabiew-").tempdir()?;
    std::io::copy(
        &mut reader,
        &mut File::create(dir.path().join("tabiew-stdin"))?,
    )?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use std::{
        io::Cursor,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::sql::{
        Query,
        ops::{Next, Receiver, fetchers::shape, importers::Csv},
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

    #[test]
    fn spool_copies_every_byte() {
        let bytes: Vec<u8> = (0..=255).cycle().take(100_000).collect();
        let dir = spool(Cursor::new(bytes.clone())).unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("tabiew-stdin")).unwrap(),
            bytes
        );
    }

    #[test]
    fn spool_accepts_empty_input() {
        let dir = spool(Cursor::new(Vec::new())).unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("tabiew-stdin")).unwrap(),
            Vec::<u8>::new()
        );
    }

    #[test]
    fn spooled_input_imports_as_tabiew_stdin() {
        let dir = spool(Cursor::new(b"a,b\n1,x\n2,y\n".to_vec())).unwrap();
        wait(&Csv::new().run(dir.path().join("tabiew-stdin"))).unwrap();
        let query = Query::new("SELECT * FROM \"tabiew-stdin\"").unwrap();
        let shape = wait(&shape::Fetcher::new(query).run()).unwrap();
        assert_eq!((shape.height(), shape.width()), (2, 2));
    }

    #[test]
    fn dropping_the_spool_removes_the_file() {
        let dir = spool(Cursor::new(b"x".to_vec())).unwrap();
        let path = dir.path().join("tabiew-stdin");
        assert!(path.exists());
        drop(dir);
        assert!(!path.exists());
    }
}
