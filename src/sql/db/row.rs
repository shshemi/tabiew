use duckdb::{RowIndex, arrow::datatypes::DataType};

use crate::{AppResult, sql::db::ValueRef};

pub struct Row<'a, 'stmt> {
    pub(super) row: &'a duckdb::Row<'stmt>,
}

impl<'a, 'stmt> Row<'a, 'stmt> {
    pub fn get_ref<I: RowIndex>(&self, idx: I) -> AppResult<ValueRef<'_>> {
        let stmt = self.row.as_ref();
        let idx = idx.idx(stmt)?;
        match stmt.column_type(idx) {
            DataType::Null => Ok(ValueRef::Null),
            _ => Ok(self.row.get_ref(idx)?.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::sql::db::{DatabaseConfig, ValueRef};

    #[test]
    fn untyped_nulls_are_null() {
        let db = DatabaseConfig::default().open_in_memory().unwrap();
        let mut stmt = db.prepare("SELECT NULL AS a, 1 AS b").unwrap();
        let mut rows = stmt.query([]).unwrap();
        let row = rows.next().unwrap().unwrap();
        assert!(matches!(row.get_ref(0), Ok(ValueRef::Null)));
        assert!(matches!(row.get_ref("a"), Ok(ValueRef::Null)));
        assert!(matches!(row.get_ref(1), Ok(ValueRef::Int(1))));
        assert!(row.get_ref(2).is_err());
        assert!(row.get_ref("missing").is_err());
    }
}
