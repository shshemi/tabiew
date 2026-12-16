use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Margin, Rect},
};

use crate::{
    handler::message::Message,
    new_tui::{
        component::{Component, FocusState},
        pane::TableDescription,
        schema::data_frame_info,
    },
    sql::Query,
};

#[derive(Debug)]
pub struct DataFrameInfo {
    data_frame_info: data_frame_info::DataFrameInfo,
}

impl DataFrameInfo {
    pub fn new(query: Query, description: TableDescription) -> Self {
        Self {
            data_frame_info: data_frame_info::DataFrameInfo::new(query, description),
        }
    }
}

impl Component for DataFrameInfo {
    fn render(&mut self, _area: Rect, buf: &mut Buffer, focus_state: FocusState) {
        let area = buf.area.inner(Margin::new(7, 3));
        self.data_frame_info.render(area, buf, focus_state);
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        self.data_frame_info.handle(event)
            || match (event.code, event.modifiers) {
                (KeyCode::Enter, KeyModifiers::NONE) => true,
                (KeyCode::Esc | KeyCode::Char('q' | 'i'), KeyModifiers::NONE) => {
                    Message::PaneDismissModal.enqueue();
                    true
                }
                _ => false,
            }
    }
}
