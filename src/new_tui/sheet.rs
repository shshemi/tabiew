use anyhow::anyhow;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Rect},
    style::Modifier,
    text::{Span, Text},
    widgets::{Block, Clear, Paragraph, Widget, Wrap},
};

use crate::{
    AppResult,
    handler::message::Message,
    misc::{config::theme, osc52::CopyToClipboardOsc52},
    new_tui::{
        app_default::{AppDefault, AppTitle},
        component::{Component, FocusState},
        icons,
        misc::text_builder::TextBuilder,
        tag_line::{Tag, TagLine},
        utils::Scroll,
    },
    sql::{
        Query,
        ops::{
            Next, Receiver,
            fetchers::rows::{self, Value},
        },
    },
};

#[derive(Debug)]
pub struct Sheet {
    scroll: Scroll,
    format: Format,
    source: Option<Source>,
    fetching: Option<(Source, Receiver<Vec<Value>>)>,
    fetched: Option<(Source, AppResult<Option<Value>>)>,
}

impl Sheet {
    pub fn new(query: &Query, row: Option<usize>) -> Self {
        let mut sheet = Self {
            scroll: Scroll::default(),
            format: Format::default(),
            source: None,
            fetching: None,
            fetched: None,
        };
        sheet.show(query, row);
        sheet
    }

    pub fn show(&mut self, query: &Query, row: Option<usize>) {
        let shown = match (&self.source, row) {
            (Some(source), Some(row)) => source.row == row && source.query == *query,
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        };
        if !shown {
            self.source = row.map(|row| Source {
                query: query.clone(),
                row,
            });
        }
        self.refresh();
    }

    fn refresh(&mut self) {
        if let Some((source, recv)) = self.fetching.take() {
            match recv.recv() {
                Next::Value(rows) => {
                    let row = rows.map(|rows| rows.into_iter().next());
                    self.fetched = Some((source, row));
                }
                Next::Done => {
                    self.fetched = Some((source, Err(anyhow!("the row was never fetched"))));
                }
                Next::Empty => self.fetching = Some((source, recv)),
            }
        }
        let fetched = self.fetched.as_ref().map(|(source, _)| source);
        if let Some(source) = &self.source
            && self.fetching.is_none()
            && fetched != Some(source)
        {
            let rows = source.row..source.row + 1;
            let recv = rows::Fetcher::new(source.query.clone(), rows).run();
            self.fetching = Some((source.clone(), recv));
        }
    }

    fn copy(&self) {
        if let Some((source, Ok(Some(value)))) = &self.fetched {
            match self.format.pretty_string(value) {
                Ok(text) => {
                    text.copy_to_clipboard_via_osc52();
                    Message::AppShowToast(format!("Row #{} copied to clipboard", source.row + 1))
                        .enqueue();
                }
                Err(err) => Message::AppShowError(err.to_string()).enqueue(),
            }
        }
    }
}

impl Component for Sheet {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _focus_state: FocusState) {
        Clear.render(area, buf);
        self.refresh();

        if self.source.is_none() {
            return;
        }
        let (title, text) = match &self.fetched {
            Some((source, Ok(Some(value)))) => {
                (format!("Row {}", source.row + 1), self.format.styled(value))
            }
            Some((_, Ok(None))) => return,
            Some((source, Err(err))) => (
                format!("Row {}", source.row + 1),
                Text::styled(err.to_string(), theme().error()),
            ),
            None => (String::new(), Text::raw("Fetching…")),
        };
        let paragraph = Paragraph::new(text)
            .block(
                Block::app_default()
                    .app_title(title)
                    .title_bottom(
                        TagLine::new()
                            .mono_color()
                            .centered()
                            .tag(Tag::new(
                                icons::HEIGHT.str("Scroll"),
                                "Shift+\u{2193}\u{2191}/JK",
                            ))
                            .tag(Tag::new(icons::COPY.str("Copy"), "C"))
                            .tag(Tag::new(icons::JSON.str("Format"), "F")),
                    )
                    .title_alignment(Alignment::Center),
            )
            .wrap(Wrap { trim: false });

