use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Constraint, Rect},
    text::Text,
    widgets::{Block, Borders, Clear, Paragraph, Row, StatefulWidget, Table, TableState, Widget},
};

use crate::{
    misc::config::theme,
    new_tui::{
        app_default::AppDefault,
        component::{Component, FocusState},
        icons,
        tag_line::{Tag, TagLine},
    },
    sql::ops::fetchers::summary::{ColumnSummary, Summary},
};

#[derive(Debug)]
pub struct DataFrameFieldInfo {
    table_state: TableState,
    fields: Fields,
}

#[derive(Debug)]
enum Fields {
    Fetching,
    Value(Summary),
    Failed(String),
}

impl DataFrameFieldInfo {
    pub fn new() -> Self {
        Self {
            table_state: TableState::default(),
            fields: Fields::Fetching,
        }
    }

    pub fn set_summary(&mut self, summary: Summary) {
        self.fields = Fields::Value(summary);
    }

    pub fn set_error(&mut self, message: String) {
        self.fields = Fields::Failed(message);
    }

    fn scroll_up(&mut self) {
        *self.table_state.offset_mut() = self.table_state.offset().saturating_sub(1)
    }

    fn scroll_down(&mut self) {
        *self.table_state.offset_mut() = self.table_state.offset().saturating_add(1)
    }
}

impl Default for DataFrameFieldInfo {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for DataFrameFieldInfo {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _focus_state: FocusState) {
        Clear.render(area, buf);
        let block = Block::app_default()
            .borders(Borders::BOTTOM | Borders::RIGHT | Borders::LEFT)
            .title_bottom(TagLine::new().mono_color().centered().tag(Tag::new(
                icons::HEIGHT.str("Scroll"),
                "Shift+\u{2193}\u{2191}/JK",
            )))
            .title_alignment(Alignment::Center);
        let inner = block.inner(area);
        block.render(area, buf);

        let summary = match &self.fields {
            Fields::Value(summary) => summary,
            Fields::Fetching => {
                let message = Paragraph::new("Fetching…").style(theme().text()).centered();
                Widget::render(message, inner, buf);
                return;
            }
            Fields::Failed(message) => {
                let message = Paragraph::new(message.as_str()).style(theme().error());
                Widget::render(message, inner, buf);
                return;
            }
        };
        let rows = usize::from(inner.height.saturating_sub(1));
        *self.table_state.offset_mut() = self
            .table_state
            .offset()
            .min(summary.len().saturating_sub(rows));
        let table = Table::default()
            .header(
                Row::new(
                    ["Name", "Type", "Nulls", "Unique", "Min", "Max"]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, title)| Text::styled(title, theme().header(idx))),
                )
                .style(theme().table_header()),
            )
            .rows(
                summary
                    .iter()
                    .enumerate()
                    .map(|(idx, column)| Row::new(cells(column)).style(theme().row(idx))),
            )
            .widths([
                Constraint::Fill(2),
                Constraint::Fill(2),
                Constraint::Length(8),
                Constraint::Length(10),
                Constraint::Fill(2),
                Constraint::Fill(2),
            ])
            .style(theme().text());
        StatefulWidget::render(table, inner, buf, &mut self.table_state);
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        match (event.code, event.modifiers) {
            (KeyCode::Up, KeyModifiers::SHIFT) | (KeyCode::Char('K'), _) => {
                self.scroll_up();
                true
            }
            (KeyCode::Down, KeyModifiers::SHIFT) | (KeyCode::Char('J'), _) => {
                self.scroll_down();
                true
            }
            _ => false,
        }
    }
}

fn cells(column: &ColumnSummary) -> [String; 6] {
    [
        column.name().to_owned(),
        column.dtype().to_owned(),
        format!("{}%", column.null_percentage()),
        format!("~{}", column.approx_unique()),
        column.min().to_string(),
        column.max().to_string(),
    ]
}
