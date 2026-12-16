use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Flex, Layout, Rect},
};

use crate::{
    handler::message::{Message, UnwrapOrEnqueueError},
    misc::config::config,
    new_tui::{
        component::{Component, FocusState},
        error_popup::ErrorPopup,
        layouts::notification::NotificationLayout,
        popups::{
            about::About,
            command_palette::CommandPalette,
            download_notif::DownloadNotification,
            importer::Importer,
            importers::{
                arrow::ArrowImporter, avro::AvroImporter, csv::CsvImporter, excel::ExcelImporter,
                fwf::FwfImporter, html::HtmlImporter, json::JsonImporter, jsonl::JsonlImporter,
                logfmt::LogfmtImporter, markdown::MarkdownImporter, parquet::ParquetImporter,
                sqlite::SqliteImporter, tsv::TsvImporter,
            },
            pickers::{fp_precision_picker::FpPrecisionPicker, sql_query_picker::SqlQueryPicker},
            theme_selector::ThemeSelector,
        },
        schema::schema::Schema,
        tabs::Tabs,
        toast::Toast,
    },
};

pub mod loader;

#[derive(Debug)]
pub struct App {
    tabs: Tabs,
    overlay: Option<Overlay>,
    schema: Option<Schema>,
    toast: Option<Toast>,
    downloads: Vec<DownloadNotification>,
    running: bool,
}

impl App {
    pub fn new(tabs: Tabs) -> Self {
        Self {
            tabs,
            overlay: None,
            schema: None,
            toast: None,
            downloads: Vec::new(),
            running: true,
        }
    }

    pub fn tabs(&self) -> &Tabs {
        &self.tabs
    }

    pub fn running(&self) -> bool {
        self.running
    }

    fn show(&mut self, overlay: Overlay) {
        self.overlay = Some(overlay);
    }

    fn show_sql_query_picker(&mut self) {
        let (current, columns) = match self.tabs.selected_mut() {
            Some(pane) => (
                Some(pane.table().query().clone()),
                pane.columns().unwrap_or_default(),
            ),
            None => (None, Vec::new()),
        };
        let columns = columns.into_iter().map(|(name, _)| name).collect();
        self.show(Overlay::SqlQueryPicker(SqlQueryPicker::new(
            current, columns,
        )));
    }
}

impl Component for App {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _focus_state: FocusState) {
        let base_focus = match &self.overlay {
            Some(_) => FocusState::NotFocused,
            None => FocusState::Focused,
        };
        match &mut self.schema {
            Some(schema) => schema.render(area, buf, base_focus),
            None => self.tabs.render(area, buf, base_focus),
        }
        if let Some(overlay) = &mut self.overlay {
            overlay.responder().render(area, buf, FocusState::Focused);
        }

        let areas = Layout::new(
            Direction::Vertical,
            self.downloads.iter().map(|_| Constraint::Length(3)),
        )
        .flex(Flex::End)
        .split(NotificationLayout::default().area(area));
        for (download, area) in self.downloads.iter_mut().zip(areas.iter()) {
            download.render(*area, buf, FocusState::NotFocused);
        }

