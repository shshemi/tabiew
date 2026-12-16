use crate::{
    AppResult,
    handler::message::Message,
    new_tui::{
        component::Component,
        icons,
        popups::{
            importers::{Import, Options, State},
            pickers::{text_picker::TextPicker, yes_no_picker::YesNoPicker},
            wizard::Wizard,
        },
    },
    sql::ops::importers,
};

pub type CsvImporter = Wizard<State<Csv>>;

#[derive(Debug)]
pub struct Csv {
    header: bool,
    separator: char,
    quote: char,
    question: Question,
}

#[derive(Debug)]
enum Question {
    Header(YesNoPicker),
    Separator(TextPicker),
    Quote(TextPicker),
    Nothing,
}

impl Default for Csv {
    fn default() -> Self {
        Self {
            header: true,
            separator: ',',
            quote: '"',
            question: Question::Header(
                YesNoPicker::default().with_title(icons::HEADER.title("Has Header")),
            ),
        }
    }
}

impl Options for Csv {
    fn import(&mut self) -> AppResult<Option<Import>> {
        let importer = importers::Csv::new()
            .with_header(self.header)
            .with_delim(self.separator)
            .with_quote(self.quote);
        match self.question {
            Question::Nothing => Ok(Some(Import::new(move |path| importer.run(path)))),
            Question::Header(_) | Question::Separator(_) | Question::Quote(_) => Ok(None),
        }
    }

    fn answer(&mut self) {
        match &self.question {
            Question::Header(picker) => {
                self.header = picker.value().unwrap_or(true);
                self.question = Question::Separator(
                    TextPicker::default()
                        .with_title(icons::SEPARATOR.title("Separator"))
                        .with_max_len(1)
                        .with_value(self.separator.to_string()),
                );
            }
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
            Question::Header(picker) => Some(picker),
            Question::Separator(picker) | Question::Quote(picker) => Some(picker),
            Question::Nothing => None,
        }
    }
}
