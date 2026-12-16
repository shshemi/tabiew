use crate::{
    AppResult,
    new_tui::{
        component::Component,
        icons,
        popups::{
            importers::{Import, Options, State},
            pickers::{text_picker::TextPicker, yes_no_picker::YesNoPicker},
            wizard::Wizard,
        },
        widgets::input::InputType,
    },
    sql::ops::importers,
};

pub type FwfImporter = Wizard<State<Fwf>>;

#[derive(Debug)]
pub struct Fwf {
    importer: importers::Fwf,
    question: Question,
}

#[derive(Debug)]
enum Question {
    Widths(TextPicker),
    Header(YesNoPicker),
    SeparatorLength(TextPicker),
    FlexibleWidth(YesNoPicker),
    Nothing,
}

impl Default for Fwf {
    fn default() -> Self {
        Self {
            importer: importers::Fwf::new(),
            question: Question::Widths(
                TextPicker::default()
                    .with_input_type(InputType::MultiNumeric)
                    .with_title(icons::WIDTH.title("Widths"))
                    .with_hint("4 8 12 or leave empty to auto detect"),
            ),
        }
    }
}

impl Options for Fwf {
    fn import(&mut self) -> AppResult<Option<Import>> {
        match self.question {
            Question::Nothing => {
                let importer = self.importer.clone();
                Ok(Some(Import::new(move |path| importer.run(path))))
            }
            Question::Widths(_)
            | Question::Header(_)
            | Question::SeparatorLength(_)
            | Question::FlexibleWidth(_) => Ok(None),
        }
    }

    fn answer(&mut self) {
        let importer = self.importer.clone();
        match &self.question {
            Question::Widths(picker) => {
                let widths = picker
                    .value()
                    .split_whitespace()
                    .filter_map(|width| width.parse().ok())
                    .collect::<Vec<_>>();
                if !widths.is_empty() {
                    self.importer = importer.with_widths(widths);
                }
                self.question = Question::Header(
                    YesNoPicker::default().with_title(icons::HEADER.title("Has Header")),
                );
            }
            Question::Header(picker) => {
                self.importer = importer.with_header(picker.value().unwrap_or(true));
                self.question = Question::SeparatorLength(
                    TextPicker::default()
                        .with_input_type(InputType::Numeric)
                        .with_title(icons::SEPARATOR.title("Separator Length"))
                        .with_hint("leave empty to use the default"),
                );
            }
            Question::SeparatorLength(picker) => {
                if let Ok(separator_length) = picker.value().parse() {
                    self.importer = importer.with_separator_length(separator_length);
                }
                self.question = Question::FlexibleWidth(
                    YesNoPicker::default().with_title(icons::EXPAND.title("Flexible Width")),
                );
            }
            Question::FlexibleWidth(picker) => {
                self.importer = importer.with_flexible_width(picker.value().unwrap_or(true));
                self.question = Question::Nothing;
            }
            Question::Nothing => {}
        }
    }

    fn responder(&mut self) -> Option<&mut dyn Component> {
        match &mut self.question {
            Question::Widths(picker) | Question::SeparatorLength(picker) => Some(picker),
            Question::Header(picker) | Question::FlexibleWidth(picker) => Some(picker),
            Question::Nothing => None,
        }
    }
}
