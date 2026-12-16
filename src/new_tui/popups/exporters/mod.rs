use std::{
    fmt::Debug,
    path::{Path, PathBuf},
};

use anyhow::anyhow;
use tempfile::TempDir;

use crate::{
    AppResult,
    handler::message::Message,
    misc::osc52::CopyToClipboardOsc52,
    new_tui::{
        component::Component,
        popups::{
            pickers::{
                export_target_picker::{ExportTargetPicker, Target},
                file_picker::FilePicker,
            },
            waiting::Waiting,
            wizard::WizardStep,
        },
    },
    sql::{
        Query,
        ops::{Next, Receiver},
    },
};

pub mod avro;
pub mod csv;
pub mod json;
pub mod jsonl;
pub mod parquet;
pub mod tsv;

pub trait Options: Debug + Default {
    const NAME: &'static str;
    const CLIPBOARD: bool;

    fn ready(&mut self) -> AppResult<bool>;
    fn export(&mut self, query: Query, path: &Path) -> AppResult<Receiver<()>>;
    fn answer(&mut self) {}
    fn responder(&mut self) -> Option<&mut dyn Component> {
        None
    }
}

#[derive(Debug)]
pub struct State<O> {
    query: Query,
    options: O,
    step: Step,
    waiting: Waiting,
}

#[derive(Debug)]
enum Step {
    Options,
    Target(ExportTargetPicker),
    Path(FilePicker),
    Exporting(Destination, Receiver<()>),
    Finished,
}

#[derive(Debug)]
enum Destination {
    File(PathBuf),
    Clipboard(TempDir),
}

impl Destination {
    fn clipboard() -> AppResult<Self> {
        Ok(Destination::Clipboard(tempfile::tempdir()?))
    }

    fn path(&self) -> PathBuf {
        match self {
            Destination::File(path) => path.clone(),
            Destination::Clipboard(dir) => dir.path().join("export"),
        }
    }

    fn finish(self, format: &str) -> AppResult<String> {
        match &self {
            Destination::File(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                Ok(format!("Table exported to '{name}' in {format} format"))
            }
            Destination::Clipboard(_) => {
                std::fs::read_to_string(self.path())?.copy_to_clipboard_via_osc52();
                Ok(format!("Table exported to clipboard in {format} format"))
            }
        }
    }
}

impl<O: Options> State<O> {
    pub fn new(query: Query) -> Self {
        Self {
            query,
            options: O::default(),
            step: Step::Options,
            waiting: Waiting::new("Exporting…"),
        }
    }

    fn advance(&mut self) -> AppResult<()> {
        match std::mem::replace(&mut self.step, Step::Finished) {
            Step::Options => {
                self.step = match (self.options.ready()?, O::CLIPBOARD) {
                    (false, _) => Step::Options,
                    (true, true) => Step::Target(ExportTargetPicker::default()),
                    (true, false) => Step::Path(FilePicker::default()),
                };
            }
            Step::Exporting(destination, recv) => match recv.recv() {
                Next::Value(result) => {
                    result?;
                    let toast = destination.finish(O::NAME)?;
                    Message::PaneDismissModal.enqueue();
                    Message::AppShowToast(toast).enqueue();
                }
                Next::Done => return Err(anyhow!("the export stopped without an answer")),
                Next::Empty => self.step = Step::Exporting(destination, recv),
            },
            Step::Target(picker) => self.step = Step::Target(picker),
            Step::Path(picker) => self.step = Step::Path(picker),
            Step::Finished => {}
        }
        Ok(())
    }

    fn answer(&mut self) -> AppResult<()> {
        match &self.step {
            Step::Options => self.options.answer(),
            Step::Target(picker) => match picker.selected() {
                Some(Target::File) => self.step = Step::Path(FilePicker::default()),
                Some(Target::Clipboard) => self.start(Destination::clipboard()?)?,
                None => {}
            },
            Step::Path(picker) => self.start(Destination::File(picker.path()))?,
            Step::Exporting(..) | Step::Finished => {}
        }
        self.advance()
    }

    fn start(&mut self, destination: Destination) -> AppResult<()> {
        let recv = self
            .options
            .export(self.query.clone(), &destination.path())?;
        self.step = Step::Exporting(destination, recv);
        Ok(())
    }
}

impl<O: Options> WizardStep for State<O> {
    fn next(mut self) -> Self {
        let result = self.answer();
        dismiss_on_error(result);
        self
    }

    fn responder(&mut self) -> &mut dyn Component {
        match &mut self.step {
            Step::Options => match self.options.responder() {
                Some(responder) => responder,
                None => &mut self.waiting,
            },
            Step::Target(picker) => picker,
            Step::Path(picker) => picker,
            Step::Exporting(..) | Step::Finished => &mut self.waiting,
        }
    }

    fn tick(&mut self) {
        let result = self.advance();
        dismiss_on_error(result);
    }
}

fn dismiss_on_error(result: AppResult<()>) {
    if let Err(err) = result {
        Message::PaneDismissModal.enqueue();
        Message::AppShowError(err.to_string()).enqueue();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn export<O: Options>(answers: usize, name: &str) -> PathBuf {
        let deadline = Instant::now() + Duration::from_secs(30);
        let query = Query::new("SELECT 1 AS a, 'x y' AS b").unwrap();
        let mut state = State::<O>::new(query);
        for _ in 0..answers {
            state.answer().unwrap();
        }
        while matches!(state.step, Step::Options) {
            assert!(Instant::now() < deadline, "timed out preparing {name}");
            state.advance().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        match state.step {
            Step::Target(_) => assert!(O::CLIPBOARD),
            Step::Path(_) => assert!(!O::CLIPBOARD),
            Step::Options | Step::Exporting(..) | Step::Finished => panic!("unexpected step"),
        }
        let path = tempfile::tempdir().unwrap().keep().join(name);
        state.start(Destination::File(path.clone())).unwrap();
        while !matches!(state.step, Step::Finished) {
            assert!(Instant::now() < deadline, "timed out exporting {name}");
            state.advance().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        path
    }

    fn exported<O: Options>(answers: usize, name: &str) -> String {
        let path = export::<O>(answers, name);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        text
    }

    #[test]
    fn text_formats_are_exported() {
        assert_eq!(exported::<csv::Csv>(2, "t.csv"), "a,b\n1,x y\n");
        assert_eq!(exported::<tsv::Tsv>(0, "t.tsv"), "a\tb\n1\tx y\n");
        assert_eq!(
            exported::<jsonl::Jsonl>(0, "t.jsonl"),
            "{\"a\":1,\"b\":\"x y\"}\n"
        );
        let json = exported::<json::Json>(0, "t.json");
        let rows: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(rows, serde_json::json!([{"a": 1, "b": "x y"}]));
    }

    #[test]
    fn parquet_is_exported() {
        let path = export::<parquet::Parquet>(0, "t.parquet");
        assert!(std::fs::read(&path).unwrap().starts_with(b"PAR1"));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn failed_exports_are_reported() {
        let mut state = State::<tsv::Tsv>::new(Query::new("SELECT 1 AS a").unwrap());
        let path = PathBuf::from("/nonexistent/tabiew/t.tsv");
        state.start(Destination::File(path)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let err = loop {
            if let Err(err) = state.advance() {
                break err;
            }
            assert!(Instant::now() < deadline, "timed out waiting for the error");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(err.to_string().contains("nonexistent"), "{err}");
    }
}
