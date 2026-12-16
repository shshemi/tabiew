use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::sql::{
    Value,
    ops::fetchers::{
        db_schema::{Column, Table},
        summary::{ColumnSummary, Summary},
    },
};

#[derive(Debug, Serialize, Deserialize)]
pub struct Schema {
    pub schema: IndexMap<String, TableInfo>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TableInfo {
    pub height: Option<u64>,
    pub width: usize,
    pub schema: IndexMap<String, FieldInfo>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FieldInfo {
    pub dtype: String,
    pub null_percentage: Option<f64>,
    pub min: Option<String>,
    pub max: Option<String>,
}

impl From<&Summary> for TableInfo {
    fn from(value: &Summary) -> Self {
        Self {
            height: value.get(0).map(ColumnSummary::count),
            width: value.len(),
            schema: value
                .iter()
                .map(|column| (column.name().to_owned(), column.into()))
                .collect(),
        }
    }
}

impl From<&ColumnSummary> for FieldInfo {
    fn from(value: &ColumnSummary) -> Self {
        Self {
            dtype: value.dtype().to_owned(),
            null_percentage: value.null_percentage().to_string().parse().ok(),
            min: text(value.min()),
            max: text(value.max()),
        }
    }
}

impl From<&Table> for TableInfo {
    fn from(value: &Table) -> Self {
        Self {
            height: None,
            width: value.columns().len(),
            schema: value
                .columns()
                .iter()
                .map(|column| (column.name().to_owned(), column.into()))
                .collect(),
        }
    }
}

impl From<&Column> for FieldInfo {
    fn from(value: &Column) -> Self {
        Self {
            dtype: value.dtype().to_owned(),
            null_percentage: None,
            min: None,
            max: None,
        }
    }
}

fn text(value: &Value) -> Option<String> {
    (*value != Value::Null).then(|| value.to_string())
}
