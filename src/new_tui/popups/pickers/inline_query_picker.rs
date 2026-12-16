use anyhow::anyhow;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{buffer::Buffer, layout::Rect};

use crate::{
    AppResult,
    handler::message::Message,
    new_tui::{
        component::{Component, FocusState},
        misc::sql_suggester::SqlSuggester,
        pane::TableDescription,
        popups::pickers::text_picker_with_suggestion::TextPickerWithSuggestion,
    },
    sql::{
        Query,
        ops::{
            Next, Receiver,
            fetchers::schema::{self, Schema},
        },
        queries::{Filter, Select, Sort},
    },
};

#[derive(Debug)]
pub struct InlineQueryPicker {
    picker: TextPickerWithSuggestion<SqlSuggester>,
    query: Query,
    query_type: QueryType,
    submitted: Option<Submitted>,
}

impl InlineQueryPicker {
    pub fn new(query: Query, columns: Vec<String>, query_type: QueryType) -> Self {
        let suggester = SqlSuggester::new(columns).with_prefix(query_type.sql_prefix());
        Self {
            picker: TextPickerWithSuggestion::new(suggester).with_title(query_type.title()),
            query,
            query_type,
            submitted: None,
        }
    }

    fn submit(&mut self) -> AppResult<()> {
        let value = self.picker.value().to_owned();
        let query = match self.query_type {
            QueryType::Select => Select::new(value.as_str()).build(&self.query),
            QueryType::Filter => Filter::new(value.as_str()).build(&self.query),
            QueryType::Order => Sort::new(value.as_str()).build(&self.query),
        }?;
        self.submitted = Some(Submitted {
            schema: schema::Fetcher::new(query.clone()).run(),
            query,
            value,
        });
        Ok(())
    }

    fn checked(&mut self) -> Option<AppResult<Submitted>> {
        let submitted = self.submitted.take()?;
        match submitted.schema.recv() {
            Next::Value(Ok(_)) => Some(Ok(submitted)),
            Next::Value(Err(err)) => Some(Err(err)),
            Next::Done => Some(Err(anyhow!("query check stopped without an answer"))),
            Next::Empty => {
                self.submitted = Some(submitted);
                None
            }
        }
    }

    fn push(&self, submitted: Submitted) {
        let Submitted { query, value, .. } = submitted;
        let (toast, description) = match self.query_type {
            QueryType::Select => (
                format!("Column selection '{value}' occurred"),
                TableDescription::Select(value),
            ),
            QueryType::Filter => (
                format!("Filter '{value}' applied"),
                TableDescription::Filter(value),
            ),
            QueryType::Order => (
                format!("Data frame ordered by '{value}'"),
                TableDescription::Order(value),
            ),
        };
        Message::PaneDismissModal.enqueue();
        Message::PanePushQuery(query, description).enqueue();
        Message::AppShowToast(toast).enqueue();
    }
}

impl Component for InlineQueryPicker {
    fn render(&mut self, area: Rect, buf: &mut Buffer, focus_state: FocusState) {
        self.picker.render(area, buf, focus_state);
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        self.picker.handle_text(event)
            || match (event.code, event.modifiers) {
                (KeyCode::Tab, KeyModifiers::NONE) => {
                    self.picker.apply_selected_suggestion();
                    true
                }
                (KeyCode::Enter, KeyModifiers::NONE) => {
                    if self.picker.selected_suggestion().is_some() {
                        self.picker.apply_selected_suggestion();
                    } else if let Err(err) = self.submit() {
                        Message::PaneDismissModal.enqueue();
                        Message::AppShowError(err.to_string()).enqueue();
                    }
                    true
                }
                (KeyCode::Esc, KeyModifiers::NONE) => {
                    Message::PaneDismissModal.enqueue();
                    true
                }
                _ => false,
            }
    }

    fn tick(&mut self) {
        match self.checked() {
            Some(Ok(submitted)) => self.push(submitted),
            Some(Err(err)) => {
                Message::PaneDismissModal.enqueue();
                Message::AppShowError(err.to_string()).enqueue();
            }
            None => {}
        }
    }
}

#[derive(Debug)]
struct Submitted {
    query: Query,
    value: String,
    schema: Receiver<Schema>,
}

#[derive(Debug, Clone, Copy)]
pub enum QueryType {
    Select,
    Filter,
    Order,
}

impl QueryType {
    fn title(&self) -> &'static str {
        match self {
            QueryType::Select => "Select",
            QueryType::Filter => "Filter",
            QueryType::Order => "Order",
        }
    }

    fn sql_prefix(&self) -> &'static str {
        match self {
            QueryType::Select => "SELECT ",
            QueryType::Filter => "SELECT * FROM _ WHERE ",
            QueryType::Order => "SELECT * FROM _ ORDER BY ",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn submit(query_type: QueryType, value: &str) -> AppResult<Submitted> {
        let query = Query::new("SELECT range AS a, range AS b FROM range(3)").unwrap();
        let mut picker = InlineQueryPicker::new(query, Vec::new(), query_type);
        for character in value.chars() {
            picker.handle(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        picker.submit()?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(checked) = picker.checked() {
                return checked;
            }
            assert!(Instant::now() < deadline, "timed out waiting for the check");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn valid_input_becomes_a_query() {
        for (query_type, value, clause) in [
            (QueryType::Select, "a + b", "SELECT (a + b)"),
            (QueryType::Filter, "a > 1", "WHERE (a > 1)"),
            (QueryType::Order, "b desc", "ORDER BY b DESC"),
        ] {
            let submitted = submit(query_type, value).unwrap();
            assert_eq!(submitted.value, value);
            assert!(
                submitted.query.as_str().contains(clause),
                "{}",
                submitted.query.as_str()
            );
        }
    }

    #[test]
    fn unknown_columns_are_rejected() {
        let err = submit(QueryType::Filter, "missing > 1").unwrap_err();
        assert!(err.to_string().contains("missing"), "{err}");
    }

    #[test]
    fn broken_and_empty_input_is_rejected() {
        assert!(submit(QueryType::Filter, "a >").is_err());
        assert!(submit(QueryType::Select, "").is_err());
    }
}
