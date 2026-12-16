use crate::{
    AppResult,
    new_tui::popups::{
        importers::{Import, Options, State},
        wizard::Wizard,
    },
    sql::ops::importers,
};

pub type ArrowImporter = Wizard<State<Arrow>>;

#[derive(Debug, Default)]
pub struct Arrow;

impl Options for Arrow {
    fn import(&mut self) -> AppResult<Option<Import>> {
        Ok(Some(Import::new(|path| importers::Arrow::new().run(path))))
    }
}
