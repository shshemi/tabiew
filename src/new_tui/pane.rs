use crate::new_tui::icons;

#[derive(Debug, Clone)]
pub enum TableDescription {
    Table(String),
    Query(String),
    Filter(String),
    Order(String),
    Select(String),
    Cast(String),
    Search(String),
    FuzzySearch(String),
}

impl TableDescription {
    pub fn variant(&self) -> &'static str {
        match self {
            TableDescription::Table(_) => "Table",
            TableDescription::Query(_) => "Query",
            TableDescription::Filter(_) => "Filter",
            TableDescription::Order(_) => "Order",
            TableDescription::Select(_) => "Select",
            TableDescription::Cast(_) => "Cast",
            TableDescription::Search(_) => "Search",
            TableDescription::FuzzySearch(_) => "Fuzzy Search",
        }
    }

    pub fn icon(&self) -> icons::Icon {
        match self {
            TableDescription::Table(_) => icons::TABLE,
            TableDescription::Query(_) => icons::DATABASE,
            TableDescription::Filter(_) => icons::FILTER,
            TableDescription::Order(_) => icons::SORT,
            TableDescription::Select(_) => icons::COLUMN,
            TableDescription::Cast(_) => icons::CAST,
            TableDescription::Search(_) => icons::SEARCH,
            TableDescription::FuzzySearch(_) => icons::FUZZY_SEARCH,
        }
    }

    pub fn description(&self) -> &str {
        match self {
            TableDescription::Table(desc)
            | TableDescription::Query(desc)
            | TableDescription::Filter(desc)
            | TableDescription::Order(desc)
            | TableDescription::Select(desc)
            | TableDescription::Cast(desc)
            | TableDescription::Search(desc)
            | TableDescription::FuzzySearch(desc) => desc,
        }
    }
}
