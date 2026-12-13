use std::collections::HashMap;

use crate::sql::ops::fetchers::table_slice::TableSlice;

#[derive(Debug, Default)]
pub struct FragmentedTable {
    index: HashMap<(usize, usize), usize>,
    pool: Vec<TableSlice>,
}

impl FragmentedTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, row: usize, col: usize) -> Option<&str> {
        self.index
            .get(&(row, col))
            .and_then(|&slice| self.pool.get(slice))
            .and_then(|slice| slice.get(row, col))
    }

    pub fn insert(&mut self, slice: TableSlice) {
        let idx = self.pool.len();
        for position in slice.positions() {
            self.index.insert(position, idx);
        }
        self.pool.push(slice);
    }

    pub fn materialize(mut self) -> Self {
        let merged = self
            .pool
            .drain(..)
            .reduce(|mut a, b| {
                a.merge(b);
                a
            })
            .unwrap_or_default();
        for slice in self.index.values_mut() {
            *slice = 0;
        }
        self.pool.push(merged);
        self
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use super::*;
    use crate::sql::{Query, ops::fetchers::table_slice::Fetcher};

    fn slice(sql: &str) -> TableSlice {
        Fetcher::new(Query::new(sql).unwrap())
            .run()
            .recv_blocking()
            .unwrap()
    }

    fn columns(sql: &str, columns: Range<usize>) -> TableSlice {
        Fetcher::new(Query::new(sql).unwrap())
            .with_columns(columns)
            .run()
            .recv_blocking()
            .unwrap()
    }

    #[test]
    fn empty_table_has_no_values() {
        let table = FragmentedTable::new();
        assert_eq!(table.get(0, 0), None);
    }

    #[test]
    fn values_are_found_through_the_index() {
        let mut table = FragmentedTable::new();
        table.insert(slice("SELECT 1 AS a, 'x' AS b"));
        assert_eq!(table.get(0, 0), Some("1"));
        assert_eq!(table.get(0, 1), Some("x"));
        assert_eq!(table.get(1, 0), None);
        assert_eq!(table.get(0, 2), None);
    }

    #[test]
    fn each_cell_points_to_its_slice() {
        let mut table = FragmentedTable::new();
        table.insert(columns("SELECT 1 AS a, 2 AS b", 0..1));
        table.insert(columns("SELECT 3 AS a, 4 AS b", 1..2));
        assert_eq!(table.pool.len(), 2);
        assert_eq!(table.index.get(&(0, 0)), Some(&0));
        assert_eq!(table.index.get(&(0, 1)), Some(&1));
        assert_eq!(table.get(0, 0), Some("1"));
        assert_eq!(table.get(0, 1), Some("4"));
    }

    #[test]
    fn newer_slices_win() {
        let mut table = FragmentedTable::new();
        table.insert(slice("SELECT 1 AS a, 2 AS b"));
        table.insert(columns("SELECT 3 AS a, 4 AS b", 1..2));
        assert_eq!(table.get(0, 0), Some("1"));
        assert_eq!(table.get(0, 1), Some("4"));
    }

    #[test]
    fn materialize_leaves_a_single_slice() {
        let mut table = FragmentedTable::new();
        table.insert(slice("SELECT range AS a, range * 10 AS b FROM range(3)"));
        table.insert(columns("SELECT 7 AS a, 8 AS b", 1..2));
        let table = table.materialize();
        assert_eq!(table.pool.len(), 1);
        assert!(table.index.values().all(|&slice| slice == 0));
        assert_eq!(table.get(0, 0), Some("0"));
        assert_eq!(table.get(0, 1), Some("8"));
        assert_eq!(table.get(2, 0), Some("2"));
        assert_eq!(table.get(2, 1), Some("20"));
        assert_eq!(table.get(3, 0), None);
    }

    #[test]
    fn materialize_empty_table() {
        let table = FragmentedTable::new().materialize();
        assert_eq!(table.pool.len(), 1);
        assert_eq!(table.get(0, 0), None);
    }

    #[test]
    fn materialized_table_accepts_new_slices() {
        let mut table = FragmentedTable::new();
        table.insert(slice("SELECT 1 AS a, 2 AS b"));
        let mut table = table.materialize();
        table.insert(columns("SELECT 3 AS a, 4 AS b", 0..1));
        assert_eq!(table.pool.len(), 2);
        assert_eq!(table.get(0, 0), Some("3"));
        assert_eq!(table.get(0, 1), Some("2"));
    }
}
