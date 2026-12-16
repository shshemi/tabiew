use std::path::PathBuf;

use anyhow::{anyhow, bail};

use crate::{
    AppResult,
    ctl::{
        message::Message,
        types::{ExportSpec, ImportSpec, Rows, Schema, Shape},
    },
    handler,
    new_app::App,
    new_tui::{
        pane::{Pane, TableDescription},
        popups::importers::{Import, Source, import_job::ImportJob},
    },
    sql::{
        self, Query,
        ops::{
            exporters,
            extensions::{self, Extension, IsInstalled, Token},
            fetchers::{db_schema, rows, shape, summary},
            importers,
        },
        queries::{Filter, Select, Sort},
    },
};

pub struct Reply<'a> {
    msg: Message,
    app: Option<&'a App>,
}

impl<'a> Reply<'a> {
    pub fn new(msg: Message) -> Self {
        Self { msg, app: None }
    }
    pub fn with_app(self, app: &'a App) -> Self {
        Self {
            app: Some(app),
            ..self
        }
    }

    pub fn send(self) {
        if let Some(rp) = handle(self.msg, self.app) {
            rp.send();
        }
    }
}

fn handle(msg: Message, app: Option<&App>) -> Option<Message> {
    match msg {
        Message::Ps => Some(Message::ps_reply()),
        Message::Schema { pid } if is_for_me(pid) => {
            Some(Message::schema_replay(read_schema().map_err(|err| {
                format!("Reading the schema failed: {err:#}")
            })))
        }
        Message::Sql { pid, query } if is_for_me(pid) => Some(Message::sql_replay(
            open_query(&query).map_err(|err| format!("Query {query} failed: {err}")),
        )),
        Message::Import { pid, spec } if is_for_me(pid) => Some(Message::import_reply(
            import(spec).map_err(|err| format!("Import failed: {err:#}")),
        )),
        Message::Tabs { pid } if is_for_me(pid) => app.map(|app| Message::tabs_reply(app.tabs())),
        Message::TabSwitch { pid, tab_idx } if is_for_me(pid) => app.map(|app| {
            if tab_idx < app.tabs().len() {
                handler::message::Message::TabsSelect(tab_idx).enqueue();
                Message::tab_switch_reply(Some(tab_idx))
            } else {
                Message::tab_switch_reply(None)
            }
        }),

        Message::Filter { pid, filter } if is_for_me(pid) => {
            app.map(|app| Message::filter_reply(apply_filter(app, filter)))
        }
        Message::Select { pid, columns } if is_for_me(pid) => {
            app.map(|app| Message::select_reply(apply_select(app, columns)))
        }
        Message::Order { pid, order_by } if is_for_me(pid) => {
            app.map(|app| Message::order_reply(apply_order(app, order_by)))
        }
        Message::RmTab { pid, tab_idx } if is_for_me(pid) => app.map(|app| {
            if tab_idx < app.tabs().len() {
                handler::message::Message::TabsRemove(tab_idx).enqueue();
                Message::rm_tab_reply(Some(tab_idx))
            } else {
                Message::rm_tab_reply(None)
            }
        }),
        Message::RowSelect { pid, row_idx } if is_for_me(pid) => app.map(|app| {
            let height = current_query(app)
                .and_then(|query| read_shape(&query))
                .map_or(0, |shape| shape.height);
            if row_idx < height {
                handler::message::Message::PaneTableSelect(row_idx).enqueue();
                Message::row_select_reply(Some(row_idx))
            } else {
                Message::row_select_reply(None)
            }
        }),
        Message::Rows { pid, offset, count } if is_for_me(pid) => app.map(|app| {
            Message::rows_reply(
                read_rows(app, offset, count)
                    .map_err(|err| format!("Reading rows failed: {err:#}")),
            )
        }),
        Message::Export { pid, spec } if is_for_me(pid) => {
            app.map(|app| Message::export_reply(apply_export(app, spec)))
        }

        _ => None,
    }
}

fn read_schema() -> AppResult<Schema> {
    let tables = db_schema::Fetcher::new()
        .with_views(true)
        .run()
        .recv_blocking()?;
    let schema = tables
        .iter()
        .map(|table| {
            let summary = table
                .query()
                .and_then(|query| summary::Fetcher::new(query).run().recv_blocking());
            let info = match &summary {
                Ok(summary) => summary.into(),
                Err(_) => table.into(),
            };
            (table.name().to_owned(), info)
        })
        .collect();
    Ok(Schema { schema })
}

