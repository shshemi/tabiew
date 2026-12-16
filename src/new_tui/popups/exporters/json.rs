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

pub type JsonExporter = Wizard<State<Json>>;

#[derive(Debug, Default)]
pub struct Json {
    extension: ExtensionPicker<extensions::Json>,
}

impl Options for Json {
    const NAME: &'static str = "JSON";
    const CLIPBOARD: bool = true;

    fn ready(&mut self) -> AppResult<bool> {
        Ok(self.extension.token()?.is_some())
    }

    fn export(&mut self, query: Query, path: &Path) -> AppResult<Receiver<()>> {
        let token = self
            .extension
            .token()?
            .ok_or_else(|| anyhow!("the extension is not installed"))?;
        Ok(exporters::Json::new(token)
            .with_array(true)
            .run(query, path))
    }

    fn answer(&mut self) {
        self.extension.answer();
    }

    fn responder(&mut self) -> Option<&mut dyn Component> {
        Some(self.extension.responder())
    }
}
