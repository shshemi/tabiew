use crate::{
    AppResult,
    new_tui::{
        component::Component,
        popups::{
            importers::{Import, Options, State},
            pickers::extension_picker::ExtensionPicker,
            wizard::Wizard,
        },
    },
    sql::ops::{extensions, importers},
};

pub type SqliteImporter = Wizard<State<Sqlite>>;

#[derive(Debug, Default)]
pub struct Sqlite {
    extension: ExtensionPicker<extensions::SqliteScanner>,
}

impl Options for Sqlite {
    fn import(&mut self) -> AppResult<Option<Import>> {
        Ok(self.extension.token()?.map(|token| {
            Import::new(move |path| importers::Sqlite::new(token).run(path)).with_attached_file()
        }))
    }

    fn answer(&mut self) {
        self.extension.answer();
    }

    fn responder(&mut self) -> Option<&mut dyn Component> {
        Some(self.extension.responder())
    }
}
