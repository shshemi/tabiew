use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use itertools::Itertools;
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Position, Rect, Size},
    style::Style,
    text::{Span, Text},
    widgets::{Cell, List, ListItem, ListState, Paragraph, Row, StatefulWidget, TableState},
};
use tui_scrollview::{ScrollView, ScrollViewState, ScrollbarVisibility};

use crate::{
    handler::message::UnwrapOrEnqueueError,
    misc::config::{config, theme},
    new_tui::{
        component::{Component, FocusState},
        misc::table::{self, Fetch},
    },
    sql::{
        Query,
        ops::fetchers::table_info::{Alignment, ColumnInfo, TableInfo},
    },
};

#[derive(Debug)]
pub struct Table {
    table: table::Table,
    next: Option<table::Table>,
    col_space: u16,
    striped: bool,
    show_header: bool,
    show_gutter: bool,
    selected: Option<usize>,
    offset: usize,
    rendered_rows: usize,
    rendered_width: u16,
    column_mode: ColumnMode,
    fp_precision: Option<usize>,
}

impl Table {
    pub fn new(query: Query) -> Self {
        Self {
            table: table::Table::new(query),
            next: None,
            col_space: 1,
            striped: false,
            show_header: false,
            show_gutter: true,
            selected: None,
            offset: 0,
            rendered_rows: 0,
            rendered_width: 0,
            column_mode: ColumnMode::Compact,
            fp_precision: config().fp_precision(),
        }
    }

    pub fn striped(mut self) -> Self {
        self.striped = true;
        self
    }

    pub fn with_show_header(mut self, show_header: bool) -> Self {
        self.show_header = show_header;
        self
    }

    pub fn with_selected(mut self, selected: impl Into<Option<usize>>) -> Self {
        self.selected = selected.into();
        self
    }

    pub fn with_col_space(mut self, col_space: u16) -> Self {
        self.col_space = col_space;
        self
    }

    pub fn with_extended_column(mut self) -> Self {
        self.column_mode = ColumnMode::Expanded(0);
        self
    }

    pub fn with_column_mode(mut self, column_mode: ColumnMode) -> Self {
        self.column_mode = column_mode;
        self
    }

    pub fn query(&self) -> &Query {
        self.next.as_ref().unwrap_or(&self.table).query()
    }

    pub fn set_query(&mut self, query: Query) {
        self.next = Some(table::Table::new(query));
    }

    pub fn loading(&mut self) -> bool {
        self.next.is_some() || matches!(self.table.info(), Some(Fetch::Fetching))
    }

    pub fn info(&mut self) -> Option<Fetch<&TableInfo>> {
        self.table.info()
    }

    pub fn gutter_visible(&self) -> bool {
        self.show_gutter
    }

