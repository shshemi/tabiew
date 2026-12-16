use std::path::Path;

use anyhow::anyhow;

use crate::{
    AppResult,
    new_tui::{
        component::Component,
        popups::{
            exporters::{Options, State},
            pickers::extension_picker::ExtensionPicker,
            wizard::Wizard,
        },
    },
    sql::{
        Query,
        ops::{Receiver, exporters, extensions},
    },
};

pub type AvroExporter = Wizard<State<Avro>>;

#[derive(Debug, Default)]
pub struct Avro {
    extension: ExtensionPicker<extensions::Avro>,
}

impl Options for Avro {
    const NAME: &'static str = "Avro";
    const CLIPBOARD: bool = false;

    fn ready(&mut self) -> AppResult<bool> {
        Ok(self.extension.token()?.is_some())
    }

    fn export(&mut self, query: Query, path: &Path) -> AppResult<Receiver<()>> {
        let token = self
            .extension
            .token()?
            .ok_or_else(|| anyhow!("the extension is not installed"))?;
        Ok(exporters::Avro::new(token).run(query, path))
    }

    fn answer(&mut self) {
        self.extension.answer();
    }

    fn responder(&mut self) -> Option<&mut dyn Component> {
        Some(self.extension.responder())
    }
}