        self.scroll.adjust(
            paragraph.line_count(area.width),
            area.height.saturating_sub(2),
        );
        paragraph
            .scroll((self.scroll.val_u16(), 0))
            .render(area, buf);
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        match (event.code, event.modifiers) {
            (KeyCode::Char('K'), KeyModifiers::NONE | KeyModifiers::SHIFT)
            | (KeyCode::Up, KeyModifiers::SHIFT) => {
                self.scroll.up();
                true
            }
            (KeyCode::Char('J'), KeyModifiers::NONE | KeyModifiers::SHIFT)
            | (KeyCode::Down, KeyModifiers::SHIFT) => {
                self.scroll.down();
                true
            }
            (KeyCode::Char('f'), KeyModifiers::NONE) => {
                self.format = self.format.toggled();
                self.scroll.reset();
                true
            }
            (KeyCode::Char('c'), KeyModifiers::NONE) => {
                self.copy();
                true
            }
            (KeyCode::Esc, KeyModifiers::NONE) | (KeyCode::Char('q'), KeyModifiers::NONE) => {
                Message::PaneDismissSheet.enqueue();
                true
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Source {
    query: Query,
    row: usize,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Format {
    #[default]
    Json,
    Yaml,
}

impl Format {
    fn toggled(self) -> Self {
        match self {
            Format::Yaml => Format::Json,
            Format::Json => Format::Yaml,
        }
    }

    fn styled(self, value: &Value) -> Text<'static> {
        let mut tb = TextBuilder::default();
        match self {
            Format::Json => styled_json(&mut tb, value, 0),
            Format::Yaml => styled_yaml(&mut tb, value, 0),
        }
        tb.into_text()
    }

    fn pretty_string(self, value: &Value) -> AppResult<String> {
        match self {
            Format::Json => Ok(serde_json::to_string_pretty(value)?),
            Format::Yaml => Ok(self.styled(value).to_string()),
        }
    }
}

fn styled_json(tb: &mut TextBuilder, value: &Value, lvl: usize) {
    match value {
        Value::Null => tb.push_span(Span::styled(
            "null",
            theme().subtext().add_modifier(Modifier::ITALIC),
        )),
        Value::Bool(b) => tb.push_span(styled_json_text(b.to_string())),
        Value::UInt(u) => tb.push_span(styled_json_text(u.to_string())),
        Value::Int(i) => tb.push_span(styled_json_text(i.to_string())),
        Value::Float(f) => tb.push_span(styled_json_text(
            serde_json::Number::from_f64(*f).map_or_else(|| f.to_string(), |n| n.to_string()),
        )),
        Value::String(s) => tb.push_span(styled_json_text(styled_json_quoted(s))),
        Value::Array(arr) if arr.is_empty() => tb.push_span(styled_json_punctuation("[]")),
        Value::Object(map) if map.is_empty() => tb.push_span(styled_json_punctuation("{}")),
        Value::Array(arr) => {
            tb.push_span(styled_json_punctuation("["));
            let last = arr.len() - 1;
            for (idx, v) in arr.iter().enumerate() {
                tb.new_line();
                tb.push_span(styled_json_indent(lvl + 1));
                styled_json(tb, v, lvl + 1);
                if idx != last {
                    tb.push_span(styled_json_punctuation(","));
                }
            }
            tb.new_line();
            tb.push_span(styled_json_indent(lvl));
            tb.push_span(styled_json_punctuation("]"));
        }
        Value::Object(map) => {
            tb.push_span(styled_json_punctuation("{"));
            let last = map.len() - 1;
            for (idx, (k, v)) in map.iter().enumerate() {
                tb.new_line();
                tb.push_span(styled_json_indent(lvl + 1));
                tb.push_span(Span::styled(styled_json_quoted(k), theme().header(idx)));
                tb.push_span(styled_json_punctuation(": "));
                styled_json(tb, v, lvl + 1);
                if idx != last {
                    tb.push_span(styled_json_punctuation(","));
                }
            }
            tb.new_line();
            tb.push_span(styled_json_indent(lvl));
            tb.push_span(styled_json_punctuation("}"));
        }
    }
}

fn styled_json_punctuation(text: &'static str) -> Span<'static> {
    Span::styled(text, theme().subtext())
}

fn styled_json_indent(lvl: usize) -> Span<'static> {
    Span::styled("  ".repeat(lvl), theme().subtext())
}

fn styled_json_text(text: String) -> Span<'static> {
    Span::styled(text, theme().text())
}

fn styled_json_quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}

fn styled_yaml(tb: &mut TextBuilder, value: &Value, lvl: usize) {
    match value {
        Value::Null => tb.push_span(Span::styled(
            "null",
            theme().subtext().add_modifier(Modifier::ITALIC),
        )),
        Value::Bool(b) => tb.push_span(styled_yaml_text(b.to_string())),
        Value::UInt(u) => tb.push_span(styled_yaml_text(u.to_string())),
        Value::Int(i) => tb.push_span(styled_yaml_text(i.to_string())),
        Value::Float(f) => tb.push_span(styled_yaml_text(
            serde_json::Number::from_f64(*f).map_or_else(|| f.to_string(), |n| n.to_string()),
        )),
        Value::String(s) => tb.push_span(styled_yaml_text(styled_yaml_quoted(s))),
        Value::Array(arr) if arr.is_empty() => tb.push_span(styled_yaml_punctuation("[]")),
        Value::Object(map) if map.is_empty() => tb.push_span(styled_yaml_punctuation("{}")),
        Value::Array(arr) => {
            for (idx, v) in arr.iter().enumerate() {
                if idx != 0 {
                    tb.new_line();
                    tb.push_span(styled_yaml_indent(lvl));
                }
                tb.push_span(styled_yaml_punctuation("- "));
                styled_yaml(tb, v, lvl + 1);
            }
        }
        Value::Object(map) => {
            for (idx, (k, v)) in map.iter().enumerate() {
                if idx != 0 {
                    tb.new_line();
                    tb.push_span(styled_yaml_indent(lvl));
                }
                tb.push_span(Span::styled(styled_yaml_quoted(k), theme().header(idx)));
                tb.push_span(styled_yaml_punctuation(":"));
                if styled_yaml_is_block(v) {
                    tb.new_line();
                    tb.push_span(styled_yaml_indent(lvl + 1));
                } else {
                    tb.push_span(styled_yaml_punctuation(" "));
                }
                styled_yaml(tb, v, lvl + 1);
            }
        }
    }
}

fn styled_yaml_punctuation(text: &'static str) -> Span<'static> {
    Span::styled(text, theme().subtext())
}

fn styled_yaml_indent(lvl: usize) -> Span<'static> {
    Span::styled("  ".repeat(lvl), theme().subtext())
}

fn styled_yaml_text(text: String) -> Span<'static> {
    Span::styled(text, theme().text())
}

