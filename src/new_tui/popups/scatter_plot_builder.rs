use crate::{
    handler::message::Message,
    new_tui::{
        component::Component,
        icons,
        popups::{
            pickers::search_picker::SearchPicker,
            wizard::{Wizard, WizardStep},
        },
    },
    sql::Type,
};

pub type ScatterPlotBuilder = Wizard<State>;

#[derive(Debug)]
pub struct State {
    columns: Vec<(String, Type)>,
    step: Step,
}

#[derive(Debug)]
enum Step {
    PickX(SearchPicker<String>),
    PickY(String, SearchPicker<String>),
    PickColorBy(String, String, SearchPicker<String>),
}

impl State {
    pub fn new(columns: Vec<(String, Type)>) -> Self {
        let names = names(&columns, Type::is_numeric);
        Self {
            columns,
            step: Step::PickX(SearchPicker::new(names).with_title(icons::WIDTH.title("Axis X"))),
        }
    }
}

impl WizardStep for State {
    fn next(mut self) -> Self {
        match &self.step {
            Step::PickX(picker) => {
                if let Some(x) = picker.selected_item() {
                    let names = names(&self.columns, Type::is_numeric)
                        .into_iter()
                        .filter(|name| name != x)
                        .collect();
                    self.step = Step::PickY(
                        x.to_owned(),
                        SearchPicker::new(names).with_title(icons::HEIGHT.title("Axis Y")),
                    );
                }
            }
            Step::PickY(x, picker) => {
                if let Some(y) = picker.selected_item() {
                    let names = std::iter::once("None".to_owned())
                        .chain(names(&self.columns, is_category))
                        .collect();
                    self.step = Step::PickColorBy(
                        x.to_owned(),
                        y.to_owned(),
                        SearchPicker::new(names).with_title(icons::PALETTE.title("Color By")),
                    );
                }
            }
            Step::PickColorBy(x, y, picker) => {
                if let Some(group) = picker.selected_item() {
                    let group = (picker.selected() != Some(0)).then(|| group.to_owned());
                    Message::PaneShowScatterPlot(x.to_owned(), y.to_owned(), group).enqueue();
                }
            }
        }
        self
    }

    fn responder(&mut self) -> &mut dyn Component {
        match &mut self.step {
            Step::PickX(picker) => picker,
            Step::PickY(_, picker) => picker,
            Step::PickColorBy(_, _, picker) => picker,
        }
    }
}

fn names(columns: &[(String, Type)], keep: impl Fn(&Type) -> bool) -> Vec<String> {
    columns
        .iter()
        .filter(|(_, dtype)| keep(dtype))
        .map(|(name, _)| name.to_owned())
        .collect()
}

fn is_category(dtype: &Type) -> bool {
    dtype.is_integer() || matches!(dtype, Type::Text | Type::Enum | Type::Boolean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_step_offers_the_fitting_columns() {
        let state = State::new(vec![
            ("x".to_owned(), Type::Double),
            ("y".to_owned(), Type::Int),
            ("color".to_owned(), Type::Text),
            ("when".to_owned(), Type::Date32),
        ]);
        assert!(matches!(&state.step, Step::PickX(picker) if picker.items() == ["x", "y"]));
        let state = state.next();
        assert!(matches!(
            &state.step,
            Step::PickY(x, picker) if x == "x" && picker.items() == ["y"]
        ));
        let state = state.next();
        assert!(matches!(
            &state.step,
            Step::PickColorBy(x, y, picker)
                if x == "x" && y == "y" && picker.items() == ["None", "y", "color"]
        ));
    }
}
