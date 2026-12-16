use serde::{Deserialize, Serialize};

use crate::{
    AppResult, new_tui,
    sql::{Query, ops::fetchers::table_slice},
};

#[derive(Debug, Serialize, Deserialize)]
pub struct Tabs {
    tabs: Vec<Pane>,
    selected: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Pane {
    table_stack: Vec<Table>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Table {
    schema: Vec<Field>,
    offset: usize,
    rendered_rows: usize,
    description: Description,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Field {
    name: String,
    dtype: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Description {
    key: String,
    val: String,
}

impl From<&new_tui::tabs::Tabs> for Tabs {
    fn from(value: &new_tui::tabs::Tabs) -> Self {
        Self {
            tabs: value.iter().map(Pane::from).collect(),
            selected: value.idx(),
        }
    }
}

impl From<&new_tui::pane::Pane> for Pane {
    fn from(value: &new_tui::pane::Pane) -> Self {
        Self {
            table_stack: value
                .iter_tables()
                .zip(value.iter_descriptions())
                .map(|(table, description)| Table::new(table, description))
                .collect(),
        }
    }
}

impl Table {
    fn new(table: &new_tui::table::Table, description: &new_tui::pane::TableDescription) -> Self {
        Self {
            schema: fields(table.query()).unwrap_or_default(),
            offset: table.offset(),
            rendered_rows: table.rendered_rows(),
            description: description.into(),
        }
    }
}

impl From<&new_tui::pane::TableDescription> for Description {
    fn from(value: &new_tui::pane::TableDescription) -> Self {
        Self {
            key: value.variant().to_owned(),
            val: value.description().to_owned(),
        }
    }
}

fn fields(query: &Query) -> AppResult<Vec<Field>> {
    let described = Query::new(&format!(
        "SELECT column_name, column_type FROM (DESCRIBE ({}))",
        query.as_str()
    ))?;
    let slice = table_slice::Fetcher::new(described).run().recv_blocking()?;
    Ok((0..)
        .map_while(|row| {
            Some(Field {
                name: slice.get(row, 0)?.to_owned(),
                dtype: slice.get(row, 1)?.to_owned(),
            })
        })
        .collect())
}