fn styled_yaml_is_block(value: &Value) -> bool {
    match value {
        Value::Array(arr) => !arr.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Null
        | Value::Bool(_)
        | Value::Int(_)
        | Value::UInt(_)
        | Value::Float(_)
        | Value::String(_) => false,
    }
}

fn styled_yaml_quoted(s: &str) -> String {
    let lower = s.to_lowercase();
    let reserved = matches!(
        lower.as_str(),
        "null" | "~" | "true" | "false" | "yes" | "no" | "on" | "off" | "y" | "n"
    ) || matches!(lower.as_str(), ".inf" | "-.inf" | "+.inf" | ".nan")
        || lower.starts_with("0x")
        || lower.starts_with("0o")
        || s.parse::<f64>().is_ok();
    let special = s.is_empty()
        || s.starts_with(|c: char| "-?:,[]{}#&*!|>'\"%@`".contains(c) || c.is_whitespace())
        || s.ends_with(|c: char| c == ':' || c.is_whitespace())
        || s.contains(": ")
        || s.contains(" #")
        || s.contains(char::is_control);
    if reserved || special {
        styled_json_quoted(s)
    } else {
        s.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
    }

    fn draw(sheet: &mut Sheet) -> String {
        let area = Rect::new(0, 0, 40, 12);
        let mut buf = Buffer::empty(area);
        sheet.render(area, &mut buf, FocusState::Focused);
        (0..area.height)
            .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect::<Vec<String>>()
            .join("\n")
    }

    fn settle(sheet: &mut Sheet) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let frame = draw(sheet);
            if sheet.fetching.is_none() {
                return frame;
            }
            assert!(Instant::now() < deadline, "timed out, last frame:\n{frame}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn row_is_shown_as_json_and_yaml() {
        let mut sheet = Sheet::new(&query("SELECT 1 AS a, ['x', 'y'] AS b"), Some(0));
        let frame = settle(&mut sheet);
        assert!(frame.contains("Row 1"), "{frame}");
        assert!(frame.contains("\"a\": 1,"), "{frame}");
        assert!(frame.contains("    \"x\","), "{frame}");
        sheet.handle(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        let frame = draw(&mut sheet);
        assert!(frame.contains("a: 1"), "{frame}");
        assert!(frame.contains("  - x"), "{frame}");
    }

    #[test]
    fn previous_row_stays_until_the_next_one_arrives() {
        let query = query("SELECT range AS n FROM range(10)");
        let mut sheet = Sheet::new(&query, Some(3));
        assert!(settle(&mut sheet).contains("Row 4"));
        sheet.source = None;
        sheet.show(&query, Some(7));
        assert!(matches!(&sheet.fetched, Some((source, _)) if source.row == 3));
        let frame = settle(&mut sheet);
        assert!(frame.contains("Row 8"), "{frame}");
        assert!(frame.contains("\"n\": 7"), "{frame}");
    }

    #[test]
    fn only_the_newest_row_is_fetched_next() {
        let query = query("SELECT range AS n FROM range(10)");
        let mut sheet = Sheet::new(&query, Some(0));
        for row in 1..10 {
            sheet.show(&query, Some(row));
        }
        let frame = settle(&mut sheet);
        assert!(frame.contains("Row 10"), "{frame}");
    }

    #[test]
    fn missing_rows_show_nothing() {
        let mut sheet = Sheet::new(&query("SELECT 1 AS a WHERE false"), Some(0));
        assert_eq!(settle(&mut sheet).trim(), "");
        let mut sheet = Sheet::new(&query("SELECT 1 AS a"), None);
        assert_eq!(settle(&mut sheet).trim(), "");
    }

    #[test]
    fn errors_are_shown() {
        let mut sheet = Sheet::new(&query("SELECT error('boom') AS a"), Some(0));
        let frame = settle(&mut sheet);
        assert!(frame.contains("boom"), "{frame}");
    }

    #[test]
    fn copied_text_matches_the_format() {
        let mut sheet = Sheet::new(&query("SELECT 'no' AS a, 1.5::DOUBLE AS b"), Some(0));
        settle(&mut sheet);
        let Some((_, Ok(Some(value)))) = &sheet.fetched else {
            panic!("the row was not fetched");
        };
        assert_eq!(
            Format::Json.pretty_string(value).unwrap(),
            "{\n  \"a\": \"no\",\n  \"b\": 1.5\n}"
        );
        assert_eq!(
            Format::Yaml.pretty_string(value).unwrap(),
            "a: \"no\"\nb: 1.5"
        );
    }
}
