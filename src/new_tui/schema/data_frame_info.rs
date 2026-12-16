use anyhow::anyhow;
use crossterm::event::KeyEvent;
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
};

use crate::{
    AppResult,
    new_tui::{
        component::{Component, FocusState},
        pane::TableDescription,
        schema::{
            data_frame_field_info::DataFrameFieldInfo, data_frame_meta_info::DataFrameMetaInfo,
        },
    },
    sql::{
        Query,
        ops::{
            Next, Receiver,
            fetchers::summary::{self, Summary},
        },
    },
};

#[derive(Debug)]
pub struct DataFrameInfo {
    meta_info: DataFrameMetaInfo,
    field_info: DataFrameFieldInfo,
    summary: Option<Receiver<Summary>>,
}

impl DataFrameInfo {
    pub fn new(query: Query, description: TableDescription) -> Self {
        Self {
            meta_info: DataFrameMetaInfo::new(description),
            field_info: DataFrameFieldInfo::new(),
            summary: Some(summary::Fetcher::new(query).run()),
        }
    }

    pub fn loading(&mut self) -> bool {
        self.refresh();
        self.summary.is_some()
    }

    fn refresh(&mut self) {
        if let Some(recv) = self.summary.take() {
            match recv.recv() {
                Next::Value(summary) => self.set_summary(summary),
                Next::Done => self.set_summary(Err(anyhow!("the summary was never fetched"))),
                Next::Empty => self.summary = Some(recv),
            }
        }
    }

    fn set_summary(&mut self, summary: AppResult<Summary>) {
        match summary {
            Ok(summary) => {
                let height = summary.get(0).map_or(0, |column| column.count());
                self.meta_info
                    .set_shape(format!("{height} x {}", summary.len()));
                self.field_info.set_summary(summary);
            }
            Err(err) => {
                self.meta_info.set_shape("?");
                self.field_info.set_error(err.to_string());
            }
        }
    }
}

impl Component for DataFrameInfo {
    fn render(&mut self, area: Rect, buf: &mut Buffer, focus_state: FocusState) {
        self.refresh();
        let [meta_area, field_area] =
            Layout::vertical([Constraint::Length(4), Constraint::Fill(1)]).areas(area);
        self.meta_info.render(meta_area, buf, focus_state);
        self.field_info.render(field_area, buf, focus_state);
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        self.field_info.handle(event)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn draw(info: &mut DataFrameInfo) -> String {
        let area = Rect::new(0, 0, 100, 10);
        let mut buf = Buffer::empty(area);
        info.render(area, &mut buf, FocusState::Focused);
        (0..area.height)
            .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect::<Vec<String>>()
            .join("\n")
    }

    fn settled(sql: &str) -> String {
        let mut info = DataFrameInfo::new(
            Query::new(sql).unwrap(),
            TableDescription::Table("people".to_owned()),
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        while info.loading() {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the summary"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        draw(&mut info)
    }

    #[test]
    fn columns_are_summarized() {
        let frame = settled("SELECT * FROM (VALUES (1, 'x'), (NULL, 'yy')) v(num, txt)");
        for text in [
            "people", "2 x 2", "num", "INTEGER", "50.00%", "txt", "VARCHAR", "0.00%", "yy",
        ] {
            assert!(frame.contains(text), "{text} is missing from\n{frame}");
        }
    }

    #[test]
    fn empty_tables_have_no_rows() {
        let frame = settled("SELECT 1 AS a WHERE false");
        assert!(frame.contains("0 x 1"), "{frame}");
    }

    #[test]
    fn errors_are_shown() {
        let frame = settled("SELECT * FROM missing_table");
        assert!(frame.contains("missing_table"), "{frame}");
        assert!(frame.contains("Shape         ?"), "{frame}");
    }
}
