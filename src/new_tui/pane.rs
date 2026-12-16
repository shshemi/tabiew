use anyhow::bail;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rand::RngExt;
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    widgets::{Block, Widget},
};

use crate::{
    AppResult,
    collections::non_empty_stack::NonEmptyStack,
    handler::message::{Message, UnwrapOrEnqueueError},
    misc::config::config,
    new_tui::{
        app_default::AppDefault,
        component::{Component, FocusState},
        icons,
        layouts::status_bar::StatusBarLayout,
        misc::{external_editor::edit_in_external_editor, table::Fetch},
        plots::{histogram_plot::HistogramPlot, scatter_plot::ScatterPlot},
        popups::{
            column_caster::{self, ColumnCaster},
            data_frame_info::DataFrameInfo,
            exporter::Exporter,
            exporters::{
                self, avro::AvroExporter, csv::CsvExporter, json::JsonExporter,
                jsonl::JsonlExporter, parquet::ParquetExporter, tsv::TsvExporter,
            },
            go_to_line::GoToLine,
            histogram_builder::{self, HistogramBuilder},
            pickers::inline_query_picker::{InlineQueryPicker, QueryType},
            scatter_plot_builder::{self, ScatterPlotBuilder},
            table_registerer::TableRegisterer,
            wizard::Wizard,
        },
        search_bar::{SearchBar, SearchType},
        sheet::Sheet,
        table::Table,
        widgets::status_bar::StatusBar,
    },
    sql::{Query, Type},
};

#[derive(Debug)]
pub struct Pane {
    tstack: NonEmptyStack<Table>,
    dstack: NonEmptyStack<TableDescription>,
    sheet: Option<Sheet>,
    modal: Option<Modal>,
}

impl Pane {
    pub fn new(query: Query, description: TableDescription) -> Self {
        Self {
            tstack: NonEmptyStack::new(table(query).with_selected(0).with_extended_column()),
            dstack: NonEmptyStack::new(description),
            sheet: None,
            modal: None,
        }
    }

    pub fn table(&self) -> &Table {
        self.tstack.last()
    }

    pub fn description(&self) -> &TableDescription {
        self.dstack.last()
    }

    pub fn iter_descriptions(&self) -> impl DoubleEndedIterator<Item = &TableDescription> {
        self.dstack.iter()
    }

    pub fn iter_tables(&self) -> impl DoubleEndedIterator<Item = &Table> {
        self.tstack.iter()
    }

    pub fn title(&self) -> &str {
        self.dstack.base().description()
    }

    pub fn show_sheet(&mut self) {
        if self.sheet.is_none() {
            let table = self.tstack.last();
            self.sheet = Some(Sheet::new(table.query(), table.selected()));
        }
    }

    fn dismiss_sheet(&mut self) {
        self.sheet.take();
    }

    fn push_query(&mut self, query: Query, description: TableDescription) {
        let last = self.tstack.last();
        let table = table(query)
            .with_selected(last.selected())
            .with_column_mode(last.column_mode());
        self.tstack.push(table);
        self.dstack.push(description);
    }

    fn pop_query(&mut self) {
        self.tstack.pop();
        self.dstack.pop();
    }

    fn select(&mut self, idx: usize) {
        self.tstack.last_mut().select(idx);
    }

    fn select_random(&mut self) {
        let height = match self.tstack.last_mut().info() {
            Some(Fetch::Value(info)) => info.shape().height(),
            Some(Fetch::Fetching) | None => 0,
        };
        if height > 0 {
            self.select(rand::rng().random_range(0..height));
        }
    }

    fn show_go_to_line_with_value(&mut self, value: usize) {
        if let Some(selected) = self.tstack.last().selected() {
            self.modal = Some(Modal::GoToLine(GoToLine::new(selected).with_value(value)));
            self.select(value.saturating_sub(1));
        }
    }

    fn show_inline_query_picker(&mut self, query_type: QueryType) {
        let columns = self
            .columns()
            .unwrap_or_default()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        self.modal = Some(Modal::InlineQueryPicker(InlineQueryPicker::new(
            self.tstack.last().query().clone(),
            columns,
            query_type,
        )));
    }

