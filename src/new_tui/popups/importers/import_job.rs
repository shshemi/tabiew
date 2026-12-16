use std::{
    path::Path,
    sync::{Mutex, PoisonError},
};

use anyhow::anyhow;

use crate::{
    AppResult,
    handler::message::Message,
    new_tui::{pane::TableDescription, popups::importers::Import},
    sql::ops::{
        Next, Receiver,
        fetchers::db_schema::{self, DbSchema, Table},
    },
};

#[derive(Debug)]
pub struct ImportJob {
    source: String,
    before: Receiver<DbSchema>,
    import: Receiver<()>,
    after: Receiver<DbSchema>,
}

impl ImportJob {
    pub fn new(import: &Import, path: &Path, source: String) -> Self {
        static QUEUEING: Mutex<()> = Mutex::new(());
        let _queueing = QUEUEING.lock().unwrap_or_else(PoisonError::into_inner);
        Self {
            source,
            before: db_schema::Fetcher::new().run(),
            import: import.run(path),
            after: db_schema::Fetcher::new().run(),
        }
    }

    pub fn poll(&mut self) -> Option<AppResult<Imported>> {
        match self.after.recv() {
            Next::Value(after) => Some(self.imported(after)),
            Next::Done => Some(Err(anyhow!("the import stopped without an answer"))),
            Next::Empty => None,
        }
    }

    pub fn wait(self) -> AppResult<Imported> {
        let after = self.after.recv_blocking();
        self.imported(after)
    }

    fn imported(&self, after: AppResult<DbSchema>) -> AppResult<Imported> {
        self.import.recv_blocking()?;
        let before = self.before.recv_blocking()?;
        let tables = after?
            .iter()
            .filter(|table| {
                !before
                    .iter()
                    .any(|known| known.full_name() == table.full_name())
            })
            .cloned()
            .collect();
        Ok(Imported {
            source: self.source.clone(),
            tables,
        })
    }
}

#[derive(Debug)]
pub struct Imported {
    source: String,
    tables: Vec<Table>,
}

impl Imported {
    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    pub fn open(self) -> AppResult<()> {
        for table in &self.tables {
            let description = TableDescription::Table(table.name().to_owned());
            Message::TabsAddPane(table.query()?, description).enqueue();
        }
        Message::AppShowToast(format!(
            "{} table(s) were imported from {}",
            self.tables.len(),
            self.source
        ))
        .enqueue();
        Ok(())
    }
}
