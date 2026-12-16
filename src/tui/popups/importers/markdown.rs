use crate::{
    AppResult,
    sql::ops::importers,
    tui::popups::{
        importers::{Import, Options, State},
        wizard::Wizard,
    },
};

pub type MarkdownImporter = Wizard<State<Markdown>>;

#[derive(Debug, Default)]
pub struct Markdown;

impl Options for Markdown {
    fn import(&mut self) -> AppResult<Option<Import>> {
        Ok(Some(Import::new(|path| {
            importers::Markdown::new().run(path)
        })))
    }
}
