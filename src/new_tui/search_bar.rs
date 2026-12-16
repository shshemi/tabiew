use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    widgets::{Block, Widget},
};

use crate::{
    AppResult,
    handler::message::Message,
    new_tui::{
        app_default::{AppDefault, AppTitle},
        component::{Component, FocusState},
        icons,
        pane::TableDescription,
        widgets::input::Input,
    },
    sql::{
        Query,
        queries::{ExactSearch, FuzzySearch},
    },
};

#[derive(Debug, Clone, Copy)]
pub enum SearchType {
    Fuzzy,
    Exact,
}

#[derive(Debug)]
pub struct SearchBar {
    input: Input,
    search_type: SearchType,
    source: Query,
    searched: String,
    started: bool,
}

impl SearchBar {
    pub fn new(source: Query, search_type: SearchType) -> Self {
        SearchBar {
            input: Input::default(),
            search_type,
            source,
            searched: String::new(),
            started: false,
        }
    }

    pub fn description(&self) -> TableDescription {
        match self.search_type {
            SearchType::Fuzzy => TableDescription::FuzzySearch(self.searched.clone()),
            SearchType::Exact => TableDescription::Search(self.searched.clone()),
        }
    }

    pub fn started(&self) -> bool {
        self.started
    }

    pub fn latest(&mut self) -> Option<AppResult<Query>> {
        let pattern = self.input.value();
        if pattern == self.searched {
            return None;
        }
        self.searched = pattern.to_owned();
        self.started = true;
        if pattern.is_empty() {
            return Some(Ok(self.source.clone()));
        }
        Some(match self.search_type {
            SearchType::Fuzzy => FuzzySearch::new(pattern).build(&self.source),
            SearchType::Exact => ExactSearch::new(pattern).build(&self.source),
        })
    }
}

impl Component for SearchBar {
    fn render(&mut self, area: Rect, buf: &mut Buffer, focus_state: FocusState) {
        let title = match self.search_type {
            SearchType::Fuzzy => icons::FUZZY_SEARCH.title("Fuzzy Search"),
            SearchType::Exact => icons::SEARCH.title("Search"),
        };
        let block = Block::app_default().app_title(title);
        let inner = block.inner(area);
        block.render(area, buf);
        self.input.render(inner, buf, focus_state);
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        self.input.handle(event)
            || match (event.code, event.modifiers) {
                (KeyCode::Esc, KeyModifiers::NONE) => {
                    Message::PaneDismissModal.enqueue();
                    if self.started {
                        Message::PanePopQuery.enqueue();
                    }
                    true
                }
                (KeyCode::Enter, KeyModifiers::NONE) => {
                    Message::PaneDismissModal.enqueue();
                    true
                }
                _ => false,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "SELECT 'x' AS a";

    fn bar(search_type: SearchType) -> SearchBar {
        SearchBar::new(Query::new(SOURCE).unwrap(), search_type)
    }

    fn typed(bar: &mut SearchBar, code: KeyCode) -> Option<Query> {
        assert!(bar.handle(KeyEvent::new(code, KeyModifiers::NONE)));
        bar.latest().map(Result::unwrap)
    }

    #[test]
    fn only_new_patterns_are_searched() {
        let mut bar = bar(SearchType::Exact);
        assert!(bar.latest().is_none());
        let query = typed(&mut bar, KeyCode::Char('x')).unwrap();
        assert!(query.as_str().contains("contains("), "{}", query.as_str());
        assert!(bar.latest().is_none());
        assert!(typed(&mut bar, KeyCode::Left).is_none());
    }

    #[test]
    fn clearing_the_pattern_restores_the_source() {
        let mut bar = bar(SearchType::Fuzzy);
        let query = typed(&mut bar, KeyCode::Char('x')).unwrap();
        assert!(
            query.as_str().contains("levenshtein("),
            "{}",
            query.as_str()
        );
        assert_eq!(
            typed(&mut bar, KeyCode::Backspace),
            Some(bar.source.clone())
        );
    }

    #[test]
    fn description_follows_the_searched_pattern() {
        let mut bar = bar(SearchType::Fuzzy);
        typed(&mut bar, KeyCode::Char('x'));
        let description = bar.description();
        assert_eq!(description.variant(), "Fuzzy Search");
        assert_eq!(description.description(), "x");
    }
}