    pub fn set_gutter_visibility(&mut self, value: bool) {
        self.show_gutter = value;
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn rendered_rows(&self) -> usize {
        self.rendered_rows
    }

    pub fn set_offset(&mut self, idx: impl Into<usize>) {
        let idx = idx.into();
        self.offset = match self.height() {
            Some(height) => idx.min(height),
            None => idx,
        };
    }

    pub fn select(&mut self, idx: impl Into<Option<usize>>) {
        let idx = idx.into();
        match self.height() {
            Some(0) => {}
            Some(height) => self.selected = idx.map(|idx| idx.min(height - 1)),
            None => self.selected = idx,
        }
    }

    pub fn column_mode(&self) -> ColumnMode {
        self.column_mode
    }

    pub fn toggle_view_mode(&mut self) {
        match self.column_mode {
            ColumnMode::Compact => self.column_mode = ColumnMode::Expanded(0),
            ColumnMode::Expanded(_) => {
                if self.fits_in_page() {
                    self.column_mode = ColumnMode::Compact;
                }
            }
        }
    }

    fn height(&mut self) -> Option<usize> {
        match self.table.info() {
            Some(Fetch::Value(info)) => Some(info.shape().height()),
            Some(Fetch::Fetching) | None => None,
        }
    }

    fn col_offsets(&mut self) -> Vec<usize> {
        match self.table.info() {
            Some(Fetch::Value(info)) => {
                col_offsets(info.iter().map(ColumnInfo::width), self.col_space)
            }
            Some(Fetch::Fetching) | None => Vec::new(),
        }
    }

    fn fits_in_page(&mut self) -> bool {
        match self.table.info() {
            Some(Fetch::Value(info)) => {
                minimum_compact_width(info.shape().width(), self.col_space) <= self.rendered_width
            }
            Some(Fetch::Fetching) | None => true,
        }
    }

    fn select_up(&mut self) {
        match self.selected {
            Some(selected) => self.select(selected.saturating_sub(1)),
            None => self.select_last(),
        }
    }

    fn select_down(&mut self) {
        match self.selected {
            Some(selected) => self.select(selected.saturating_add(1)),
            None => self.select_first(),
        }
    }

    fn select_first(&mut self) {
        self.select(0);
    }

    fn select_last(&mut self) {
        if let Some(height) = self.height() {
            self.select(height.saturating_sub(1));
        }
    }

    fn move_up(&mut self, rows: usize) {
        if let Some(selected) = self.selected {
            self.select(selected.saturating_sub(rows));
            self.set_offset(self.offset.saturating_sub(rows));
        }
    }

    fn move_down(&mut self, rows: usize) {
        if let Some(selected) = self.selected {
            self.select(selected.saturating_add(rows));
            self.set_offset(self.offset.saturating_add(rows));
        }
    }

    fn scroll_left(&mut self) {
        if let ColumnMode::Expanded(x) = &mut self.column_mode {
            *x = x.saturating_sub(1);
        }
    }

    fn scroll_right(&mut self) {
        if let ColumnMode::Expanded(x) = &mut self.column_mode {
            *x = x.saturating_add(1);
        }
    }

    fn scroll_to_left_column(&mut self) {
        if let ColumnMode::Expanded(x) = self.column_mode {
            self.column_mode = ColumnMode::Expanded(prev_column_offset(&self.col_offsets(), x));
        }
    }

    fn scroll_to_right_column(&mut self) {
        if let ColumnMode::Expanded(x) = self.column_mode {
            self.column_mode = ColumnMode::Expanded(next_column_offset(&self.col_offsets(), x));
        }
    }

    fn scroll_to_first_column(&mut self) {
        if let ColumnMode::Expanded(x) = &mut self.column_mode {
            *x = 0;
        }
    }

    fn scroll_to_last_column(&mut self) {
        if let ColumnMode::Expanded(_) = self.column_mode {
            let last = self.col_offsets().last().copied().unwrap_or(0);
            self.column_mode = ColumnMode::Expanded(last);
        }
    }

    fn refresh_fp_precision(&mut self) {
        let fp_precision = config().fp_precision();
        if self.fp_precision != fp_precision {
            self.fp_precision = fp_precision;
            self.set_query(self.query().clone());
        }
    }

    fn show_next(&mut self) {
        if let Some(mut next) = self.next.take() {
            match next.info() {
                Some(Fetch::Fetching) => self.next = Some(next),
                Some(Fetch::Value(_)) | None => self.table = next,
            }
        }
    }

    fn keep_selected_visible(&mut self, height: usize) {
        let last_row = height.saturating_sub(1);
        let last_offset = height.saturating_sub(self.rendered_rows);
        self.selected = self.selected.map(|selected| selected.min(last_row));
        self.offset = match self.selected {
            Some(selected) => {
                let first = selected.saturating_sub(self.rendered_rows.saturating_sub(1));
                self.offset.clamp(first, selected).min(last_offset)
            }
            None => self.offset.min(last_offset),
        };
    }

    fn gutter_table_area(&self, area: Rect, gutter_width: u16) -> (Option<Rect>, Rect) {
        if !self.show_gutter {
            return (None, area);
        }
        let [gutter_area, table_area] =
            Layout::horizontal([Constraint::Length(gutter_width + 4), Constraint::Fill(1)])
                .areas(area);
        let [_, gutter_area] = Layout::vertical([
            Constraint::Length(self.show_header.into()),
            Constraint::Fill(1),
        ])
        .areas(gutter_area);
        (Some(gutter_area), table_area)
    }

    fn build_table(
        &mut self,
        columns: &[Column],
        rows: Range<usize>,
        cols: Range<usize>,
    ) -> ratatui::widgets::Table<'static> {
        let theme = theme();
        let striped = self.striped;
        let mut reader = self.table.reader();
        let body = rows
            .map(|row| {
                let cells = cols
                    .clone()
                    .map(|col| cell(reader.get(row, col), columns[col].alignment))
                    .collect_vec();
                Row::new(cells).style(theme.row(if striped { row } else { 0 }))
            })
            .collect_vec();
        let widths = columns[cols.clone()]
            .iter()
            .map(|column| Constraint::Length(column.width));
        let table = ratatui::widgets::Table::new(body, widths)
            .style(theme.text())
            .row_highlight_style(theme.row_highlighted())
            .column_spacing(self.col_space);
        if self.show_header {
            let header = cols.map(|col| {
                let name = Text::raw(columns[col].name.clone());
                Cell::new(aligned(name, columns[col].alignment)).style(theme.header(col))
            });
            table.header(Row::new(header).style(theme.table_header()))
        } else {
            table
        }
    }
}

