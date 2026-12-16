use crate::{
    AppResult,
    new_tui::popups::{
        importers::{Import, Options, State},
        wizard::Wizard,
    },
    sql::ops::importers,
};

pub type TsvImporter = Wizard<State<Tsv>>;

#[derive(Debug, Default)]
pub struct Tsv;

impl Options for Tsv {
    fn import(&mut self) -> AppResult<Option<Import>> {
        Ok(Some(Import::new(|path| {
            importers::Csv::new().with_delim("\\t").run(path)
        })))
    }
}
