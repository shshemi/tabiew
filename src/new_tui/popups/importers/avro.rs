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

pub type AvroImporter = Wizard<State<Avro>>;

#[derive(Debug, Default)]
pub struct Avro {
    extension: ExtensionPicker<extensions::Avro>,
}

impl Options for Avro {
    fn import(&mut self) -> AppResult<Option<Import>> {
        Ok(self
            .extension
            .token()?
            .map(|token| Import::new(move |path| importers::Avro::new(token).run(path))))
    }

    fn answer(&mut self) {
        self.extension.answer();
    }

    fn responder(&mut self) -> Option<&mut dyn Component> {
        Some(self.extension.responder())
    }
}
