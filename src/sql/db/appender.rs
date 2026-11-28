use crate::{AppResult, sql::db::Value};

pub struct Appender<'conn> {
    pub(super) app: duckdb::Appender<'conn>,
}

impl<'conn> Appender<'conn> {
    pub fn append_row(&mut self, row: Vec<Value>) -> AppResult<()> {
        self.app.append_row(duckdb::appender_params_from_iter(
            row.into_iter().map(duckdb::types::Value::from),
        ))?;
        Ok(())
    }

    pub fn flush(&mut self) -> AppResult<()> {
        Ok(self.app.flush()?)
    }
}
