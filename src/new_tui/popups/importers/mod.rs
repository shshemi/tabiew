use std::{
    fmt::Debug,
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
};

use anyhow::anyhow;
use url::Url;

use crate::{
    AppResult,
    handler::message::Message,
    new_tui::{
        component::Component,
        popups::{
            importers::import_job::ImportJob,
            pickers::{
                file_picker::FilePicker,
                import_source_picker::{ImportSourcePicker, SourceType},
                url_picker::UrlPicker,
            },
            waiting::Waiting,
            wizard::WizardStep,
        },
    },
    sql::{self, ops::Receiver},
};

pub mod arrow;
pub mod avro;
pub mod csv;
pub mod excel;
pub mod fwf;
pub mod html;
pub mod import_job;
pub mod json;
pub mod jsonl;
pub mod logfmt;
pub mod markdown;
pub mod parquet;
pub mod sqlite;
pub mod tsv;

#[derive(Clone)]
pub struct Import {
    run: Arc<dyn Fn(&Path) -> Receiver<()> + Send + Sync>,
    attaches_file: bool,
}

impl Import {
    pub fn new(run: impl Fn(&Path) -> Receiver<()> + Send + Sync + 'static) -> Self {
        Self {
            run: Arc::new(run),
            attaches_file: false,
        }
    }

    pub fn with_attached_file(mut self) -> Self {
        self.attaches_file = true;
        self
    }

    pub fn attaches_file(&self) -> bool {
        self.attaches_file
    }

    pub fn run(&self, path: &Path) -> Receiver<()> {
        (self.run)(path)
    }
}

impl Debug for Import {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Import")
            .field("attaches_file", &self.attaches_file)
            .finish_non_exhaustive()
    }
}

pub trait Options: Debug + Default {
    fn import(&mut self) -> AppResult<Option<Import>>;
    fn answer(&mut self) {}
    fn responder(&mut self) -> Option<&mut dyn Component> {
        None
    }
}

#[derive(Debug)]
pub struct State<O> {
    step: Step<O>,
    waiting: Waiting,
}

#[derive(Debug)]
enum Step<O> {
    Source(ImportSourcePicker),
    Path(FilePicker),
    Url(UrlPicker),
    Options(Source, O),
    Importing(ImportJob),
    Finished,
}

#[derive(Debug, Clone)]
pub enum Source {
    Stdin,
    File(PathBuf),
    Url(Url),
}

impl FromStr for Source {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let path = PathBuf::from(text);
        if text == "-" {
            return Ok(Source::Stdin);
        }
        if path.exists() {
            return Ok(Source::File(path));
        }
        match Url::parse(text) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => Ok(Source::Url(url)),
            Ok(url) => Err(anyhow!("Unsupported url scheme: {}", url.scheme())),
            Err(_) => Ok(Source::File(path)),
        }
    }
}

impl<O: Options> State<O> {
    fn advance(&mut self) {
        let step = std::mem::replace(&mut self.step, Step::Finished);
        self.step = advanced(step).unwrap_or_else(|err| {
            Message::AppDismissOverlay.enqueue();
            Message::AppShowError(err.to_string()).enqueue();
            Step::Finished
        });
    }
}

fn advanced<O: Options>(step: Step<O>) -> AppResult<Step<O>> {
    match step {
        Step::Options(source, mut options) => match options.import()? {
            Some(import) => started(source, import),
            None => Ok(Step::Options(source, options)),
        },
        Step::Importing(mut job) => match job.poll() {
            Some(imported) => {
                imported?.open()?;
                Message::AppDismissOverlay.enqueue();
                Ok(Step::Finished)
            }
            None => Ok(Step::Importing(job)),
        },
        Step::Source(_) | Step::Path(_) | Step::Url(_) | Step::Finished => Ok(step),
    }
}

fn started<O>(source: Source, import: Import) -> AppResult<Step<O>> {
    match source {
        Source::Stdin => Ok(Step::Importing(ImportJob::new(
            &import,
            &sql::temp_path()?,
            "Stdin".to_owned(),
        ))),
        Source::File(path) => Ok(Step::Importing(ImportJob::new(
            &import,
            &path,
            path.to_string_lossy().into_owned(),
        ))),
        Source::Url(url) => {
            Message::AppDownloadTable(url, import).enqueue();
            Message::AppDismissOverlay.enqueue();
            Ok(Step::Finished)
        }
    }
}

