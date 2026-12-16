use crate::misc::config::theme;
use crossterm::event::KeyCode;
use ratatui::{
    layout::Alignment,
    widgets::{Block, Clear, Paragraph, Widget, Wrap},
};

use crate::{
    handler::message::Message,
    new_tui::{app_default::AppDefault, component::Component, layouts::popup::PopupLayout},
};

#[derive(Debug, Default)]
pub struct ErrorPopup {
    message: String,
}

impl ErrorPopup {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl Component for ErrorPopup {
    fn render(
        &mut self,
        _area: ratatui::prelude::Rect,
        buf: &mut ratatui::prelude::Buffer,
        _focus_state: super::component::FocusState,
    ) {
        let pg = Paragraph::new(self.message.as_str())
            .left_aligned()
            .block(
                Block::app_default()
                    .title(" Error ")
                    .title_alignment(Alignment::Center)
                    .style(theme().error()),
            )
            .wrap(Wrap { trim: true });
        let area = PopupLayout::new(&pg).area(buf.area);
        Clear.render(area, buf);
        pg.render(area, buf);
    }
    fn handle(&mut self, event: crossterm::event::KeyEvent) -> bool {
        match event.code {
            KeyCode::Char(':') => Message::AppShowCommandPicker.enqueue(),
            _ => Message::AppDismissOverlay.enqueue(),
        };
        true
    }
}
