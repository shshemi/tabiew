use std::{
    fs::File,
    io::{IsTerminal, Read},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use anyhow::anyhow;

use crate::AppResult;

pub fn stdin_path() -> AppResult<&'static Path> {
    static PATH: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    match PATH.get_or_init(|| capture().map_err(|err| err.to_string())) {
        Ok(path) => Ok(path),
        Err(err) => Err(anyhow!("{err}")),
    }
}

fn capture() -> AppResult<PathBuf> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(anyhow!("stdin is a terminal"));
    }
    let dir = tempfile::Builder::new().prefix("tabiew-").tempdir()?.keep();
    spool(stdin.lock(), &dir)
}

fn spool(mut reader: impl Read, dir: &Path) -> AppResult<PathBuf> {
    let path = dir.join("tabiew-stdin");
    std::io::copy(&mut reader, &mut File::create(&path)?)?;
    Ok(path)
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
        let dir = tempfile::tempdir().unwrap();
        let bytes: Vec<u8> = (0..=255).cycle().take(100_000).collect();
        let path = spool(Cursor::new(bytes.clone()), dir.path()).unwrap();
        assert_eq!(path, dir.path().join("tabiew-stdin"));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn spool_accepts_empty_input() {
        let dir = tempfile::tempdir().unwrap();
        let path = spool(Cursor::new(Vec::new()), dir.path()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn spooled_input_imports_as_tabiew_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let path = spool(Cursor::new(b"a,b\n1,x\n2,y\n".to_vec()), dir.path()).unwrap();
        wait(&Csv::new().run(&path)).unwrap();
        let query = Query::new("SELECT * FROM \"tabiew-stdin\"").unwrap();
        let shape = wait(&shape::Fetcher::new(query).run()).unwrap();
        assert_eq!((shape.height(), shape.width()), (2, 2));
    }
}
