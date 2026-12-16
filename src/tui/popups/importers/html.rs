use crate::{
    AppResult,
    sql::ops::importers,
    tui::popups::{
        importers::{Import, Options, State},
        wizard::Wizard,
    },
};

pub type HtmlImporter = Wizard<State<Html>>;

#[derive(Debug, Default)]
pub struct Html;

impl Options for Html {
    fn import(&mut self) -> AppResult<Option<Import>> {
        Ok(Some(Import::new(|path| importers::Html::new().run(path))))
    }
}
