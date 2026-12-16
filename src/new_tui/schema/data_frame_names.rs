use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Constraint, Rect},
    text::Span,
    widgets::{Block, Row, StatefulWidget, Table, TableState},
};

use crate::{
    misc::config::theme,
    new_tui::{
        app_default::{AppDefault, AppTitle},
        component::{Component, FocusState},
        icons,
        tag_line::{Tag, TagLine},
    },
    sql::ops::fetchers::db_schema::Table as DbTable,
};

#[derive(Debug)]
pub struct DataFrameNames {
    table: TableState,
    tables: Vec<DbTable>,
}

impl DataFrameNames {
    pub fn new(tables: Vec<DbTable>) -> Self {
        Self {
            table: TableState::default().with_selected(0),
            tables,
        }
    }

    pub fn set_tables(&mut self, tables: Vec<DbTable>) {
        self.tables = tables;
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    pub fn selected(&self) -> Option<&DbTable> {
        self.table
            .selected()
            .map(|idx| idx.min(self.tables.len().saturating_sub(1)))
            .and_then(|idx| self.tables.get(idx))
    }
}

impl Component for DataFrameNames {
    fn render(&mut self, area: Rect, buf: &mut Buffer, focus_state: FocusState) {
        let num_width = self.tables.len().to_string().len();
        let table = Table::default()
            .rows(self.tables.iter().enumerate().map(|(idx, table)| {
                Row::new([
                    Span::styled(format!(" {:>num_width$}", idx + 1), theme().subtext()),
                    Span::styled(table.name(), theme().text()),
                ])
            }))
            .row_highlight_style(theme().row_highlighted())
            .widths([
                Constraint::Length(u16::try_from(num_width + 1).unwrap_or(u16::MAX)),
                Constraint::Fill(1),
            ])
            .column_spacing(1)
            .block(
                Block::app_default()
                    .app_title("Tables")
                    .title_bottom(
                        TagLine::new()
                            .mono_color()
                            .centered()
                            .tag(Tag::new(icons::FOLDER_OPEN.str("Open"), "Enter"))
                            .tag(Tag::new(icons::TRASH.str("Unload"), "Backspace")),
                    )
                    .title_alignment(Alignment::Center),
            );
        if focus_state.is_focused() {
            table.render(area, buf, &mut self.table);
        } else {
            table.render(area, buf, &mut self.table.with_selected(None));
        }
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        match (event.code, event.modifiers) {
            (KeyCode::Up | KeyCode::Char('k'), KeyModifiers::NONE)
            | (KeyCode::Char('p'), KeyModifiers::CONTROL) => {
                self.table.select_previous();
                true
            }
            (KeyCode::Down | KeyCode::Char('j'), KeyModifiers::NONE)
            | (KeyCode::Char('n'), KeyModifiers::CONTROL) => {
                self.table.select_next();
                true
            }
            (KeyCode::Home | KeyCode::Char('g'), KeyModifiers::NONE) => {
                self.table.select_first();
                true
            }
            (KeyCode::End, KeyModifiers::NONE) | (KeyCode::Char('G'), KeyModifiers::SHIFT) => {
                self.table.select_last();
                true
            }
            _ => false,
        }
    }
}
