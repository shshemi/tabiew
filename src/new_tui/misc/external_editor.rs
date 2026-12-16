use std::{
    env,
    path::Path,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

use anyhow::{anyhow, bail};

use crate::{
    AppResult,
    handler::event::{disable_event_read, enable_event_read},
    new_tui::{
        popups::importers::{Import, import_job::ImportJob},
        terminal::{invalidate_tui, start_tui, stop_tui},
    },
    sql::{
        Query,
        ops::{exporters, importers},
    },
};

pub fn edit_in_external_editor(query: &Query) -> AppResult<Query> {
    let editor = env::var("EDITOR").map_err(|_| anyhow!("$EDITOR is not set"))?;
    edited(query, |path| {
        disable_event_read();
        stop_tui()?;
        let status = Command::new(&editor).arg(path).status();
        start_tui()?;
        invalidate_tui();
        enable_event_read();
        Ok(status?.success())
    })
}

fn edited(query: &Query, edit: impl FnOnce(&Path) -> AppResult<bool>) -> AppResult<Query> {
    static EDITS: AtomicUsize = AtomicUsize::new(1);
    let name = format!("Manual edit {}", EDITS.fetch_add(1, Ordering::Relaxed));
    let dir = tempfile::tempdir()?;
    let path = dir.path().join(format!("{name}.csv"));
    exporters::Csv::new()
        .with_header(true)
        .run(query.clone(), &path)
        .recv_blocking()?;
    if !edit(&path)? {
        bail!("Editor failed");
    }
    let import = Import::new(|path| importers::Csv::new().with_header(true).run(path));
    ImportJob::new(&import, &path, name)
        .wait()?
        .tables()
        .first()
        .ok_or_else(|| anyhow!("the edited table was not found"))?
        .query()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::ops::fetchers::table_slice;

    #[test]
    fn edits_become_a_new_table() {
        let query = Query::new("SELECT 1 AS a, 'x, y' AS b").unwrap();
        let edited = edited(&query, |path| {
            let text = std::fs::read_to_string(path)?;
            assert_eq!(text, "a,b\n1,\"x, y\"\n");
            std::fs::write(path, text + "2,z\n")?;
            Ok(true)
        })
        .unwrap();
        let slice = table_slice::Fetcher::new(edited)
            .run()
            .recv_blocking()
            .unwrap();
        assert_eq!(slice.len(), 4);
        assert_eq!(slice.get(0, 1), Some("x, y"));
        assert_eq!(slice.get(1, 0), Some("2"));
    }

    #[test]
    fn failed_edits_are_dropped() {
        let query = Query::new("SELECT 1 AS a").unwrap();
        assert!(edited(&query, |_| Ok(false)).is_err());
    }
}