    fn show_data_frame_info(&mut self) {
        self.modal = Some(Modal::DataFrameInfo(DataFrameInfo::new(
            self.tstack.last().query().clone(),
            self.dstack.last().clone(),
        )));
    }

    fn show_column_caster(&mut self) -> AppResult<()> {
        let columns = self.columns()?;
        let query = self.tstack.last().query().clone();
        self.modal = Some(Modal::ColumnCaster(Wizard::new(column_caster::State::new(
            query, columns,
        ))));
        Ok(())
    }

    fn show_histogram_builder(&mut self) -> AppResult<()> {
        let columns = self.columns()?;
        self.modal = Some(Modal::HistogramBuilder(Wizard::new(
            histogram_builder::State::new(columns),
        )));
        Ok(())
    }

    fn show_histogram(&mut self, column: &str, buckets: usize) {
        let query = self.tstack.last().query().clone();
        self.modal = Some(Modal::HistogramPlot(match buckets {
            0 => HistogramPlot::discrete(query, column),
            buckets => HistogramPlot::continuous(query, column, buckets),
        }));
    }

    fn show_scatter_plot_builder(&mut self) -> AppResult<()> {
        let columns = self.columns()?;
        self.modal = Some(Modal::ScatterPlotBuilder(Wizard::new(
            scatter_plot_builder::State::new(columns),
        )));
        Ok(())
    }

    fn show_scatter_plot(&mut self, x: &str, y: &str, group_by: Option<&str>) {
        let query = self.tstack.last().query().clone();
        self.modal = Some(Modal::ScatterPlot(ScatterPlot::new(query, x, y, group_by)));
    }

    fn show_table_registerer(&mut self) {
        let query = self.tstack.last().query().clone();
        self.modal = Some(Modal::TableRegisterer(TableRegisterer::new(query)));
    }

    fn exporter<O: exporters::Options>(&self) -> Wizard<exporters::State<O>> {
        Wizard::new(exporters::State::new(self.tstack.last().query().clone()))
    }

    fn edit_in_external_editor(&mut self) -> AppResult<()> {
        let query = edit_in_external_editor(self.tstack.last().query())?;
        self.push_query(
            query,
            TableDescription::Table("Manual edit using $EDITOR".to_owned()),
        );
        Ok(())
    }

    fn show_search(&mut self, search_type: SearchType) {
        let query = self.tstack.last().query().clone();
        self.modal = Some(Modal::SearchBar(SearchBar::new(query, search_type)));
    }

    fn update_search(&mut self) -> AppResult<()> {
        let Some(Modal::SearchBar(search_bar)) = &mut self.modal else {
            return Ok(());
        };
        let started = search_bar.started();
        if let Some(query) = search_bar.latest() {
            let query = query?;
            let description = search_bar.description();
            if started {
                self.tstack.last_mut().set_query(query);
                *self.dstack.last_mut() = description;
            } else {
                self.push_query(query, description);
            }
        }
        Ok(())
    }

    pub fn columns(&mut self) -> AppResult<Vec<(String, Type)>> {
        match self.tstack.last_mut().info() {
            Some(Fetch::Value(info)) => Ok(info
                .iter()
                .map(|column| (column.name().to_owned(), column.dtype().clone()))
                .collect()),
            Some(Fetch::Fetching) => bail!("The table is still loading"),
            None => bail!("The table failed to load"),
        }
    }

    fn dismiss_modal(&mut self) {
        self.modal.take();
    }

    fn render_table(&mut self, area: Rect, buf: &mut Buffer, focus_state: FocusState) {
        let block = Block::app_default();
        let table_area = block.inner(area);
        block.render(area, buf);
        self.tstack.last_mut().render(table_area, buf, focus_state);
        StatusBar::new(self.tstack.last_mut(), self.dstack.iter())
            .render(StatusBarLayout::new().area(area), buf);
    }
}

