use anyhow::anyhow;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{buffer::Buffer, layout::Rect};

use crate::{
    AppResult,
    collections::capped_vec::CappedVec,
    handler::message::Message,
    new_tui::{
        component::{Component, FocusState},
        icons,
        misc::sql_suggester::{SqlSuggester, SqlSuggestion},
        pane::TableDescription,
        popups::pickers::text_picker_with_suggestion::{
            Provider, Suggestion, TextPickerWithSuggestion,
        },
        widgets::input::Input,
    },
    sql::{
        Query,
        ops::{
            Next, Receiver,
            fetchers::schema::{self, Schema},
        },
    },
};

const CURRENT_TABLE: &str = "_";

static HISTORY: CappedVec<String> = CappedVec::<String>::new(24);

#[derive(Debug)]
pub struct SqlQueryPicker {
    picker: TextPickerWithSuggestion<SqlQueryProvider>,
    current: Option<Query>,
    submitted: Option<Submitted>,
}

impl SqlQueryPicker {
    pub fn new(current: Option<Query>, columns: Vec<String>) -> Self {
        let provider = SqlQueryProvider {
            history: HISTORY.to_vec(),
            suggester: SqlSuggester::new(columns).with_catalog(),
        };
        Self {
            picker: TextPickerWithSuggestion::new(provider)
                .with_title(icons::DATABASE.title("SQL")),
            current,
            submitted: None,
        }
    }

    fn submit(&mut self) -> AppResult<()> {
        let value = self.picker.value().to_owned();
        let query = resolve(&Query::new(&value)?, self.current.as_ref())?;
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
}

impl Component for SqlQueryPicker {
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
                        Message::AppShowToast(err.to_string()).enqueue();
                    }
                    true
                }
                (KeyCode::Esc, KeyModifiers::NONE) => {
                    Message::AppDismissOverlay.enqueue();
                    true
                }
                _ => false,
            }
    }

    fn tick(&mut self) {
        match self.checked() {
            Some(Ok(Submitted { query, value, .. })) => {
                HISTORY.push(value.clone());
                Message::AppDismissOverlay.enqueue();
                Message::TabsAddPane(query, TableDescription::Query(value)).enqueue();
            }
            Some(Err(err)) => Message::AppShowToast(err.to_string()).enqueue(),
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

#[derive(Debug)]
struct SqlQueryProvider {
    history: Vec<String>,
    suggester: SqlSuggester,
}

impl Provider for SqlQueryProvider {
    type Suggestion = HistoryOrSqlSuggestion;

    fn suggestions(&mut self, query: &str, cursor: usize) -> Vec<HistoryOrSqlSuggestion> {
        let suggestions = self.suggester.suggestions(query, cursor);
        match query.is_empty() {
            true => self
                .history
                .iter()
                .cloned()
                .map(HistoryOrSqlSuggestion::History)
                .collect(),
            false => suggestions
                .into_iter()
                .map(HistoryOrSqlSuggestion::SqlSuggestion)
                .collect(),
        }
    }

    fn fetched(&mut self) -> Option<Vec<HistoryOrSqlSuggestion>> {
        self.suggester.fetched().map(|suggestions| {
            suggestions
                .into_iter()
                .map(HistoryOrSqlSuggestion::SqlSuggestion)
                .collect()
        })
    }
}

#[derive(Debug, Clone)]
enum HistoryOrSqlSuggestion {
    SqlSuggestion(SqlSuggestion),
    History(String),
}

impl Suggestion for HistoryOrSqlSuggestion {
    fn title(&self) -> &str {
        match self {
            HistoryOrSqlSuggestion::SqlSuggestion(suggestion) => suggestion.title(),
            HistoryOrSqlSuggestion::History(text) => text,
        }
    }

    fn apply_to(&self, input: &mut Input) {
        match self {
            HistoryOrSqlSuggestion::SqlSuggestion(suggestion) => suggestion.apply_to(input),
            HistoryOrSqlSuggestion::History(text) => input.set_value(text.to_owned()),
        }
    }
}

fn resolve(query: &Query, current: Option<&Query>) -> AppResult<Query> {
    let sql = query.as_str();
    let uses_current = sql
        .split(|character: char| !character.is_alphanumeric() && character != '_')
        .any(|word| word == CURRENT_TABLE);
    match current {
        Some(current) if uses_current => Query::new(&format!(
            "WITH {CURRENT_TABLE} AS ({}) SELECT * FROM ({sql})",
            current.as_str()
        )),
        Some(_) | None => Ok(query.clone()),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn submit(current: Option<&str>, value: &str) -> AppResult<Submitted> {
        let current = current.map(|sql| Query::new(sql).unwrap());
        let mut picker = SqlQueryPicker::new(current, Vec::new());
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
    fn underscore_is_the_current_table() {
        let current = Some("SELECT range AS n FROM range(5)");
        for value in [
            "select max(n) from _",
            "with a as (select * from _) select * from a order by n;",
            "select * from _ -- comment",
        ] {
            assert_eq!(submit(current, value).unwrap().value, value);
        }
        assert!(submit(None, "select * from _").is_err());
    }

    #[test]
    fn other_queries_are_left_alone() {
        let submitted = submit(Some("SELECT 1 AS a"), "select 2 as my_column").unwrap();
        assert_eq!(
            submitted.query,
            Query::new("select 2 as my_column").unwrap()
        );
    }

    #[test]
    fn broken_queries_are_rejected() {
        assert!(submit(None, "").is_err());
        assert!(submit(None, "selec 1").is_err());
        let err = submit(None, "select * from no_such_table").unwrap_err();
        assert!(err.to_string().contains("no_such_table"), "{err}");
    }
}
