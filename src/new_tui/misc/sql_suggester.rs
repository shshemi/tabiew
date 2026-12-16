use itertools::Itertools;

use crate::{
    new_tui::{
        popups::pickers::text_picker_with_suggestion::{Provider, Suggestion},
        widgets::input::Input,
    },
    sql::ops::{
        Next, Receiver,
        extensions::{Autocomplete, IsInstalled, Token},
        fetchers::auto_complete::{self, SuggestionType},
    },
};

#[derive(Debug)]
pub struct SqlSuggester {
    columns: Vec<String>,
    prefix: &'static str,
    catalog: bool,
    input: String,
    token: TokenState,
    fetch: FetchState,
}

impl SqlSuggester {
    pub fn new(columns: Vec<String>) -> Self {
        Self {
            columns,
            prefix: "",
            catalog: false,
            input: String::new(),
            token: TokenState::Fetching(IsInstalled::new().run()),
            fetch: FetchState::Idle,
        }
    }

    pub fn with_prefix(mut self, prefix: &'static str) -> Self {
        self.prefix = prefix;
        self
    }

    pub fn with_catalog(mut self) -> Self {
        self.catalog = true;
        self
    }

    fn matching_columns(&self) -> Vec<SqlSuggestion> {
        let start = word_start(&self.input);
        let word = &self.input[start..];
        self.columns
            .iter()
            .filter(|column| completes(column, word))
            .map(|column| SqlSuggestion::new(identifier(column), start, " "))
            .collect()
    }

    fn merged(&self, fetched: Vec<auto_complete::Suggestion>) -> Vec<SqlSuggestion> {
        let fetched = fetched
            .iter()
            .filter(|suggestion| self.catalog || !from_catalog(suggestion.kind()))
            .filter_map(|suggestion| {
                let start = suggestion.start().checked_sub(self.prefix.len())?;
                let word = self.input.get(start..)?;
                completes(suggestion.text(), word).then(|| {
                    SqlSuggestion::new(
                        suggestion.text().trim_end(),
                        start,
                        suffix(suggestion.kind()),
                    )
                })
            })
            .collect_vec();
        let complete = fetched
            .iter()
            .any(|suggestion| is_complete(&suggestion.text, &self.input[suggestion.start..]));
        if complete {
            return Vec::new();
        }
        self.matching_columns()
            .into_iter()
            .chain(fetched)
            .unique_by(|suggestion| suggestion.text.clone())
            .collect()
    }
}

impl Provider for SqlSuggester {
    type Suggestion = SqlSuggestion;

    fn suggestions(&mut self, query: &str, cursor: usize) -> Vec<SqlSuggestion> {
        self.input = query[..byte_offset(query, cursor)].to_owned();
        let word = &self.input[word_start(&self.input)..];
        let complete = self.columns.iter().any(|column| is_complete(column, word));
        if complete || self.input.is_empty() || self.input.ends_with(char::is_whitespace) {
            self.fetch = FetchState::Idle;
            return Vec::new();
        }
        self.fetch = FetchState::Queued;
        self.matching_columns()
    }

    fn fetched(&mut self) -> Option<Vec<SqlSuggestion>> {
        match (&self.fetch, self.token.get()) {
            (FetchState::Queued, Some(token)) => {
                let input = format!("{}{}", self.prefix, self.input);
                self.fetch = FetchState::Fetching(auto_complete::Fetcher::new(token, input).run());
            }
            (FetchState::Queued, None) | (FetchState::Idle | FetchState::Fetching(_), _) => {}
        }
        let next = match &self.fetch {
            FetchState::Fetching(recv) => recv.recv(),
            FetchState::Idle | FetchState::Queued => return None,
        };
        match next {
            Next::Value(Ok(fetched)) => {
                self.fetch = FetchState::Idle;
                Some(self.merged(fetched))
            }
            Next::Value(Err(_)) | Next::Done => {
                self.fetch = FetchState::Idle;
                None
            }
            Next::Empty => None,
        }
    }
}