impl Component for Pane {
    fn render(&mut self, area: Rect, buf: &mut Buffer, focus_state: FocusState) {
        self.tstack
            .last_mut()
            .set_gutter_visibility(config().show_table_row_numbers());
        let areas = Areas::new(self, area);
        let table_focus = match &self.modal {
            Some(Modal::SearchBar(_) | Modal::GoToLine(_)) | None => focus_state,
            Some(
                Modal::DataFrameInfo(_)
                | Modal::InlineQueryPicker(_)
                | Modal::Exporter(_)
                | Modal::ExportAvro(_)
                | Modal::ExportCsv(_)
                | Modal::ExportJson(_)
                | Modal::ExportJsonl(_)
                | Modal::ExportParquet(_)
                | Modal::ExportTsv(_)
                | Modal::HistogramBuilder(_)
                | Modal::HistogramPlot(_)
                | Modal::ScatterPlotBuilder(_)
                | Modal::ScatterPlot(_)
                | Modal::ColumnCaster(_)
                | Modal::TableRegisterer(_),
            ) => FocusState::NotFocused,
        };
        self.render_table(areas.table, buf, table_focus);
        if let Some(sheet) = &mut self.sheet {
            let table = self.tstack.last();
            sheet.show(table.query(), table.selected());
            sheet.render(areas.sheet, buf, FocusState::Focused);
        }
        match &mut self.modal {
            Some(Modal::SearchBar(search_bar)) => {
                search_bar.render(areas.search_bar, buf, focus_state);
            }
            Some(modal) => modal.responder().render(areas.table, buf, focus_state),
            None => {}
        }
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        match &mut self.modal {
            Some(Modal::SearchBar(search_bar)) => {
                if !search_bar.handle(event) {
                    self.tstack.last_mut().handle(event);
                }
                if event.code == KeyCode::Enter {
                    self.update_search().unwrap_or_enqueue_error();
                }
                return true;
            }
            Some(modal) => {
                modal.responder().handle(event);
                return true;
            }
            None => {}
        }
        self.sheet.as_mut().is_some_and(|sheet| sheet.handle(event))
            || self.tstack.last_mut().handle(event)
            || match (event.code, event.modifiers) {
                (KeyCode::Enter, KeyModifiers::NONE) => {
                    self.show_sheet();
                    true
                }
                (KeyCode::Char('e'), KeyModifiers::NONE) => {
                    self.tstack.last_mut().toggle_view_mode();
                    true
                }
                (KeyCode::Char(digit @ '1'..='9'), KeyModifiers::NONE) => {
                    self.show_go_to_line_with_value(digit as usize - '0' as usize);
                    true
                }
                (KeyCode::Char('i'), KeyModifiers::NONE) => {
                    self.show_data_frame_info();
                    true
                }
                (KeyCode::Char('/'), KeyModifiers::NONE) => {
                    self.show_search(SearchType::Fuzzy);
                    true
                }
                (KeyCode::Char('?'), KeyModifiers::NONE | KeyModifiers::SHIFT) => {
                    self.show_search(SearchType::Exact);
                    true
                }
                (KeyCode::Char('R'), KeyModifiers::SHIFT) => {
                    self.select_random();
                    true
                }
                (KeyCode::Char('q'), KeyModifiers::NONE) if self.tstack.len_without_base() > 0 => {
                    self.pop_query();
                    true
                }
                _ => false,
            }
    }

