use itertools::Itertools;

use crate::{
    handler::message::Message,
    new_tui::{
        component::Component,
        icons,
        popups::{
            pickers::{search_picker::SearchPicker, text_picker::TextPicker},
            wizard::{Wizard, WizardStep},
        },
        widgets::input::InputType,
    },
    sql::Type,
};

const DEFAULT_BUCKET_COUNT: &str = "24";

pub type HistogramBuilder = Wizard<State>;

#[derive(Debug)]
pub struct State {
    columns: Vec<(String, Type)>,
    step: Step,
}

#[derive(Debug)]
enum Step {
    PickColumn(SearchPicker<String>),
    PickBucketCount(String, TextPicker),
}

impl State {
    pub fn new(columns: Vec<(String, Type)>) -> Self {
        let columns = columns
            .into_iter()
            .filter(|(_, dtype)| dtype.is_numeric() || is_category(dtype))
            .collect_vec();
        let names = columns.iter().map(|(name, _)| name.to_owned()).collect();
        Self {
            columns,
            step: Step::PickColumn(
                SearchPicker::new(names).with_title(icons::COLUMN.title("Column")),
            ),
        }
    }
}

impl WizardStep for State {
    fn next(mut self) -> Self {
        match &self.step {
            Step::PickColumn(picker) => {
                if let Some((name, dtype)) = picker.selected().and_then(|idx| self.columns.get(idx))
                {
                    if dtype.is_numeric() {
                        self.step = Step::PickBucketCount(
                            name.to_owned(),
                            TextPicker::default()
                                .with_title(icons::CHART.title("Buckets"))
                                .with_input_type(InputType::Numeric)
                                .with_value(DEFAULT_BUCKET_COUNT.to_owned()),
                        );
                    } else {
                        Message::PaneShowHistogram(name.to_owned(), 0).enqueue();
                    }
                }
            }
            Step::PickBucketCount(column, picker) => {
                let buckets = picker.value().parse().unwrap_or(0);
                if (2..=100).contains(&buckets) {
                    Message::PaneShowHistogram(column.to_owned(), buckets).enqueue();
                } else {
                    Message::AppShowToast("Bucket count must be between 2 and 100".to_owned())
                        .enqueue();
                }
            }
        }
        self
    }

    fn responder(&mut self) -> &mut dyn Component {
        match &mut self.step {
            Step::PickColumn(picker) => picker,
            Step::PickBucketCount(_, picker) => picker,
        }
    }
}

fn is_category(dtype: &Type) -> bool {
    matches!(dtype, Type::Text | Type::Enum | Type::Boolean)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State::new(vec![
            ("when".to_owned(), Type::Date32),
            ("price".to_owned(), Type::Double),
            ("name".to_owned(), Type::Text),
        ])
    }

    #[test]
    fn only_plottable_columns_are_offered() {
        match state().step {
            Step::PickColumn(picker) => assert_eq!(picker.items(), ["price", "name"]),
            Step::PickBucketCount(..) => panic!("the column is picked first"),
        }
    }

    #[test]
    fn only_numbers_need_a_bucket_count() {
        assert!(matches!(
            state().next().step,
            Step::PickBucketCount(column, _) if column == "price"
        ));
        let mut state = state();
        match &mut state.step {
            Step::PickColumn(picker) => picker.select(1),
            Step::PickBucketCount(..) => panic!("the column is picked first"),
        }
        assert!(matches!(state.next().step, Step::PickColumn(_)));
    }
}