fn open_query(sql: &str) -> AppResult<Shape> {
    let query = Query::new(sql)?;
    let shape = read_shape(&query)?;
    let description = TableDescription::Query(sql.to_owned());
    handler::message::Message::TabsAddPane(query, description).enqueue();
    Ok(shape)
}

fn apply_filter(app: &App, filter: String) -> Result<Shape, String> {
    current_query(app)
        .and_then(|query| Filter::new(filter.as_str()).build(&query))
        .and_then(|query| {
            let toast = format!("Filter '{filter}' applied");
            push_view(query, TableDescription::Filter(filter.clone()), toast)
        })
        .map_err(|err| format!("Filter '{filter}' failed: {err}"))
}

fn apply_select(app: &App, columns: String) -> Result<Shape, String> {
    current_query(app)
        .and_then(|query| Select::new(columns.as_str()).build(&query))
        .and_then(|query| {
            let toast = format!("Column selection '{columns}' occurred");
            push_view(query, TableDescription::Select(columns.clone()), toast)
        })
        .map_err(|err| format!("Column selection '{columns}' failed: {err}"))
}

fn apply_order(app: &App, order_by: String) -> Result<Shape, String> {
    current_query(app)
        .and_then(|query| Sort::new(order_by.as_str()).build(&query))
        .and_then(|query| {
            let toast = format!("Data frame ordered by '{order_by}'");
            push_view(query, TableDescription::Order(order_by.clone()), toast)
        })
        .map_err(|err| format!("Ordering by '{order_by}' failed: {err}"))
}

fn push_view(query: Query, description: TableDescription, toast: String) -> AppResult<Shape> {
    let shape = read_shape(&query)?;
    handler::message::Message::PanePushQuery(query, description).enqueue();
    handler::message::Message::AppShowToast(toast).enqueue();
    Ok(shape)
}

fn apply_export(app: &App, spec: ExportSpec) -> Result<PathBuf, String> {
    let path = spec.path().to_path_buf();
    match current_query(app).and_then(|query| export(query, spec)) {
        Ok(()) => {
            handler::message::Message::AppShowToast(format!(
                "Table exported to '{}'",
                path.display()
            ))
            .enqueue();
            Ok(path)
        }
        Err(err) => Err(format!("Export to '{}' failed: {err:#}", path.display())),
    }
}

fn export(query: Query, spec: ExportSpec) -> AppResult<()> {
    match spec {
        ExportSpec::Csv {
            path,
            separator,
            quote_char,
            no_header,
        } => exporters::Csv::new()
            .with_delim(separator)
            .with_quote(quote_char)
            .with_header(!no_header)
            .run(query, path),
        ExportSpec::Tsv {
            path,
            quote_char,
            no_header,
        } => exporters::Csv::new()
            .with_delim('\t')
            .with_quote(quote_char)
            .with_header(!no_header)
            .run(query, path),
        ExportSpec::Json { path } => exporters::Json::new(token::<extensions::Json>()?)
            .with_array(true)
            .run(query, path),
        ExportSpec::Jsonl { path } => exporters::Json::new(token::<extensions::Json>()?)
            .with_array(false)
            .run(query, path),
        ExportSpec::Parquet { path } => {
            exporters::Parquet::new(token::<extensions::Parquet>()?).run(query, path)
        }
        ExportSpec::Avro { path } => {
            exporters::Avro::new(token::<extensions::Avro>()?).run(query, path)
        }
        ExportSpec::Arrow { .. } => bail!("exporting to Arrow is not supported"),
        ExportSpec::Markdown { .. } => bail!("exporting to Markdown is not supported"),
    }
    .recv_blocking()
}

fn read_rows(app: &App, offset: Option<usize>, count: Option<usize>) -> AppResult<Rows> {
    let table = current_pane(app)?.table();
    let offset = offset.unwrap_or(table.offset());
    let count = count.unwrap_or(table.rendered_rows());
    let range = offset..offset.saturating_add(count);
    let records = rows::Fetcher::new(table.query().clone(), range)
        .run()
        .recv_blocking()?;
    Ok(Rows {
        offset,
        total: read_shape(table.query())?.height,
        records: serde_json::to_string(&records)?,
    })
}

fn read_shape(query: &Query) -> AppResult<Shape> {
    let shape = shape::Fetcher::new(query.clone()).run().recv_blocking()?;
    Ok(shape.into())
}