        if let Some(toast) = &mut self.toast {
            toast.render(area, buf, FocusState::NotFocused);
        }
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        if let Some(overlay) = &mut self.overlay {
            overlay.responder().handle(event);
            return true;
        }
        let handled = match &mut self.schema {
            Some(schema) => schema.handle(event),
            None => self.tabs.handle(event),
        };
        handled
            || match (event.code, event.modifiers) {
                (KeyCode::Char(':'), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                    self.show(Overlay::CommandPicker(CommandPalette::default()));
                    true
                }
                (KeyCode::Char('Q'), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                    self.running = false;
                    true
                }
                _ => false,
            }
    }

    fn update(&mut self, action: &Message) {
        match action {
            Message::Quit => self.running = false,
            Message::AppDismissOverlay => self.overlay = None,
            Message::AppShowError(message) => {
                self.show(Overlay::Error(ErrorPopup::new(message)));
            }
            Message::AppShowToast(message) => self.toast = Some(Toast::new(message)),
            Message::AppShowAbout => self.show(Overlay::About(About::default())),
            Message::AppShowCommandPicker => {
                self.show(Overlay::CommandPicker(CommandPalette::default()));
            }
            Message::AppShowThemeSelector => {
                self.show(Overlay::ThemeSelector(ThemeSelector::default()));
            }
            Message::AppShowFpPrecisionPicker => {
                self.show(Overlay::FpPrecisionPicker(FpPrecisionPicker::default()));
            }
            Message::AppShowSchema => self.schema = Some(Schema::new()),
            Message::AppDismissSchema => self.schema = None,
            Message::AppShowSqlQuery => self.show_sql_query_picker(),
            Message::AppReloadConfig => {
                config().reload().unwrap_or_enqueue_error();
            }
            Message::AppDownloadTable(url, import) => {
                let download = DownloadNotification::new(url.clone(), import.clone());
                self.downloads.push(download);
            }
            Message::AppShowImporter => self.show(Overlay::Import(Importer::default())),
            Message::AppShowArrowImporter => {
                self.show(Overlay::ImportArrow(ArrowImporter::default()));
            }
            Message::AppShowAvroImporter => {
                self.show(Overlay::ImportAvro(AvroImporter::default()));
            }
            Message::AppShowCsvImporter => {
                self.show(Overlay::ImportCsv(CsvImporter::default()));
            }
            Message::AppShowExcelImporter => {
                self.show(Overlay::ImportExcel(ExcelImporter::default()));
            }
            Message::AppShowFwfImporter => {
                self.show(Overlay::ImportFwf(FwfImporter::default()));
            }
            Message::AppShowHtmlImporter => {
                self.show(Overlay::ImportHtml(HtmlImporter::default()));
            }
            Message::AppShowJsonImporter => {
                self.show(Overlay::ImportJson(JsonImporter::default()));
            }
            Message::AppShowJsonlImporter => {
                self.show(Overlay::ImportJsonl(JsonlImporter::default()));
            }
            Message::AppShowLogfmtImporter => {
                self.show(Overlay::ImportLogfmt(LogfmtImporter::default()));
            }
            Message::AppShowMarkdownImporter => {
                self.show(Overlay::ImportMarkdown(MarkdownImporter::default()));
            }
            Message::AppShowParquetImporter => {
                self.show(Overlay::ImportParquet(ParquetImporter::default()));
            }
            Message::AppShowSqliteImporter => {
                self.show(Overlay::ImportSqlite(SqliteImporter::default()));
            }
            Message::AppShowTsvImporter => {
                self.show(Overlay::ImportTsv(TsvImporter::default()));
            }
            _ => (),
        }
        if let Some(overlay) = &mut self.overlay {
            overlay.responder().update(action);
        }
        if let Some(schema) = &mut self.schema {
            schema.update(action);
        }
        self.tabs.update(action);
    }

    fn tick(&mut self) {
        if let Some(overlay) = &mut self.overlay {
            overlay.responder().tick();
        }
        if let Some(schema) = &mut self.schema {
            schema.tick();
        }
        self.toast.take_if(|toast| toast.is_finished());
        for download in &mut self.downloads {
            download.tick();
        }
        self.downloads.retain(DownloadNotification::is_running);
        self.tabs.tick();
    }
}

#[derive(Debug)]
enum Overlay {
    About(About),
    Error(ErrorPopup),
    CommandPicker(CommandPalette),
    ThemeSelector(ThemeSelector),
    FpPrecisionPicker(FpPrecisionPicker),
    SqlQueryPicker(SqlQueryPicker),
    Import(Importer),
    ImportArrow(ArrowImporter),
    ImportAvro(AvroImporter),
    ImportCsv(CsvImporter),
    ImportExcel(ExcelImporter),
    ImportFwf(FwfImporter),
    ImportHtml(HtmlImporter),
    ImportJson(JsonImporter),
    ImportJsonl(JsonlImporter),
    ImportLogfmt(LogfmtImporter),
    ImportMarkdown(MarkdownImporter),
    ImportParquet(ParquetImporter),
    ImportSqlite(SqliteImporter),
    ImportTsv(TsvImporter),
}

