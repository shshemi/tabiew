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

pub type JsonlImporter = Wizard<State<Jsonl>>;

#[derive(Debug, Default)]
pub struct Jsonl {
    extension: ExtensionPicker<extensions::Json>,
}

impl Options for Jsonl {
    fn import(&mut self) -> AppResult<Option<Import>> {
        Ok(self.extension.token()?.map(|token| {
            Import::new(move |path| {
                importers::Json::new(token)
                    .with_format(importers::JsonFormat::NewlineDelimited)
                    .run(path)
            })
        }))
    }

    fn answer(&mut self) {
        self.extension.answer();
    }

    fn responder(&mut self) -> Option<&mut dyn Component> {
        Some(self.extension.responder())
    }
}
