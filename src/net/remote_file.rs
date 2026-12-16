use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread::JoinHandle,
};

use anyhow::anyhow;
use tempfile::TempDir;
use url::Url;

use crate::{
    AppResult,
    net::{downloader::download_size, http},
};

#[derive(Debug)]
pub struct RemoteFile {
    progress: Arc<Progress>,
    hndl: Option<JoinHandle<AppResult<DownloadedFile>>>,
}

impl RemoteFile {
    pub fn new(url: Url) -> Self {
        let progress = Arc::new(Progress::default());
        let shared = progress.clone();
        Self {
            progress,
            hndl: Some(std::thread::spawn(move || download(&url, &shared))),
        }
    }

    pub fn percent(&self) -> Option<u16> {
        let total = self.progress.total.load(Ordering::Relaxed);
        let downloaded = self.progress.downloaded.load(Ordering::Relaxed);
        (downloaded * 100)
            .checked_div(total)
            .map(|percent| u16::try_from(percent.min(100)).unwrap_or(100))
    }

    pub fn poll(&mut self) -> Option<AppResult<DownloadedFile>> {
        self.hndl.take_if(|hndl| hndl.is_finished()).map(joined)
    }

    pub fn wait(mut self) -> AppResult<DownloadedFile> {
        self.hndl
            .take()
            .ok_or_else(|| anyhow!("the download was already taken"))
            .and_then(joined)
    }
}

fn joined(hndl: JoinHandle<AppResult<DownloadedFile>>) -> AppResult<DownloadedFile> {
    hndl.join()
        .unwrap_or_else(|_| Err(anyhow!("the download stopped unexpectedly")))
}

#[derive(Debug)]
pub struct DownloadedFile {
    dir: TempDir,
    path: PathBuf,
}

impl DownloadedFile {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn keep(self) {
        let _ = self.dir.keep();
    }
}

#[derive(Debug, Default)]
struct Progress {
    downloaded: AtomicU64,
    total: AtomicU64,
}

fn download(url: &Url, progress: &Progress) -> AppResult<DownloadedFile> {
    if let Ok(size) = download_size(url) {
        progress.total.store(size, Ordering::Relaxed);
    }
    let dir = tempfile::Builder::new().prefix("tabiew-").tempdir()?;
    let path = dir.path().join(file_name(url));
    let mut reader = http::get(url).call()?.into_body().into_reader();
    let mut file = std::fs::File::create(&path)?;
    let mut buffer = [0; 16_384];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        file.write_all(&buffer[..count])?;
        progress
            .downloaded
            .fetch_add(u64::try_from(count)?, Ordering::Relaxed);
    }
    Ok(DownloadedFile { dir, path })
}

fn file_name(url: &Url) -> String {
    let name = url
        .path_segments()
        .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
        .and_then(|segment| Path::new(segment).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or("download");
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        time::{Duration, Instant},
    };

    use super::*;

    fn serve(body: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let mut stream = stream.unwrap();
                let mut request = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                reader.read_line(&mut request).unwrap();
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                let body = if request.starts_with("HEAD") {
                    ""
                } else {
                    body
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
        });
        port
    }

    #[test]
    fn files_keep_their_name_and_content() {
        let port = serve("a,b\n1,2\n");
        let url = Url::parse(&format!("http://127.0.0.1:{port}/data/people.csv?v=1")).unwrap();
        let mut file = RemoteFile::new(url);
        let deadline = Instant::now() + Duration::from_secs(30);
        let downloaded = loop {
            if let Some(downloaded) = file.poll() {
                break downloaded.unwrap();
            }
            assert!(Instant::now() < deadline, "timed out downloading");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(file.percent(), Some(100));
        assert_eq!(downloaded.path().file_name().unwrap(), "people.csv");
        assert_eq!(
            std::fs::read_to_string(downloaded.path()).unwrap(),
            "a,b\n1,2\n"
        );
        let path = downloaded.path().to_owned();
        drop(downloaded);
        assert!(!path.exists());
    }

    #[test]
    fn names_come_from_the_last_segment() {
        let name = |url: &str| file_name(&Url::parse(url).unwrap());
        assert_eq!(name("https://x.org/a/b.parquet"), "b.parquet");
        assert_eq!(name("https://x.org/a/"), "a");
        assert_eq!(name("https://x.org"), "download");
        assert_eq!(name("https://x.org/..%2F..%2Fevil"), "..%2F..%2Fevil");
    }
}