impl Component for Table {
    fn render(&mut self, area: Rect, buf: &mut Buffer, focus_state: FocusState) {
        self.refresh_fp_precision();
        self.show_next();
        self.table.update().unwrap_or_enqueue_error();
        self.rendered_rows = area.height.saturating_sub(self.show_header.into()).into();
        self.rendered_width = area.width;

        let (height, gutter_width, columns) = match self.table.info() {
            Some(Fetch::Value(info)) => (
                info.shape().height(),
                info.gutter_width(),
                info.iter().map(Column::new).collect_vec(),
            ),
            Some(Fetch::Fetching) => {
                render_message("Fetching…", theme().text(), area, buf);
                return;
            }
            None => {
                render_message("Failed to load the table", theme().error(), area, buf);
                return;
            }
        };

        self.keep_selected_visible(height);
        let rows = self.offset..(self.offset + self.rendered_rows).min(height);
        let selected = self
            .selected
            .filter(|_| focus_state.is_focused())
            .map(|selected| selected.saturating_sub(self.offset));

        let (gutter_area, table_area) = self.gutter_table_area(area, gutter_width);
        if let Some(gutter_area) = gutter_area {
            List::new(rows.clone().map(|row| gutter_item(row, gutter_width)))
                .highlight_style(theme().row_highlighted())
                .render(
                    gutter_area,
                    buf,
                    &mut ListState::default().with_selected(selected),
                );
        }

        if columns.is_empty() {
            return;
        }

        if table_area.width < minimum_compact_width(columns.len(), self.col_space)
            && matches!(self.column_mode, ColumnMode::Compact)
        {
            self.column_mode = ColumnMode::Expanded(0);
        }

        let mut table_state = TableState::default().with_selected(selected);
        match self.column_mode {
            ColumnMode::Compact => self.build_table(&columns, rows, 0..columns.len()).render(
                table_area,
                buf,
                &mut table_state,
            ),
            ColumnMode::Expanded(x) => {
                let offsets =
                    col_offsets(columns.iter().map(|column| column.width), self.col_space);
                let page_width = usize::from(table_area.width);
                let total_width = offsets.last().copied().unwrap_or(0).max(page_width);
                let x = x.min(total_width - page_width);
                self.column_mode = ColumnMode::Expanded(x);

                let start = column_index(&offsets, x);
                let end = column_index(&offsets, x + page_width) + 1;
                let width = (offsets[end] - offsets[start]).max(page_width);
                let mut scroll_view = ScrollView::new(Size {
                    width: u16::try_from(width).unwrap_or(u16::MAX),
                    height: table_area.height,
                })
                .scrollbars_visibility(ScrollbarVisibility::Never);
                scroll_view.render_stateful_widget(
                    self.build_table(&columns, rows, start..end),
                    scroll_view.area(),
                    &mut table_state,
                );
                scroll_view.render(
                    table_area,
                    buf,
                    &mut ScrollViewState::with_offset(Position {
                        x: u16::try_from(x - offsets[start]).unwrap_or(u16::MAX),
                        y: 0,
                    }),
                );
            }
        }
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        match (event.code, event.modifiers) {
            (KeyCode::Up, KeyModifiers::NONE)
            | (KeyCode::Char('k'), KeyModifiers::NONE)
            | (KeyCode::Char('p'), KeyModifiers::CONTROL) => {
                self.select_up();
                true
            }
            (KeyCode::Down, KeyModifiers::NONE)
            | (KeyCode::Char('j'), KeyModifiers::NONE)
            | (KeyCode::Char('n'), KeyModifiers::CONTROL) => {
                self.select_down();
                true
            }
            (KeyCode::Left, KeyModifiers::NONE) | (KeyCode::Char('h'), KeyModifiers::NONE) => {
                self.scroll_left();
                true
            }
            (KeyCode::Right, KeyModifiers::NONE) | (KeyCode::Char('l'), KeyModifiers::NONE) => {
                self.scroll_right();
                true
            }
            (KeyCode::Home, KeyModifiers::NONE) | (KeyCode::Char('g'), KeyModifiers::NONE) => {
                self.select_first();
                true
            }
            (KeyCode::End, KeyModifiers::NONE) | (KeyCode::Char('G'), KeyModifiers::SHIFT) => {
                self.select_last();
                true
            }
            (KeyCode::PageUp, KeyModifiers::NONE) | (KeyCode::Char('b'), KeyModifiers::CONTROL) => {
                self.move_up(self.rendered_rows);
                true
            }
            (KeyCode::PageDown, KeyModifiers::NONE)
            | (KeyCode::Char('f'), KeyModifiers::CONTROL) => {
                self.move_down(self.rendered_rows);
                true
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                self.move_up(self.rendered_rows / 2);
                true
            }
            (KeyCode::Char('d'), KeyModifiers::CONTROL) => {
                self.move_down(self.rendered_rows / 2);
                true
            }
            (KeyCode::Right, KeyModifiers::ALT)
            | (KeyCode::Char('f'), KeyModifiers::ALT)
            | (KeyCode::Char('w'), KeyModifiers::NONE) => {
                self.scroll_to_right_column();
                true
            }
            (KeyCode::Left, KeyModifiers::ALT)
            | (KeyCode::Char('b'), KeyModifiers::ALT)
            | (KeyCode::Char('b'), KeyModifiers::NONE) => {
                self.scroll_to_left_column();
                true
            }
            (KeyCode::Char('_'), _) => {
                self.scroll_to_first_column();
                true
            }
            (KeyCode::Char('$'), _) => {
                self.scroll_to_last_column();
                true
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnMode {
    Compact,
    Expanded(usize),
}

#[derive(Debug)]
struct Column {
    name: String,
    width: u16,
    alignment: Alignment,
}

impl Column {
    fn new(info: &ColumnInfo) -> Self {
        Self {
            name: info.name().to_owned(),
            width: info.width(),
            alignment: info.alignment(),
        }
    }
}

fn render_message(message: &str, style: Style, area: Rect, buf: &mut Buffer) {
    buf.set_style(area, theme().text());
    ratatui::widgets::Widget::render(
        Paragraph::new(Span::styled(message, style)).centered(),
        area.centered_vertically(Constraint::Length(1)),
        buf,
    );
}

fn gutter_item(row: usize, gutter_width: u16) -> ListItem<'static> {
    ListItem::new(Text::raw(format!(
        "  {:>width$}  ",
        row + 1,
        width = gutter_width.into()
    )))
    .style(theme().gutter(row))
}

fn cell(value: Option<Fetch<&str>>, alignment: Alignment) -> Cell<'static> {
    let text = match value {
        Some(Fetch::Value(value)) => Text::raw(value.to_owned()),
        Some(Fetch::Fetching) => Text::raw("…"),
        None => Text::default(),
    };
    Cell::new(aligned(text, alignment))
}

fn aligned(text: Text<'static>, alignment: Alignment) -> Text<'static> {
    match alignment {
        Alignment::Left => text,
        Alignment::Right => text.right_aligned(),
    }
}

fn minimum_compact_width(col_count: usize, col_space: u16) -> u16 {
    let width = col_count + col_count.saturating_sub(1) * usize::from(col_space);
    u16::try_from(width).unwrap_or(u16::MAX)
}

fn col_offsets(widths: impl Iterator<Item = u16>, col_space: u16) -> Vec<usize> {
    let mut offsets = vec![0];
    let mut end = 0;
    for (idx, width) in widths.enumerate() {
        if idx > 0 {
            end += usize::from(col_space);
            offsets[idx] = end;
        }
        end += usize::from(width);
        offsets.push(end);
    }
    offsets
}

fn column_index(col_offsets: &[usize], x: usize) -> usize {
    match col_offsets.binary_search(&x) {
        Ok(idx) => idx,
        Err(idx) => idx.saturating_sub(1),
    }
    .min(col_offsets.len().saturating_sub(2))
}

fn prev_column_offset(col_offsets: &[usize], x: usize) -> usize {
    col_offsets
        .get(column_index(col_offsets, x.saturating_sub(1)))
        .copied()
        .unwrap_or_default()
}

fn next_column_offset(col_offsets: &[usize], x: usize) -> usize {
    col_offsets
        .get(column_index(col_offsets, x) + 1)
        .copied()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    const PEOPLE: &str = "SELECT * FROM (VALUES (1, 'x'), (20, 'yy')) v(num, txt)";

    fn table(sql: &str) -> Table {
        Table::new(Query::new(sql).unwrap())
    }

    fn draw(table: &mut Table, width: u16, height: u16) -> Vec<String> {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        table.render(area, &mut buf, FocusState::Focused);
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    fn wait_for_info(table: &mut Table) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while matches!(table.info(), Some(Fetch::Fetching)) {
            assert!(Instant::now() < deadline, "timed out waiting for the info");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn draw_info(table: &mut Table, width: u16, height: u16) -> Vec<String> {
        wait_for_info(table);
        draw(table, width, height)
    }

    fn draw_all(table: &mut Table, width: u16, height: u16) -> Vec<String> {
        wait_for_info(table);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let lines = draw(table, width, height);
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

    fn press(table: &mut Table, code: KeyCode, modifiers: KeyModifiers) {
        assert!(table.handle(KeyEvent::new(code, modifiers)));
    }

    #[test]
    fn message_is_shown_until_the_info_arrives() {
        let mut table = table("SELECT sum(range) AS s FROM range(20000000)");
        assert_eq!(draw(&mut table, 13, 3), ["", "  Fetching…", ""]);
    }

    #[test]
    fn placeholders_are_shown_until_the_cells_arrive() {
        let mut table = table(PEOPLE).with_show_header(true).with_col_space(2);
        assert_eq!(
            draw_info(&mut table, 20, 3),
            ["     num  txt", "  1    …  …", "  2    …  …"]
        );
        assert_eq!(
            draw_all(&mut table, 20, 3),
            ["     num  txt", "  1    1  x", "  2   20  yy"]
        );
    }

    #[test]
    fn failure_is_shown() {
        let mut table = table("SELECT * FROM read_csv('/nonexistent/tabiew/missing.csv')");
        assert_eq!(draw_info(&mut table, 26, 1), [" Failed to load the table"]);
    }

    #[test]
    fn compact_and_expanded_columns_look_alike_when_they_fit() {
        let mut compact = table(PEOPLE).with_show_header(true);
        let mut expanded = table(PEOPLE).with_show_header(true).with_extended_column();
        assert_eq!(
            draw_all(&mut compact, 20, 3),
            draw_all(&mut expanded, 20, 3)
        );
    }

    #[test]
    fn gutter_and_header_can_be_hidden() {
        let mut table = table(PEOPLE);
        table.set_gutter_visibility(false);
        assert!(!table.gutter_visible());
        assert_eq!(draw_all(&mut table, 20, 2), ["  1 x", " 20 yy"]);
    }

    #[test]
    fn empty_tables_show_the_header() {
        let mut table = table("SELECT 1 AS a WHERE false").with_show_header(true);
        assert_eq!(draw_all(&mut table, 10, 3), ["     a", "", ""]);
    }

    #[test]
    fn selection_made_before_the_info_is_clamped_later() {
        let mut table = table(PEOPLE).with_selected(50);
        draw_all(&mut table, 20, 2);
        assert_eq!(table.selected(), Some(1));
    }

    #[test]
    fn selection_scrolls_the_rows() {
        let mut table = table("SELECT range AS n FROM range(100)").with_selected(0);
        draw_all(&mut table, 20, 3);
        table.select(99);
        assert_eq!(
            draw_all(&mut table, 20, 3),
            ["   98  97", "   99  98", "  100  99"]
        );
        assert_eq!(table.offset(), 97);
        assert_eq!(table.rendered_rows(), 3);
    }

    #[test]
    fn keys_move_the_selection() {
        let mut table = table("SELECT range AS n FROM range(100)").with_selected(0);
        draw_all(&mut table, 20, 10);
        press(&mut table, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(table.selected(), Some(1));
        press(&mut table, KeyCode::Up, KeyModifiers::NONE);
        press(&mut table, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(table.selected(), Some(0));
        press(&mut table, KeyCode::PageDown, KeyModifiers::NONE);
        assert_eq!((table.selected(), table.offset()), (Some(10), 10));
        press(&mut table, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert_eq!((table.selected(), table.offset()), (Some(5), 5));
        press(&mut table, KeyCode::End, KeyModifiers::NONE);
        assert_eq!(table.selected(), Some(99));
        press(&mut table, KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(table.selected(), Some(0));
        assert!(!table.handle(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE)));
    }

    #[test]
    fn keys_move_between_columns() {
        let mut table =
            table("SELECT 'aaaaaa' AS a, 'bbbbbb' AS b, 'cccccc' AS c").with_extended_column();
        table.set_gutter_visibility(false);
        assert_eq!(draw_all(&mut table, 8, 1), ["aaaaaa b"]);
        press(&mut table, KeyCode::Char('w'), KeyModifiers::NONE);
        assert_eq!(draw_all(&mut table, 8, 1), ["bbbbbb c"]);
        press(&mut table, KeyCode::Char('$'), KeyModifiers::NONE);
        assert_eq!(draw_all(&mut table, 8, 1), ["b cccccc"]);
        press(&mut table, KeyCode::Char('b'), KeyModifiers::NONE);
        assert_eq!(draw_all(&mut table, 8, 1), ["bbbbbb c"]);
        press(&mut table, KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(draw_all(&mut table, 8, 1), ["bbbbb cc"]);
        press(&mut table, KeyCode::Char('_'), KeyModifiers::NONE);
        assert_eq!(draw_all(&mut table, 8, 1), ["aaaaaa b"]);
    }

    #[test]
    fn columns_expand_when_they_do_not_fit() {
        let mut table = table("SELECT 'aa' AS a, 'bb' AS b, 'cc' AS c");
        table.set_gutter_visibility(false);
        assert_eq!(draw_all(&mut table, 4, 1), ["aa b"]);
        table.toggle_view_mode();
        assert!(matches!(table.column_mode, ColumnMode::Expanded(_)));
        draw_all(&mut table, 8, 1);
        table.toggle_view_mode();
        assert!(matches!(table.column_mode, ColumnMode::Compact));
    }

    #[test]
    fn old_rows_stay_until_the_next_query_is_ready() {
        let mut table = table(PEOPLE).with_selected(1);
        let before = draw_all(&mut table, 20, 2);
        table.set_query(Query::new("SELECT sum(range)::INT AS s FROM range(20000)").unwrap());
        assert!(table.loading());
        assert!(table.query().as_str().contains("20000"));
        table.next = None;
        assert_eq!(draw_all(&mut table, 20, 2), before);
        table.set_query(Query::new("SELECT 7 AS s").unwrap());
        let deadline = Instant::now() + Duration::from_secs(30);
        while table.loading() {
            assert!(Instant::now() < deadline, "timed out waiting for the query");
            std::thread::sleep(Duration::from_millis(5));
            draw(&mut table, 20, 2);
        }
        assert_eq!(draw_all(&mut table, 20, 2), ["  1  7", ""]);
        assert_eq!(table.selected(), Some(0));
    }

    #[test]
    fn col_offsets_include_the_spacing() {
        assert_eq!(col_offsets([3, 5, 2].into_iter(), 2), [0, 5, 12, 14]);
        assert_eq!(col_offsets([3].into_iter(), 2), [0, 3]);
        assert_eq!(col_offsets([].into_iter(), 2), [0]);
    }

    #[test]
    fn column_index_finds_the_column_under_an_offset() {
        let offsets = [0, 10, 20, 30];
        assert_eq!(column_index(&offsets, 0), 0);
        assert_eq!(column_index(&offsets, 9), 0);
        assert_eq!(column_index(&offsets, 10), 1);
        assert_eq!(column_index(&offsets, 30), 2);
        assert_eq!(column_index(&offsets, 99), 2);
        assert_eq!(column_index(&[], 5), 0);
    }
}