    fn update(&mut self, action: &Message) {
        if let Some(modal) = &mut self.modal {
            modal.responder().update(action);
        }
        if let Some(sheet) = &mut self.sheet {
            sheet.update(action);
        }
        self.tstack.last_mut().update(action);
        match action {
            Message::PaneShowInlineSelect => self.show_inline_query_picker(QueryType::Select),
            Message::PaneShowInlineFilter => self.show_inline_query_picker(QueryType::Filter),
            Message::PaneShowInlineOrder => self.show_inline_query_picker(QueryType::Order),
            Message::PaneShowTableInfo => self.show_data_frame_info(),
            Message::PaneShowColumnCaster => {
                self.show_column_caster().unwrap_or_enqueue_error();
            }
            Message::PaneShowHistogramBuilder => {
                self.show_histogram_builder().unwrap_or_enqueue_error();
            }
            Message::PaneShowHistogram(column, buckets) => self.show_histogram(column, *buckets),
            Message::PaneShowScatterPlotBuilder => {
                self.show_scatter_plot_builder().unwrap_or_enqueue_error();
            }
            Message::PaneShowScatterPlot(x, y, group_by) => {
                self.show_scatter_plot(x, y, group_by.as_deref());
            }
            Message::PaneShowTableRegisterer => self.show_table_registerer(),
            Message::PaneShowExporter => self.modal = Some(Modal::Exporter(Exporter::default())),
            Message::PaneShowAvroExporter => {
                self.modal = Some(Modal::ExportAvro(self.exporter()));
            }
            Message::PaneShowCsvExporter => {
                self.modal = Some(Modal::ExportCsv(self.exporter()));
            }
            Message::PaneShowJsonExporter => {
                self.modal = Some(Modal::ExportJson(self.exporter()));
            }
            Message::PaneShowJsonlExporter => {
                self.modal = Some(Modal::ExportJsonl(self.exporter()));
            }
            Message::PaneShowParquetExporter => {
                self.modal = Some(Modal::ExportParquet(self.exporter()));
            }
            Message::PaneShowTsvExporter => {
                self.modal = Some(Modal::ExportTsv(self.exporter()));
            }
            Message::PaneEditInExternalEditor => {
                self.edit_in_external_editor().unwrap_or_enqueue_error();
            }
            Message::PaneShowSearch => self.show_search(SearchType::Exact),
            Message::PaneShowFuzzySearch => self.show_search(SearchType::Fuzzy),
            Message::PaneDismissModal => self.dismiss_modal(),
            Message::PaneDismissSheet => self.dismiss_sheet(),
            Message::PanePushQuery(query, description) => {
                self.push_query(query.clone(), description.clone())
            }
            Message::PanePopQuery => self.pop_query(),
            Message::PaneTableSelect(idx) => self.select(*idx),
            _ => (),
        }
    }

    fn tick(&mut self) {
        if let Some(modal) = &mut self.modal {
            modal.responder().tick();
        }
        self.tstack.last_mut().tick();
        if !self.tstack.last_mut().loading() {
            self.update_search().unwrap_or_enqueue_error();
        }
    }
}

fn table(query: Query) -> Table {
    Table::new(query)
        .striped()
        .with_show_header(true)
        .with_col_space(2)
}

#[derive(Debug)]
struct Areas {
    table: Rect,
    sheet: Rect,
    search_bar: Rect,
}

impl Areas {
    fn new(pane: &Pane, area: Rect) -> Self {
        let [left, sheet] = if pane.sheet.is_some() {
            Layout::horizontal([Constraint::Percentage(70), Constraint::Min(58)]).areas(area)
        } else {
            [area, Rect::default()]
        };
        let search_bar_height = if matches!(pane.modal, Some(Modal::SearchBar(_))) {
            3
        } else {
            0
        };
        let [search_bar, table] =
            Layout::vertical([Constraint::Length(search_bar_height), Constraint::Fill(1)])
                .areas(left);
        Self {
            table,
            sheet,
            search_bar,
        }
    }
}

#[derive(Debug)]
pub enum Modal {
    SearchBar(SearchBar),
    GoToLine(GoToLine),
    DataFrameInfo(DataFrameInfo),
    InlineQueryPicker(InlineQueryPicker),
    Exporter(Exporter),
    ExportAvro(AvroExporter),
    ExportCsv(CsvExporter),
    ExportJson(JsonExporter),
    ExportJsonl(JsonlExporter),
    ExportParquet(ParquetExporter),
    ExportTsv(TsvExporter),
    HistogramBuilder(HistogramBuilder),
    HistogramPlot(HistogramPlot),
    ScatterPlotBuilder(ScatterPlotBuilder),
    ScatterPlot(ScatterPlot),
    ColumnCaster(ColumnCaster),
    TableRegisterer(TableRegisterer),
}

impl Modal {
    fn responder(&mut self) -> &mut dyn Component {
        match self {
            Modal::SearchBar(search_bar) => search_bar,
            Modal::GoToLine(go_to_line) => go_to_line,
            Modal::DataFrameInfo(data_frame_info) => data_frame_info,
            Modal::InlineQueryPicker(query_picker) => query_picker,
            Modal::Exporter(exporter) => exporter,
            Modal::ExportAvro(exporter) => exporter,
            Modal::ExportCsv(exporter) => exporter,
            Modal::ExportJson(exporter) => exporter,
            Modal::ExportJsonl(exporter) => exporter,
            Modal::ExportParquet(exporter) => exporter,
            Modal::ExportTsv(exporter) => exporter,
            Modal::HistogramBuilder(histogram_builder) => histogram_builder,
            Modal::HistogramPlot(histogram_plot) => histogram_plot,
            Modal::ScatterPlotBuilder(scatter_plot_builder) => scatter_plot_builder,
            Modal::ScatterPlot(scatter_plot) => scatter_plot,
            Modal::ColumnCaster(column_caster) => column_caster,
            Modal::TableRegisterer(table_registerer) => table_registerer,
        }
    }
}