#[derive(Debug)]
enum TokenState {
    Fetching(Receiver<Option<Token<Autocomplete>>>),
    Value(Token<Autocomplete>),
    Unavailable,
}

impl TokenState {
    fn get(&mut self) -> Option<Token<Autocomplete>> {
        if let TokenState::Fetching(recv) = self {
            match recv.recv() {
                Next::Value(Ok(Some(token))) => *self = TokenState::Value(token),
                Next::Value(Ok(None) | Err(_)) | Next::Done => *self = TokenState::Unavailable,
                Next::Empty => {}
            }
        }
        match self {
            TokenState::Value(token) => Some(*token),
            TokenState::Fetching(_) | TokenState::Unavailable => None,
        }
    }
}

#[derive(Debug)]
enum FetchState {
    Idle,
    Queued,
    Fetching(Receiver<Vec<auto_complete::Suggestion>>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlSuggestion {
    text: String,
    start: usize,
    suffix: &'static str,
}

impl SqlSuggestion {
    fn new(text: impl Into<String>, start: usize, suffix: &'static str) -> Self {
        Self {
            text: text.into(),
            start,
            suffix,
        }
    }
}

impl Suggestion for SqlSuggestion {
    fn title(&self) -> &str {
        &self.text
    }

    fn apply_to(&self, input: &mut Input) {
        let cursor = byte_offset(input.value(), input.cursor());
        let typed = input
            .value()
            .get(self.start..cursor)
            .map_or(0, |typed| typed.chars().count());
        let suffix = if input.value()[cursor..].starts_with(char::is_whitespace) {
            ""
        } else {
            self.suffix
        };
        for _ in 0..typed {
            input.delete_prev();
        }
        for character in self.text.chars().chain(suffix.chars()) {
            input.insert(character);
        }
    }
}

fn byte_offset(text: &str, cursor: usize) -> usize {
    text.char_indices()
        .nth(cursor)
        .map_or(text.len(), |(offset, _)| offset)
}

fn word_start(input: &str) -> usize {
    let start = input
        .trim_end_matches(|character: char| character.is_alphanumeric() || character == '_')
        .len();
    match input[..start].ends_with('"') {
        true => start - 1,
        false => start,
    }
}

fn completes(text: &str, word: &str) -> bool {
    let word = word.trim_start_matches('"').to_lowercase();
    let text = text.trim_start_matches('"').to_lowercase();
    !word.is_empty() && text.starts_with(&word)
}

fn is_complete(text: &str, word: &str) -> bool {
    text.trim_matches('"').to_lowercase() == word.trim_matches('"').to_lowercase()
}

fn identifier(name: &str) -> String {
    let plain = !name.starts_with(|character: char| character.is_ascii_digit())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_');
    match plain {
        true => name.to_owned(),
        false => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

fn from_catalog(kind: &SuggestionType) -> bool {
    match kind {
        SuggestionType::Catalog
        | SuggestionType::Schema
        | SuggestionType::Table
        | SuggestionType::Column
        | SuggestionType::File
        | SuggestionType::TableFunction
        | SuggestionType::PragmaFunction
        | SuggestionType::Setting => true,
        SuggestionType::Keyword
        | SuggestionType::Type
        | SuggestionType::ScalarFunction
        | SuggestionType::Other(_) => false,
    }
}

fn suffix(kind: &SuggestionType) -> &'static str {
    match kind {
        SuggestionType::Keyword
        | SuggestionType::Table
        | SuggestionType::Column
        | SuggestionType::Type
        | SuggestionType::Setting => " ",
        SuggestionType::Catalog
        | SuggestionType::Schema
        | SuggestionType::File
        | SuggestionType::ScalarFunction
        | SuggestionType::TableFunction
        | SuggestionType::PragmaFunction
        | SuggestionType::Other(_) => "",
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn suggester() -> SqlSuggester {
        SqlSuggester::new(vec![
            "price".to_owned(),
            "Area Size".to_owned(),
            "a".to_owned(),
        ])
        .with_prefix("SELECT * FROM _ WHERE ")
    }

    fn titles(suggestions: &[SqlSuggestion]) -> Vec<&str> {
        suggestions.iter().map(Suggestion::title).collect()
    }

    fn fetched(suggester: &mut SqlSuggester, input: &str) -> Vec<SqlSuggestion> {
        suggester.suggestions(input, input.chars().count());
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(suggestions) = suggester.fetched() {
                return suggestions;
            }
            assert!(Instant::now() < deadline, "timed out for {input}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn applied(suggestion: &SqlSuggestion, value: &str) -> String {
        let mut input = Input::default().with_value(value.to_owned());
        suggestion.apply_to(&mut input);
        input.value().to_owned()
    }

    #[test]
    fn columns_are_suggested_right_away() {
        let mut suggester = suggester();
        assert_eq!(titles(&suggester.suggestions("pr", 2)), ["price"]);
        assert_eq!(titles(&suggester.suggestions("1 < PR", 6)), ["price"]);
        assert_eq!(titles(&suggester.suggestions("\"ar", 3)), ["\"Area Size\""]);
    }

    #[test]
    fn finished_words_have_no_suggestions() {
        let mut suggester = suggester();
        for input in ["", "price", "a", "price ", "price > 5 "] {
            assert!(suggester.suggestions(input, input.len()).is_empty());
            assert!(matches!(suggester.fetch, FetchState::Idle));
        }
        assert!(fetched(&mut suggester, "price > 5 and").is_empty());
    }

    #[test]
    fn keywords_and_functions_follow_the_columns() {
        let mut suggester = suggester();
        let suggestions = fetched(&mut suggester, "price > 5 an");
        assert_eq!(suggestions[0], SqlSuggestion::new("and", 10, " "));
        let suggestions = fetched(&mut suggester, "ar");
        assert_eq!(suggestions[0].title(), "\"Area Size\"");
        assert!(suggestions.len() > 1);
        assert!(
            titles(&suggestions[1..])
                .iter()
                .all(|title| title.starts_with("ar"))
        );
    }

    #[test]
    fn catalog_is_suggested_only_when_asked_for() {
        let input = "SELECT * FROM duckdb_tab";
        let mut suggester = SqlSuggester::new(Vec::new());
        assert!(fetched(&mut suggester, input).is_empty());
        let mut suggester = SqlSuggester::new(Vec::new()).with_catalog();
        assert!(
            titles(&fetched(&mut suggester, input)).contains(&"duckdb_tables"),
            "{:?}",
            fetched(&mut suggester, input)
        );
    }

    #[test]
    fn applying_replaces_the_word_before_the_cursor() {
        assert_eq!(
            applied(&SqlSuggestion::new("price", 4, " "), "1 < pr"),
            "1 < price "
        );
        assert_eq!(
            applied(&SqlSuggestion::new("\"Area Size\"", 0, " "), "\"ar"),
            "\"Area Size\" "
        );
        assert_eq!(applied(&SqlSuggestion::new("upper", 0, ""), "up"), "upper");
    }

    #[test]
    fn applying_keeps_the_text_after_the_cursor() {
        let mut input = Input::default().with_value("pr > 5".to_owned());
        for _ in 0..4 {
            input.goto_prev();
        }
        SqlSuggestion::new("price", 0, " ").apply_to(&mut input);
        assert_eq!(input.value(), "price > 5");
    }

    #[test]
    fn names_are_quoted_when_needed() {
        assert_eq!(identifier("price"), "price");
        assert_eq!(identifier("Area Size"), "\"Area Size\"");
        assert_eq!(identifier("2024"), "\"2024\"");
        assert_eq!(identifier("say \"hi\""), "\"say \"\"hi\"\"\"");
    }
}
