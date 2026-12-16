use anyhow::bail;
use itertools::Itertools;
use strum::IntoEnumIterator;
use strum_macros::{Display, EnumIter, IntoStaticStr};

use crate::{
    AppResult,
    handler::message::Message,
    new_tui::{
        component::Component,
        icons,
        pane::TableDescription,
        popups::{
            pickers::search_picker::SearchPicker,
            wizard::{Wizard, WizardStep},
        },
    },
    sql::{Query, Type, queries::CastColumn},
};

pub type ColumnCaster = Wizard<State>;

#[derive(Debug)]
pub struct State {
    query: Query,
    columns: Vec<(String, Type)>,
    step: Step,
}

#[derive(Debug)]
enum Step {
    PickColumn(SearchPicker<String>),
    PickType(usize, SearchPicker<TargetType>),
}

impl State {
    pub fn new(query: Query, columns: Vec<(String, Type)>) -> Self {
        let names = columns
            .iter()
            .map(|(name, _)| name.to_owned())
            .collect_vec();
        Self {
            query,
            columns,
            step: Step::PickColumn(
                SearchPicker::new(names).with_title(icons::COLUMN.title("Column")),
            ),
        }
    }

    fn cast(&self, column: usize, target: TargetType) -> AppResult<Query> {
        let (name, dtype) = &self.columns[column];
        if TargetType::from_type(dtype) == Some(target) {
            bail!("Column '{name}' is already {target}")
        }
        CastColumn::new(name, target.into_type()).build(&self.query)
    }
}

impl WizardStep for State {
    fn next(mut self) -> Self {
        match &self.step {
            Step::PickColumn(picker) => {
                if let Some(column) = picker.selected() {
                    self.step = Step::PickType(
                        column,
                        SearchPicker::new(TargetType::iter().collect())
                            .with_title(icons::CAST.title("Type")),
                    );
                }
            }
            Step::PickType(column, picker) => {
                if let Some(target) = picker.selected_item() {
                    let name = &self.columns[*column].0;
                    Message::PaneDismissModal.enqueue();
                    match self.cast(*column, *target) {
                        Ok(query) => {
                            Message::PanePushQuery(
                                query,
                                TableDescription::Cast(format!("'{name}' as {target}")),
                            )
                            .enqueue();
                            Message::AppShowToast(format!(
                                "Column '{name}' was cast to '{target}'"
                            ))
                            .enqueue();
                        }
                        Err(err) => Message::AppShowError(err.to_string()).enqueue(),
                    }
                }
            }
        }
        self
    }

    fn responder(&mut self) -> &mut dyn Component {
        match &mut self.step {
            Step::PickColumn(picker) => picker,
            Step::PickType(_, picker) => picker,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Copy, IntoStaticStr, EnumIter, Display)]
pub enum TargetType {
    Boolean,
    Date,
    Datetime,
    Float,
    Int,
    String,
}

impl TargetType {
    fn into_type(self) -> Type {
        match self {
            TargetType::Boolean => Type::Boolean,
            TargetType::Date => Type::Date32,
            TargetType::Datetime => Type::Timestamp,
            TargetType::Float => Type::Double,
            TargetType::Int => Type::BigInt,
            TargetType::String => Type::Text,
        }
    }

    fn from_type(dtype: &Type) -> Option<Self> {
        match dtype {
            Type::Boolean => Some(TargetType::Boolean),
            Type::TinyInt
            | Type::SmallInt
            | Type::Int
            | Type::BigInt
            | Type::HugeInt
            | Type::UTinyInt
            | Type::USmallInt
            | Type::UInt
            | Type::UBigInt
            | Type::UHugeInt => Some(TargetType::Int),
            Type::Float | Type::Double => Some(TargetType::Float),
            Type::Text => Some(TargetType::String),
            Type::Date32 => Some(TargetType::Date),
            Type::Timestamp => Some(TargetType::Datetime),
            Type::Null
            | Type::Decimal
            | Type::Blob
            | Type::Geometry
            | Type::Time64
            | Type::Interval
            | Type::List(_)
            | Type::Enum
            | Type::Struct(_)
            | Type::Map(..)
            | Type::Array(..)
            | Type::Union
            | Type::Variant
            | Type::Any => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State::new(
            Query::new("SELECT 1 AS a, '2' AS b").unwrap(),
            vec![("a".to_owned(), Type::Int), ("b".to_owned(), Type::Text)],
        )
    }

    #[test]
    fn every_target_builds_a_query() {
        let state = state();
        for target in TargetType::iter() {
            let column = if target == TargetType::Int { 1 } else { 0 };
            let query = state.cast(column, target).unwrap();
            assert!(query.as_str().contains("TRY_CAST"), "{}", query.as_str());
        }
    }

    #[test]
    fn casting_to_the_same_type_is_rejected() {
        let err = state().cast(0, TargetType::Int).unwrap_err();
        assert_eq!(err.to_string(), "Column 'a' is already Int");
        assert!(state().cast(1, TargetType::String).is_err());
    }

    #[test]
    fn column_is_picked_before_the_type() {
        let mut state = state();
        match &mut state.step {
            Step::PickColumn(picker) => picker.select(1),
            Step::PickType(..) => panic!("the type is picked second"),
        }
        assert!(matches!(state.next().step, Step::PickType(1, _)));
    }
}
