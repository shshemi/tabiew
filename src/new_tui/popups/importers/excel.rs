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

pub type ExcelImporter = Wizard<State<Excel>>;

#[derive(Debug, Default)]
pub struct Excel {
    extension: ExtensionPicker<extensions::Excel>,
}

impl Options for Excel {
    fn import(&mut self) -> AppResult<Option<Import>> {
        Ok(self
            .extension
            .token()?
            .map(|token| Import::new(move |path| importers::Excel::new(token).run(path))))
    }

    fn answer(&mut self) {
        self.extension.answer();
    }

    fn responder(&mut self) -> Option<&mut dyn Component> {
        Some(self.extension.responder())
    }
}