fn current_pane(app: &App) -> AppResult<&Pane> {
    app.tabs()
        .selected()
        .ok_or_else(|| anyhow!("no tab is open"))
}

fn current_query(app: &App) -> AppResult<Query> {
    Ok(current_pane(app)?.table().query().clone())
}

fn is_for_me(pid: u32) -> bool {
    std::process::id() == pid
}

fn import(spec: ImportSpec) -> AppResult<Vec<String>> {
    let (source, import) = importer(spec)?;
    let path = match source.parse()? {
        Source::File(path) => path,
        Source::Stdin => sql::temp_path()?,
        Source::Url(_) => bail!("importing from a URL is not supported, download the file first"),
    };
    let imported = ImportJob::new(&import, &path, source).wait()?;
    Ok(imported
        .tables()
        .iter()
        .map(|table| table.name().to_owned())
        .collect())
}

fn importer(spec: ImportSpec) -> AppResult<(String, Import)> {
    Ok(match spec {
        ImportSpec::Csv {
            source,
            separator,
            quote_char,
            no_header,
            ignore_errors,
            truncate_ragged_lines,
            max_rows,
        } => {
            reject_max_rows(max_rows)?;
            let importer = importers::Csv::new()
                .with_delim(separator)
                .with_quote(quote_char)
                .with_header(!no_header)
                .with_ignore_errors(ignore_errors);
            let importer = match truncate_ragged_lines {
                true => importer.with_strict_mode(false).with_null_padding(true),
                false => importer,
            };
            (source, Import::new(move |path| importer.run(path)))
        }
        ImportSpec::Parquet { source, max_rows } => {
            reject_max_rows(max_rows)?;
            let importer = importers::Parquet::new(token::<extensions::Parquet>()?);
            (source, Import::new(move |path| importer.run(path)))
        }
        ImportSpec::Json {
            source,
            ignore_errors,
            max_rows,
        } => {
            reject_max_rows(max_rows)?;
            (source, json(importers::JsonFormat::Auto, ignore_errors)?)
        }
        ImportSpec::Jsonl {
            source,
            ignore_errors,
            max_rows,
        } => {
            reject_max_rows(max_rows)?;
            let format = importers::JsonFormat::NewlineDelimited;
            (source, json(format, ignore_errors)?)
        }
        ImportSpec::Arrow { source, max_rows } => {
            reject_max_rows(max_rows)?;
            let import = Import::new(|path| importers::Arrow::new().run(path));
            (source, import)
        }
        ImportSpec::Avro { source, max_rows } => {
            reject_max_rows(max_rows)?;
            let importer = importers::Avro::new(token::<extensions::Avro>()?);
            (source, Import::new(move |path| importer.run(path)))
        }
        ImportSpec::Fwf {
            source,
            widths,
            separator_length,
            no_flexible_width,
            no_header,
        } => {
            let importer = importers::Fwf::new()
                .with_separator_length(u64::try_from(separator_length)?)
                .with_flexible_width(!no_flexible_width)
                .with_header(!no_header);
            let widths = parse_widths(&widths)?;
            let importer = match widths.is_empty() {
                true => importer,
                false => importer.with_widths(widths),
            };
            (source, Import::new(move |path| importer.run(path)))
        }
        ImportSpec::Sqlite { source, sqlite_key } => {
            if sqlite_key.is_some() {
                bail!("encrypted SQLite files are not supported");
            }
            let importer = importers::Sqlite::new(token::<extensions::SqliteScanner>()?);
            (source, Import::new(move |path| importer.run(path)))
        }
        ImportSpec::Excel { source } => {
            let importer = importers::Excel::new(token::<extensions::Excel>()?);
            (source, Import::new(move |path| importer.run(path)))
        }
        ImportSpec::Logfmt { source } => {
            let import = Import::new(|path| importers::Logfmt::new().run(path));
            (source, import)
        }
        ImportSpec::Html { source } => {
            let import = Import::new(|path| importers::Html::new().run(path));
            (source, import)
        }
        ImportSpec::Markdown { source } => {
            let import = Import::new(|path| importers::Markdown::new().run(path));
            (source, import)
        }
    })
}

fn json(format: importers::JsonFormat, ignore_errors: bool) -> AppResult<Import> {
    let importer = importers::Json::new(token::<extensions::Json>()?).with_format(format);
    let importer = match ignore_errors {
        true => importer.with_ignore_errors(true),
        false => importer,
    };
    Ok(Import::new(move |path| importer.run(path)))
}

