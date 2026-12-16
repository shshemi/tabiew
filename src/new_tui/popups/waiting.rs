use ratatui::{
    buffer::Buffer,
    layout::Rect,
    widgets::{Block, Clear, Paragraph, Widget},
};

use crate::{
    misc::config::theme,
    new_tui::{
        app_default::AppDefault,
        component::{Component, FocusState},
        layouts::palette::PaletteLayout,
    },
};

const HEIGHT: u16 = 3;

#[derive(Debug)]
pub struct Waiting {
    message: &'static str,
}

impl Waiting {
    pub fn new(message: &'static str) -> Self {
        Self { message }
    }
}

impl Component for Waiting {
    fn render(&mut self, _area: Rect, buf: &mut Buffer, _focus_state: FocusState) {
        let area = PaletteLayout::new(HEIGHT).area(buf.area);
        Clear.render(area, buf);
        Paragraph::new(self.message)
            .style(theme().text())
            .block(Block::app_default())
            .render(area, buf);
    }
}
