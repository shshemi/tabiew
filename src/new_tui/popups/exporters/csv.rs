use std::path::Path;

use crate::{
    AppResult,
    handler::message::Message,
    new_tui::{
        component::Component,
        icons,
        popups::{
            exporters::{Options, State},
            pickers::text_picker::TextPicker,
            wizard::Wizard,
        },
    },
    sql::{
        Query,
        ops::{Receiver, exporters},
    },
};

pub type CsvExporter = Wizard<State<Csv>>;

#[derive(Debug)]
pub struct Csv {
    separator: char,
    quote: char,
    question: Question,
}

#[derive(Debug)]
enum Question {
    Separator(TextPicker),
    Quote(TextPicker),
    Nothing,
}

impl Default for Csv {
    fn default() -> Self {
        Self {
            separator: ',',
            quote: '"',
            question: Question::Separator(
                TextPicker::default()
                    .with_title(icons::SEPARATOR.title("Separator"))
                    .with_max_len(1)
                    .with_value(",".to_owned()),
            ),
        }
    }
}

impl Options for Csv {
    const NAME: &'static str = "CSV";
    const CLIPBOARD: bool = true;

    fn ready(&mut self) -> AppResult<bool> {
        match self.question {
            Question::Nothing => Ok(true),
            Question::Separator(_) | Question::Quote(_) => Ok(false),
        }
    }

    fn export(&mut self, query: Query, path: &Path) -> AppResult<Receiver<()>> {
        Ok(exporters::Csv::new()
            .with_delim(self.separator)
            .with_quote(self.quote)
            .with_header(true)
            .run(query, path))
    }

    fn answer(&mut self) {
        match &self.question {
            Question::Separator(picker) => match picker.value().chars().next() {
                Some(separator) => {
                    self.separator = separator;
                    self.question = Question::Quote(
                        TextPicker::default()
                            .with_title(icons::QUOTE.title("Quote"))
                            .with_max_len(1)
                            .with_value(self.quote.to_string()),
                    );
                }
                None => Message::AppShowToast("Invalid separator".to_owned()).enqueue(),
            },
            Question::Quote(picker) => match picker.value().chars().next() {
                Some(quote) => {
                    self.quote = quote;
                    self.question = Question::Nothing;
                }
                None => Message::AppShowToast("Invalid quote char".to_owned()).enqueue(),
            },
            Question::Nothing => {}
        }
    }

    fn responder(&mut self) -> Option<&mut dyn Component> {
        match &mut self.question {
            Question::Separator(picker) | Question::Quote(picker) => Some(picker),
            Question::Nothing => None,
        }
    }
}