fn reject_max_rows(max_rows: Option<usize>) -> AppResult<()> {
    match max_rows {
        Some(_) => bail!("--max-rows is not supported"),
        None => Ok(()),
    }
}

fn parse_widths(widths: &str) -> AppResult<Vec<u64>> {
    Ok(widths
        .split(',')
        .map(str::trim)
        .filter(|width| !width.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()?)
}

fn token<E: Extension>() -> AppResult<Token<E>> {
    IsInstalled::new().run().recv_blocking()?.ok_or_else(|| {
        anyhow!(
            "DuckDB's '{}' extension is not installed, \
             use the import or export command in the app once to download it",
            E::as_sql()
        )
    })
}

#[cfg(test)]
mod tests {
    use std::{path::Path, process::id};

    use super::*;
    use crate::new_tui::{
        component::{Component, FocusState},
        tabs::Tabs,
    };

    fn app(sql: &str) -> App {
        App::new(Tabs::new(vec![Pane::new(
            Query::new(sql).unwrap(),
            TableDescription::Table("numbers".to_owned()),
        )]))
    }

    fn numbers() -> App {
        app("SELECT range AS n, 'row ' || range AS s FROM range(10)")
    }

    fn shape(result: Result<Shape, String>) -> (usize, usize) {
        let shape = result.unwrap();
        (shape.height, shape.width)
    }

    fn export_spec(dir: &Path, name: &str, spec: impl FnOnce(PathBuf) -> ExportSpec) -> Message {
        Message::Export {
            pid: id(),
            spec: spec(dir.join(name)),
        }
    }

    #[test]
    fn other_processes_are_ignored() {
        let app = numbers();
        assert!(handle(Message::tabs(id() + 1), Some(&app)).is_none());
        assert!(handle(Message::filter(id() + 1, "n > 1"), Some(&app)).is_none());
        assert!(matches!(
            handle(Message::ps(), None),
            Some(Message::PsReply { pid }) if pid == id()
        ));
    }

    #[test]
    fn views_report_their_shape() {
        let app = numbers();
        match handle(Message::filter(id(), "n > 5"), Some(&app)) {
            Some(Message::FilterReply { result, .. }) => assert_eq!(shape(result), (4, 2)),
            reply => panic!("unexpected reply: {reply:?}"),
        }
        match handle(Message::select(id(), "n * 2 AS d"), Some(&app)) {
            Some(Message::SelectReply { result, .. }) => assert_eq!(shape(result), (10, 1)),
            reply => panic!("unexpected reply: {reply:?}"),
        }
        match handle(Message::order(id(), "n DESC"), Some(&app)) {
            Some(Message::OrderReply { result, .. }) => assert_eq!(shape(result), (10, 2)),
            reply => panic!("unexpected reply: {reply:?}"),
        }
        match handle(Message::sql(id(), "SELECT 1 AS a"), Some(&app)) {
            Some(Message::SqlReplay { result, .. }) => assert_eq!(shape(result), (1, 1)),
            reply => panic!("unexpected reply: {reply:?}"),
        }
    }

    #[test]
    fn mistakes_are_reported() {
        let app = numbers();
        match handle(Message::filter(id(), "missing > 5"), Some(&app)) {
            Some(Message::FilterReply { result, .. }) => {
                let err = result.unwrap_err();
                assert!(err.starts_with("Filter 'missing > 5' failed"), "{err}");
            }
            reply => panic!("unexpected reply: {reply:?}"),
        }
        let empty = App::new(Tabs::new(Vec::new()));
        match handle(Message::rows(id(), None, None), Some(&empty)) {
            Some(Message::RowsReply { result, .. }) => {
                assert!(result.unwrap_err().contains("no tab is open"));
            }
            reply => panic!("unexpected reply: {reply:?}"),
        }
    }

    #[test]
    fn rows_default_to_the_screen() {
        let mut app = numbers();
        let area = ratatui::layout::Rect::new(0, 0, 60, 6);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        app.render(area, &mut buf, FocusState::Focused);
        let rows = |offset, count| match handle(Message::rows(id(), offset, count), Some(&app)) {
            Some(Message::RowsReply { result, .. }) => result.unwrap().to_json().unwrap(),
            reply => panic!("unexpected reply: {reply:?}"),
        };
        assert_eq!(rows(None, None)["rows"].as_array().unwrap().len(), 3);
        assert_eq!(
            rows(Some(8), Some(5)),
            serde_json::json!({
                "offset": 8,
                "total": 10,
                "rows": [{"n": 8, "s": "row 8"}, {"n": 9, "s": "row 9"}],
            })
        );
    }

    #[test]
    fn only_existing_rows_and_tabs_can_be_picked() {
        let app = numbers();
        for (row, reply) in [(9, Some(9)), (10, None)] {
            assert!(matches!(
                handle(Message::row_select(id(), row), Some(&app)),
                Some(Message::RowSelectReply { new_row_idx, .. }) if new_row_idx == reply
            ));
        }
        for (tab, reply) in [(0, Some(0)), (1, None)] {
            assert!(matches!(
                handle(Message::tab_switch(id(), tab), Some(&app)),
                Some(Message::TabSwitchReply { new_tab_idx, .. }) if new_tab_idx == reply
            ));
            assert!(matches!(
                handle(Message::rm_tab(id(), tab), Some(&app)),
                Some(Message::RmTabReply { removed_tab_idx, .. }) if removed_tab_idx == reply
            ));
        }
    }

    #[test]
    fn tabs_list_their_columns() {
        let app = app("SELECT 1.5::DECIMAL(5, 2) AS price, 'x' AS name");
        let reply = handle(Message::tabs(id()), Some(&app)).unwrap();
        let Message::TabsReply { tabs, .. } = reply else {
            panic!("unexpected reply: {reply:?}");
        };
        let tabs = serde_json::to_value(&tabs).unwrap();
        let table = &tabs["tabs"][0]["table_stack"][0];
        assert_eq!(
            table["schema"],
            serde_json::json!([
                {"name": "price", "dtype": "DECIMAL(5,2)"},
                {"name": "name", "dtype": "VARCHAR"},
            ])
        );
        assert_eq!(
            table["description"],
            serde_json::json!({"key": "Table", "val": "numbers"})
        );
    }

    #[test]
    fn imported_files_show_up_in_the_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ctl_import.csv");
        std::fs::write(&path, "a;b\n1;x\n;y\n").unwrap();
        let spec = |max_rows| Message::Import {
            pid: id(),
            spec: ImportSpec::Csv {
                source: path.to_str().unwrap().to_owned(),
                separator: ';',
                quote_char: '"',
                no_header: false,
                ignore_errors: false,
                truncate_ragged_lines: false,
                max_rows,
            },
        };
        match handle(spec(Some(1)), None) {
            Some(Message::ImportReply { result, .. }) => {
                assert!(result.unwrap_err().contains("--max-rows"));
            }
            reply => panic!("unexpected reply: {reply:?}"),
        }
        match handle(spec(None), None) {
            Some(Message::ImportReply { result, .. }) => {
                assert_eq!(result.unwrap(), ["ctl_import"]);
            }
            reply => panic!("unexpected reply: {reply:?}"),
        }
        let reply = handle(Message::schema(id()), None).unwrap();
        let Message::SchemaReplay { result, .. } = reply else {
            panic!("unexpected reply: {reply:?}");
        };
        let schema = serde_json::to_value(result.unwrap()).unwrap();
        assert_eq!(
            schema["schema"]["ctl_import"],
            serde_json::json!({
                "height": 2,
                "width": 2,
                "schema": {
                    "a": {"dtype": "BIGINT", "null_percentage": 50.0, "min": "1", "max": "1"},
                    "b": {"dtype": "VARCHAR", "null_percentage": 0.0, "min": "x", "max": "y"},
                },
            })
        );
    }

    #[test]
    fn tables_are_exported() {
        let app = app("SELECT 1 AS a, 'x' AS b");
        let dir = tempfile::tempdir().unwrap();
        let csv = export_spec(dir.path(), "t.csv", |path| ExportSpec::Csv {
            path,
            separator: ';',
            quote_char: '"',
            no_header: true,
        });
        match handle(csv, Some(&app)) {
            Some(Message::ExportReply { result, .. }) => {
                assert_eq!(std::fs::read_to_string(result.unwrap()).unwrap(), "1;x\n");
            }
            reply => panic!("unexpected reply: {reply:?}"),
        }
        let arrow = export_spec(dir.path(), "t.arrow", |path| ExportSpec::Arrow { path });
        match handle(arrow, Some(&app)) {
            Some(Message::ExportReply { result, .. }) => {
                assert!(result.unwrap_err().contains("not supported"));
            }
            reply => panic!("unexpected reply: {reply:?}"),
        }
    }
}