#[derive(Debug, Clone)]
pub enum TableDescription {
    Table(String),
    Query(String),
    Filter(String),
    Order(String),
    Select(String),
    Cast(String),
    Search(String),
    FuzzySearch(String),
}

impl TableDescription {
    pub fn variant(&self) -> &'static str {
        match self {
            TableDescription::Table(_) => "Table",
            TableDescription::Query(_) => "Query",
            TableDescription::Filter(_) => "Filter",
            TableDescription::Order(_) => "Order",
            TableDescription::Select(_) => "Select",
            TableDescription::Cast(_) => "Cast",
            TableDescription::Search(_) => "Search",
            TableDescription::FuzzySearch(_) => "Fuzzy Search",
        }
    }

    pub fn icon(&self) -> icons::Icon {
        match self {
            TableDescription::Table(_) => icons::TABLE,
            TableDescription::Query(_) => icons::DATABASE,
            TableDescription::Filter(_) => icons::FILTER,
            TableDescription::Order(_) => icons::SORT,
            TableDescription::Select(_) => icons::COLUMN,
            TableDescription::Cast(_) => icons::CAST,
            TableDescription::Search(_) => icons::SEARCH,
            TableDescription::FuzzySearch(_) => icons::FUZZY_SEARCH,
        }
    }

    pub fn description(&self) -> &str {
        match self {
            TableDescription::Table(desc)
            | TableDescription::Query(desc)
            | TableDescription::Filter(desc)
            | TableDescription::Order(desc)
            | TableDescription::Select(desc)
            | TableDescription::Cast(desc)
            | TableDescription::Search(desc)
            | TableDescription::FuzzySearch(desc) => desc,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::new_tui::table::ColumnMode;

    const PEOPLE: &str = "SELECT * FROM (VALUES (1, 'x'), (20, 'yy')) v(num, txt)";

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
    }

    fn pane(sql: &str) -> Pane {
        Pane::new(query(sql), TableDescription::Table("people".to_owned()))
    }

    fn push(pane: &mut Pane, sql: &str) {
        pane.update(&Message::PanePushQuery(
            query(sql),
            TableDescription::Filter("num = 20".to_owned()),
        ));
    }

    fn draw(pane: &mut Pane) -> Vec<String> {
        let area = Rect::new(0, 0, 60, 5);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let mut buf = Buffer::empty(area);
            pane.render(area, &mut buf, FocusState::Focused);
            let lines = (0..area.height)
                .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
                .collect::<Vec<String>>();
            if !lines.iter().any(|line| line.contains('…')) {
                return lines;
            }
            assert!(
                Instant::now() < deadline,
                "timed out, last frame: {lines:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn press(pane: &mut Pane, code: char, modifiers: KeyModifiers) -> bool {
        pane.handle(KeyEvent::new(KeyCode::Char(code), modifiers))
    }

    #[test]
    fn table_and_status_bar_are_drawn() {
        let mut pane = pane(PEOPLE);
        let lines = draw(&mut pane);
        assert!(lines[1].contains("num  txt"), "{lines:?}");
        assert!(lines[2].contains("  1  x"), "{lines:?}");
        assert!(lines[3].contains(" 20  yy"), "{lines:?}");
        assert!(lines[4].contains("Table  people"), "{lines:?}");
        assert!(lines[4].contains("Shape  2 x 2"), "{lines:?}");
        assert_eq!(pane.title(), "people");
    }

    #[test]
    fn queries_are_pushed_and_popped() {
        let mut pane = pane(PEOPLE);
        assert!(!press(&mut pane, 'q', KeyModifiers::NONE));
        push(&mut pane, "SELECT 20 AS num, 'yy' AS txt");
        let lines = draw(&mut pane);
        assert!(lines[4].contains("Filter  num = 20"), "{lines:?}");
        assert!(lines[4].contains("Shape  1 x 2"), "{lines:?}");
        assert_eq!(pane.iter_tables().count(), 2);
        assert_eq!(pane.iter_descriptions().count(), 2);
        assert_eq!(pane.title(), "people");
        assert!(press(&mut pane, 'q', KeyModifiers::NONE));
        assert!(draw(&mut pane)[4].contains("Shape  2 x 2"));
        push(&mut pane, "SELECT 20 AS num, 'yy' AS txt");
        pane.update(&Message::PanePopQuery);
        assert_eq!(pane.iter_tables().count(), 1);
        assert_eq!(pane.iter_descriptions().count(), 1);
    }

    #[test]
    fn pushed_tables_keep_the_selection_and_the_column_mode() {
        let mut pane = pane(PEOPLE);
        draw(&mut pane);
        assert_eq!(pane.table().column_mode(), ColumnMode::Expanded(0));
        pane.update(&Message::PaneTableSelect(1));
        assert!(press(&mut pane, 'e', KeyModifiers::NONE));
        push(&mut pane, PEOPLE);
        assert_eq!(pane.table().selected(), Some(1));
        assert_eq!(pane.table().column_mode(), ColumnMode::Compact);
    }

    fn type_in(pane: &mut Pane, text: &str) {
        for character in text.chars() {
            assert!(press(pane, character, KeyModifiers::NONE));
        }
    }

    fn settle(pane: &mut Pane) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            pane.tick();
            let lines = draw(pane);
            if !pane.tstack.last_mut().loading() {
                return lines;
            }
            assert!(
                Instant::now() < deadline,
                "timed out, last frame: {lines:?}"
            );
        }
    }

    #[test]
    fn enter_opens_the_sheet_next_to_the_table() {
        let mut pane = pane(PEOPLE);
        draw(&mut pane);
        assert!(pane.handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
        let area = Rect::new(0, 0, 200, 10);
        let mut buf = Buffer::empty(area);
        pane.render(area, &mut buf, FocusState::Focused);
        assert_eq!(Areas::new(&pane, area).sheet.width, 60);
        assert!(press(&mut pane, 'q', KeyModifiers::NONE));
        pane.update(&Message::PaneDismissSheet);
        assert!(pane.sheet.is_none());
    }

    #[test]
    fn search_narrows_the_table_while_typing() {
        let mut pane = pane("SELECT 'row ' || range AS n FROM range(100)");
        draw(&mut pane);
        assert!(press(&mut pane, '?', KeyModifiers::NONE));
        assert_eq!(pane.iter_tables().count(), 1);
        type_in(&mut pane, "4");
        assert!(settle(&mut pane)[4].contains("Shape  19 x 1"));
        assert_eq!(pane.iter_tables().count(), 2);
        assert_eq!(pane.description().description(), "4");
        type_in(&mut pane, "2");
        assert!(settle(&mut pane)[4].contains("Shape  1 x 1"));
        assert_eq!(pane.iter_tables().count(), 2);
        assert_eq!(pane.description().description(), "42");
    }

    #[test]
    fn enter_applies_what_was_just_typed() {
        let mut pane = pane("SELECT 'row ' || range AS n FROM range(100)");
        draw(&mut pane);
        press(&mut pane, '?', KeyModifiers::NONE);
        type_in(&mut pane, "42");
        pane.handle(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        pane.update(&Message::PaneDismissModal);
        assert_eq!(pane.description().description(), "42");
        assert!(settle(&mut pane)[4].contains("Shape  1 x 1"));
    }

    #[test]
    fn digits_open_go_to_line() {
        let mut pane = pane("SELECT range AS n FROM range(100)");
        draw(&mut pane);
        assert!(press(&mut pane, '7', KeyModifiers::NONE));
        assert!(matches!(pane.modal, Some(Modal::GoToLine(_))));
        assert_eq!(pane.table().selected(), Some(6));
        pane.update(&Message::PaneDismissModal);
        assert!(pane.modal.is_none());
    }

    #[test]
    fn random_rows_are_inside_the_table() {
        let mut pane = pane(PEOPLE);
        draw(&mut pane);
        for _ in 0..20 {
            assert!(press(&mut pane, 'R', KeyModifiers::SHIFT));
            assert!(pane.table().selected().is_some_and(|row| row < 2));
        }
    }
}
