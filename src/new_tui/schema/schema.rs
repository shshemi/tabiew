use anyhow::anyhow;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Flex, Layout, Rect},
    widgets::{Block, Clear, Paragraph, Widget, Wrap},
};

use crate::{
    AppResult,
    handler::message::{Message, UnwrapOrEnqueueError},
    misc::config::theme,
    new_tui::{
        app_default::AppDefault,
        component::{Component, FocusState},
        pane::TableDescription,
        schema::{data_frame_info::DataFrameInfo, data_frame_names::DataFrameNames},
    },
    sql::ops::{
        DropTableOrView, Next, Receiver,
        fetchers::db_schema::{self, DbSchema},
    },
};

const EMPTY: &str = "No tables found. Use the 'import' command to import tables from files.";

#[derive(Debug)]
pub struct Schema {
    names: Option<DataFrameNames>,
    fetching: Option<Receiver<DbSchema>>,
    dropping: Option<Receiver<()>>,
    info: Option<(String, DataFrameInfo)>,
}

impl Schema {
    pub fn new() -> Self {
        Self {
            names: None,
            fetching: Some(db_schema::Fetcher::new().with_views(true).run()),
            dropping: None,
            info: None,
        }
    }

    fn refresh(&mut self) -> AppResult<()> {
        if let Some(recv) = self.dropping.take() {
            match recv.recv() {
                Next::Value(result) => {
                    self.fetching = Some(db_schema::Fetcher::new().with_views(true).run());
                    result?;
                }
                Next::Done => return Err(anyhow!("unloading stopped without an answer")),
                Next::Empty => self.dropping = Some(recv),
            }
        }
        if let Some(recv) = self.fetching.take() {
            match recv.recv() {
                Next::Value(schema) => {
                    let tables = schema?.iter().cloned().collect();
                    match &mut self.names {
                        Some(names) => names.set_tables(tables),
                        None => self.names = Some(DataFrameNames::new(tables)),
                    }
                }
                Next::Done => return Err(anyhow!("the tables were never listed")),
                Next::Empty => self.fetching = Some(recv),
            }
        }
        self.refresh_info()
    }

    fn refresh_info(&mut self) -> AppResult<()> {
        let Some(table) = self.names.as_ref().and_then(DataFrameNames::selected) else {
            self.info = None;
            return Ok(());
        };
        let keep = match &mut self.info {
            Some((shown, info)) => *shown == table.full_name() || info.loading(),
            None => false,
        };
        if !keep {
            let description = TableDescription::Table(table.name().to_owned());
            self.info = Some((
                table.full_name(),
                DataFrameInfo::new(table.query()?, description),
            ));
        }
        Ok(())
    }

    fn open_selected(&self) -> AppResult<()> {
        if let Some(table) = self.names.as_ref().and_then(DataFrameNames::selected) {
            let description = TableDescription::Table(table.name().to_owned());
            Message::TabsAddPane(table.query()?, description).enqueue();
            Message::AppDismissSchema.enqueue();
        }
        Ok(())
    }

    fn drop_selected(&mut self) {
        if self.dropping.is_none()
            && let Some(table) = self.names.as_ref().and_then(DataFrameNames::selected)
        {
            self.dropping = Some(DropTableOrView::new(table.name()).run());
        }
    }
}

impl Default for Schema {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for Schema {
    fn render(&mut self, area: Rect, buf: &mut Buffer, focus_state: FocusState) {
        self.refresh().unwrap_or_enqueue_error();
        Clear.render(area, buf);
        buf.set_style(area, theme().text());
        match &mut self.names {
            Some(names) if !names.is_empty() => {
                let [names_area, info_area] =
                    Layout::horizontal([Constraint::Length(40), Constraint::Fill(1)]).areas(area);
                names.render(names_area, buf, focus_state);
                if let Some((_, info)) = &mut self.info {
                    info.render(info_area, buf, focus_state);
                }
            }
            Some(_) => render_message(EMPTY, area, buf),
            None => render_message("Fetching…", area, buf),
        }
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        self.names.as_mut().is_some_and(|names| names.handle(event))
            || self
                .info
                .as_mut()
                .is_some_and(|(_, info)| info.handle(event))
            || match (event.code, event.modifiers) {
                (KeyCode::Esc | KeyCode::Char('q'), KeyModifiers::NONE) => {
                    Message::AppDismissSchema.enqueue();
                    true
                }
                (KeyCode::Enter, KeyModifiers::NONE) => {
                    self.open_selected().unwrap_or_enqueue_error();
                    true
                }
                (KeyCode::Backspace, KeyModifiers::NONE) => {
                    self.drop_selected();
                    true
                }
                _ => false,
            }
    }
}

fn render_message(message: &str, area: Rect, buf: &mut Buffer) {
    let width = (area.width.saturating_sub(2) / 3).min(64);
    let paragraph = Paragraph::new(message).centered().wrap(Wrap { trim: true });
    let lines = u16::try_from(paragraph.line_count(width)).unwrap_or(u16::MAX);
    let [center] = Layout::vertical([Constraint::Length(lines)])
        .flex(Flex::Center)
        .areas(area);
    let [center] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(center);
    Block::app_default().render(area, buf);
    paragraph.render(center, buf);
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{Query, ops::views::Create};

    fn draw(schema: &mut Schema) -> String {
        let area = Rect::new(0, 0, 140, 30);
        let mut buf = Buffer::empty(area);
        schema.render(area, &mut buf, FocusState::Focused);
        (0..area.height)
            .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect::<Vec<String>>()
            .join("\n")
    }

    fn draw_until(schema: &mut Schema, ready: impl Fn(&Schema, &str) -> bool) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let frame = draw(schema);
            if ready(schema, &frame) {
                return frame;
            }
            assert!(Instant::now() < deadline, "timed out, last frame:\n{frame}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn select(schema: &mut Schema, name: &str) {
        let names = schema.names.as_mut().unwrap();
        names.handle(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        for _ in 0..1000 {
            if names.selected().is_some_and(|table| table.name() == name) {
                return;
            }
            names.handle(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        panic!("{name} is not listed");
    }

    #[test]
    fn registered_tables_are_listed_summarized_and_unloaded() {
        let name = "schema screen \"test\"";
        Create::new(name, Query::new("SELECT 7 AS lucky").unwrap())
            .run()
            .recv_blocking()
            .unwrap();
        let mut schema = Schema::new();
        draw_until(&mut schema, |schema, _| schema.names.is_some());
        select(&mut schema, name);
        let frame = draw_until(&mut schema, |_, frame| frame.contains("lucky"));
        assert!(frame.contains("1 x 1"), "{frame}");
        schema.handle(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        draw_until(&mut schema, |schema, _| {
            schema.dropping.is_none() && schema.fetching.is_none()
        });
        let names = schema.names.as_ref().unwrap();
        assert!(names.selected().is_none_or(|table| table.name() != name));
    }
}
