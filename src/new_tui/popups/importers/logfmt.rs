use crate::{
    AppResult,
    new_tui::popups::{
        importers::{Import, Options, State},
        wizard::Wizard,
    },
    sql::ops::importers,
};

pub type LogfmtImporter = Wizard<State<Logfmt>>;

#[derive(Debug, Default)]
pub struct Logfmt;

impl Options for Logfmt {
    fn import(&mut self) -> AppResult<Option<Import>> {
        Ok(Some(Import::new(|path| importers::Logfmt::new().run(path))))
    }
}