impl Overlay {
    fn responder(&mut self) -> &mut dyn Component {
        match self {
            Overlay::About(about) => about,
            Overlay::Error(error) => error,
            Overlay::CommandPicker(command_palette) => command_palette,
            Overlay::ThemeSelector(theme_selector) => theme_selector,
            Overlay::FpPrecisionPicker(fp_precision_picker) => fp_precision_picker,
            Overlay::SqlQueryPicker(sql_query_picker) => sql_query_picker,
            Overlay::Import(importer) => importer,
            Overlay::ImportArrow(importer) => importer,
            Overlay::ImportAvro(importer) => importer,
            Overlay::ImportCsv(importer) => importer,
            Overlay::ImportExcel(importer) => importer,
            Overlay::ImportFwf(importer) => importer,
            Overlay::ImportHtml(importer) => importer,
            Overlay::ImportJson(importer) => importer,
            Overlay::ImportJsonl(importer) => importer,
            Overlay::ImportLogfmt(importer) => importer,
            Overlay::ImportMarkdown(importer) => importer,
            Overlay::ImportParquet(importer) => importer,
            Overlay::ImportSqlite(importer) => importer,
            Overlay::ImportTsv(importer) => importer,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::{
        new_tui::pane::{Pane, TableDescription},
        sql::Query,
    };

    fn app(sql: &str) -> App {
        App::new(Tabs::new(vec![Pane::new(
            Query::new(sql).unwrap(),
            TableDescription::Table("people".to_owned()),
        )]))
    }

    fn draw(app: &mut App) -> String {
        let area = Rect::new(0, 0, 120, 30);
        let mut buf = Buffer::empty(area);
        app.render(area, &mut buf, FocusState::Focused);
        (0..area.height)
            .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect::<Vec<String>>()
            .join("\n")
    }

    fn draw_until(app: &mut App, text: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            app.tick();
            let frame = draw(app);
            if frame.contains(text) {
                return frame;
            }
            assert!(
                Instant::now() < deadline,
                "'{text}' never showed up:\n{frame}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn table_is_shown_and_can_be_quit() {
        let mut app = app("SELECT 'Ada' AS name, 36 AS age");
        let frame = draw_until(&mut app, "Ada");
        assert!(frame.contains("Shape  1 x 2"), "{frame}");
        assert!(app.running());
        press(&mut app, KeyCode::Char('Q'));
        assert!(!app.running());
    }

    #[test]
    fn overlays_open_over_the_table() {
        let mut app = app("SELECT 1 AS a");
        press(&mut app, KeyCode::Char(':'));
        assert!(matches!(app.overlay, Some(Overlay::CommandPicker(_))));
        app.update(&Message::AppShowSqlQuery);
        assert!(draw(&mut app).contains("SQL"));
        app.update(&Message::AppShowError("something broke".to_owned()));
        assert!(draw(&mut app).contains("something broke"));
        app.update(&Message::AppDismissOverlay);
        assert!(app.overlay.is_none());
        app.update(&Message::AppShowToast("all good".to_owned()));
        assert!(draw(&mut app).contains("all good"));
    }

    #[test]
    fn every_importer_can_be_opened() {
        let mut app = app("SELECT 1 AS a");
        for message in [
            Message::AppShowArrowImporter,
            Message::AppShowAvroImporter,
            Message::AppShowCsvImporter,
            Message::AppShowExcelImporter,
            Message::AppShowFwfImporter,
            Message::AppShowHtmlImporter,
            Message::AppShowJsonImporter,
            Message::AppShowJsonlImporter,
            Message::AppShowLogfmtImporter,
            Message::AppShowMarkdownImporter,
            Message::AppShowParquetImporter,
            Message::AppShowSqliteImporter,
            Message::AppShowTsvImporter,
        ] {
            app.overlay = None;
            app.update(&message);
            let frame = draw(&mut app);
            assert!(frame.contains("Import Source"), "{message:?}\n{frame}");
        }
    }

    #[test]
    fn schema_replaces_the_tabs_until_dismissed() {
        let mut app = app("SELECT 1 AS a");
        app.update(&Message::AppShowSchema);
        assert!(app.schema.is_some());
        draw(&mut app);
        app.update(&Message::AppDismissSchema);
        assert!(draw_until(&mut app, "people").contains("Table"));
    }

    #[test]
    fn filters_reach_the_selected_pane() {
        let mut app = app("SELECT range AS n FROM range(10)");
        app.update(&Message::PanePushQuery(
            Query::new("SELECT range AS n FROM range(3)").unwrap(),
            TableDescription::Filter("n < 3".to_owned()),
        ));
        let frame = draw_until(&mut app, "Shape  3 x 1");
        assert!(frame.contains("Filter  n < 3"), "{frame}");
    }
}
