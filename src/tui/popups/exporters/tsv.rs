use std::path::Path;

use crate::{
    AppResult,
    sql::{
        Query,
        ops::{Receiver, exporters},
    },
    tui::popups::{
        exporters::{Options, State},
        wizard::Wizard,
    },
};

pub type TsvExporter = Wizard<State<Tsv>>;

#[derive(Debug, Default)]
pub struct Tsv;

impl Options for Tsv {
    const NAME: &'static str = "TSV";
    const CLIPBOARD: bool = true;

    fn ready(&mut self) -> AppResult<bool> {
        Ok(true)
    }

    fn export(&mut self, query: Query, path: &Path) -> AppResult<Receiver<()>> {
        Ok(exporters::Csv::new()
            .with_delim("\t")
            .with_header(true)
            .run(query, path))
    }
}