impl<O: Options> WizardStep for State<O> {
    fn next(mut self) -> Self {
        match &mut self.step {
            Step::Source(picker) => match picker.value() {
                Some(SourceType::Stdin) => {
                    self.step = Step::Options(Source::Stdin, O::default());
                }
                Some(SourceType::File) => self.step = Step::Path(FilePicker::default()),
                Some(SourceType::Url) => self.step = Step::Url(UrlPicker::default()),
                None => {}
            },
            Step::Path(picker) => {
                self.step = Step::Options(Source::File(picker.path()), O::default());
            }
            Step::Url(picker) => match picker.url() {
                Ok(url) => self.step = Step::Options(Source::Url(url), O::default()),
                Err(err) => Message::AppShowToast(err.to_string()).enqueue(),
            },
            Step::Options(_, options) => options.answer(),
            Step::Importing(_) | Step::Finished => {}
        }
        self.advance();
        self
    }

    fn responder(&mut self) -> &mut dyn Component {
        match &mut self.step {
            Step::Source(picker) => picker,
            Step::Path(picker) => picker,
            Step::Url(picker) => picker,
            Step::Options(_, options) => match options.responder() {
                Some(responder) => responder,
                None => &mut self.waiting,
            },
            Step::Importing(_) | Step::Finished => &mut self.waiting,
        }
    }

    fn tick(&mut self) {
        self.advance();
    }
}

impl<O: Options> Default for State<O> {
    fn default() -> Self {
        Self {
            step: Step::Source(ImportSourcePicker::default()),
            waiting: Waiting::new("Importing…"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn import<O: Options>(
        mut options: O,
        answers: usize,
        name: &str,
        content: &str,
    ) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        for _ in 0..answers {
            assert!(options.import().unwrap().is_none());
            options.answer();
        }
        let import = loop {
            if let Some(import) = options.import().unwrap() {
                break import;
            }
            assert!(Instant::now() < deadline, "timed out preparing {name}");
            std::thread::sleep(Duration::from_millis(5));
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        let mut job = ImportJob::new(&import, &path, name.to_owned());
        loop {
            if let Some(imported) = job.poll() {
                return imported
                    .unwrap()
                    .tables()
                    .iter()
                    .map(|table| {
                        let columns = table.columns().iter().map(|column| column.name());
                        format!(
                            "{}: {}",
                            table.name(),
                            columns.collect::<Vec<_>>().join(" ")
                        )
                    })
                    .collect();
            }
            assert!(Instant::now() < deadline, "timed out importing {name}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn delimited_files_are_imported() {
        let options = csv::Csv::default();
        assert_eq!(
            import(options, 3, "importers_csv.csv", "a,b\n1,x\n2,y\n"),
            ["importers_csv: a b"]
        );
        let options = tsv::Tsv;
        assert_eq!(
            import(options, 0, "importers_tsv.tsv", "a\tb\n1\tx\n2\ty\n"),
            ["importers_tsv: a b"]
        );
    }

    #[test]
    fn json_files_are_imported() {
        let options = json::Json::default();
        assert_eq!(
            import(options, 0, "importers_json.json", r#"[{"a": 1, "b": "x"}]"#),
            ["importers_json: a b"]
        );
        let options = jsonl::Jsonl::default();
        assert_eq!(
            import(
                options,
                0,
                "importers_jsonl.jsonl",
                "{\"a\": 1}\n{\"a\": 2}\n"
            ),
            ["importers_jsonl: a"]
        );
    }

    #[test]
    fn text_formats_are_imported() {
        let options = fwf::Fwf::default();
        assert_eq!(
            import(options, 4, "importers_fwf.txt", "aa bb\n1  x \n2  y \n"),
            ["importers_fwf: aa bb"]
        );
        assert_eq!(
            import(
                logfmt::Logfmt,
                0,
                "importers_logfmt.log",
                "a=1 b=x\na=2 b=y\n"
            ),
            ["importers_logfmt: a b"]
        );
    }

    #[test]
    fn every_table_in_a_document_is_imported() {
        let text = "| a |\n|---|\n| 1 |\n\ntext\n\n| b |\n|---|\n| 2 |\n";
        assert_eq!(
            import(markdown::Markdown, 0, "importers_md.md", text).len(),
            2
        );
        let text = "<table><tr><th>a</th></tr><tr><td>1</td></tr></table>";
        assert_eq!(import(html::Html, 0, "importers_html.html", text).len(), 1);
    }
}
