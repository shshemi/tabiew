use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Constraint, Rect},
    symbols::{
        border::{ROUNDED, Set},
        line::{VERTICAL_LEFT, VERTICAL_RIGHT},
    },
    text::Span,
    widgets::{Block, Clear, Row, Table, Widget},
};

use crate::{
    misc::config::theme,
    new_tui::{
        app_default::{AppDefault, AppTitle},
        component::{Component, FocusState},
        pane::TableDescription,
    },
};

#[derive(Debug)]
pub struct DataFrameMetaInfo {
    description: TableDescription,
    shape: String,
}

impl DataFrameMetaInfo {
    pub fn new(description: TableDescription) -> Self {
        Self {
            description,
            shape: "Fetching…".to_owned(),
        }
    }

    pub fn set_shape(&mut self, shape: impl Into<String>) {
        self.shape = shape.into();
    }
}

impl Component for DataFrameMetaInfo {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _focus_state: FocusState) {
        Clear.render(area, buf);
        let table = Table::default()
            .rows([
                Row::new([
                    Span::styled(self.description.variant(), theme().header(0)),
                    Span::styled(self.description.description(), theme().text()),
                ]),
                Row::new([
                    Span::styled("Shape", theme().header(1)),
                    Span::styled(self.shape.as_str(), theme().text()),
                ]),
            ])
            .widths([Constraint::Max(13), Constraint::Fill(1)])
            .block(
                Block::app_default()
                    .border_set(Set {
                        bottom_left: VERTICAL_RIGHT,
                        bottom_right: VERTICAL_LEFT,
                        ..ROUNDED
                    })
                    .title_alignment(Alignment::Center)
                    .app_title("Info"),
            );
        Widget::render(table, area, buf);
    }
}
