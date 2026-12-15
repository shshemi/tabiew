use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::ops::Range;

use anyhow::anyhow;

use crate::{
    AppResult,
    sql::{
        Query,
        ops::{
            Next, Receiver,
            fetchers::{
                table_info::{self, TableInfo},
                table_slice::{self, TableSlice},
            },
        },
    },
    tui::misc::fragmented_table::FragmentedTable,
};

type Position = (usize, usize);

#[derive(Debug)]
pub struct Table {
    query: Query,
    info: TableInfoState,
    data: FragmentedTable,
    fetching: HashSet<Position>,
    fetchers: ReceiversQueue<HashSet<Position>, TableSlice>,
}

impl Table {
    pub fn new(query: Query) -> Self {
        let info = TableInfoState::new(query.clone());
        Self {
            query,
            info,
            data: FragmentedTable::new(),
            fetching: HashSet::new(),
            fetchers: ReceiversQueue::new(),
        }
    }

    pub fn reader(&mut self) -> Reader<'_> {
        Reader {
            table: self,
            missing: RefCell::new(HashSet::new()),
        }
    }

    pub fn query(&self) -> &Query {
        &self.query
    }

    pub fn info(&mut self) -> Option<Fetch<&TableInfo>> {
        self.info.info()
    }

    pub fn update(&mut self) -> AppResult<()> {
        self.update_info();
        self.update_table()
    }

    fn update_info(&mut self) {
        self.info.info();
    }

    fn update_table(&mut self) -> AppResult<()> {
        let mut result = Ok(());
        while let Some((cells, slice)) = self.fetchers.pop() {
            for cell in &cells {
                self.fetching.remove(cell);
            }
            match slice {
                Ok(slice) => self.data.insert(slice),
                Err(err) => result = Err(err),
            }
        }
        result
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetch<T> {
    Value(T),
    Fetching,
}

#[derive(Debug)]
enum TableInfoState {
    Fetching(Receiver<TableInfo>),
    Value(TableInfo),
    Failed,
}

impl TableInfoState {
    fn new(query: Query) -> Self {
        TableInfoState::Fetching(table_info::Fetcher::new(query).run())
    }

    fn info(&mut self) -> Option<Fetch<&TableInfo>> {
        self.poll();
        match &*self {
            TableInfoState::Fetching(_) => Some(Fetch::Fetching),
            TableInfoState::Value(info) => Some(Fetch::Value(info)),
            TableInfoState::Failed => None,
        }
    }

    fn poll(&mut self) {
        let next = match self {
            TableInfoState::Fetching(recv) => recv.recv(),
            TableInfoState::Value(_) | TableInfoState::Failed => return,
        };
        match next {
            Next::Value(Ok(info)) => *self = TableInfoState::Value(info),
            Next::Value(Err(_)) | Next::Done => *self = TableInfoState::Failed,
            Next::Empty => {}
        }
    }
}

#[derive(Debug)]
struct ReceiversQueue<K, T> {
    queue: VecDeque<(K, Receiver<T>)>,
}

impl<K, T> ReceiversQueue<K, T> {
    fn new() -> Self {
        Self {
            queue: VecDeque::new(),
        }
    }

    fn push(&mut self, key: K, recv: Receiver<T>) {
        self.queue.push_back((key, recv));
    }

    fn pop(&mut self) -> Option<(K, AppResult<T>)> {
        let (_, recv) = self.queue.front()?;
        let value = match recv.recv() {
            Next::Value(value) => value,
            Next::Empty => return None,
            Next::Done => Err(anyhow!("sender dropped without sending a value")),
        };
        self.queue.pop_front().map(|(key, _)| (key, value))
    }
}

#[derive(Debug)]
pub struct Reader<'a> {
    table: &'a mut Table,
    missing: RefCell<HashSet<Position>>,
}

impl Reader<'_> {
    pub fn get(&self, row: usize, col: usize) -> Option<Fetch<&str>> {
        let inside = match &self.table.info {
            TableInfoState::Value(info) => {
                let shape = info.shape();
                row < shape.height() && col < shape.width()
            }
            TableInfoState::Fetching(_) | TableInfoState::Failed => true,
        };
        match (inside, self.table.data.get(row, col)) {
            (false, _) => None,
            (true, Some(value)) => Some(Fetch::Value(value)),
            (true, None) => {
                if !self.table.fetching.contains(&(row, col)) {
                    self.missing.borrow_mut().insert((row, col));
                }
                Some(Fetch::Fetching)
            }
        }
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        let missing = self.missing.take();
        if let Some((rows, cols)) = bounds(&missing) {
            let slices = table_slice::Fetcher::new(self.table.query.clone())
                .with_rows(rows)
                .with_columns(cols)
                .run();
            self.table.fetching.extend(missing.iter().copied());
            self.table.fetchers.push(missing, slices);
        }
    }
}

fn bounds(cells: &HashSet<Position>) -> Option<(Range<usize>, Range<usize>)> {
    let first_row = cells.iter().map(|&(row, _)| row).min()?;
    let last_row = cells.iter().map(|&(row, _)| row).max()?;
    let first_col = cells.iter().map(|&(_, col)| col).min()?;
    let last_col = cells.iter().map(|&(_, col)| col).max()?;
    Some((first_row..last_row + 1, first_col..last_col + 1))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{Type, ops::fetchers::table_info::ColumnInfo};

    fn table(sql: &str) -> Table {
        Table::new(Query::new(sql).unwrap())
    }

    fn settle(table: &mut Table) -> AppResult<()> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut result = Ok(());
        while matches!(table.info, TableInfoState::Fetching(_)) || !table.fetchers.queue.is_empty()
        {
            assert!(Instant::now() < deadline, "timed out waiting for fetchers");
            std::thread::sleep(Duration::from_millis(5));
            if let Err(err) = table.update() {
                result = Err(err);
            }
        }
        result
    }

    #[test]
    fn empty_receivers_queue_pops_nothing() {
        let mut queue = ReceiversQueue::<(), TableSlice>::new();
        assert!(queue.pop().is_none());
    }

    #[test]
    fn receivers_queue_pops_in_push_order() {
        let mut queue = ReceiversQueue::new();
        queue.push(
            "first",
            table_slice::Fetcher::new(Query::new("SELECT 1 AS a").unwrap()).run(),
        );
        queue.push(
            "second",
            table_slice::Fetcher::new(Query::new("SELECT 2 AS a").unwrap()).run(),
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut popped = Vec::new();
        while popped.len() < 2 {
            assert!(Instant::now() < deadline, "timed out waiting for receivers");
            match queue.pop() {
                Some((key, slice)) => {
                    popped.push((key, slice.unwrap().get(0, 0).map(str::to_owned)))
                }
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        assert_eq!(
            popped,
            vec![
                ("first", Some("1".to_owned())),
                ("second", Some("2".to_owned()))
            ]
        );
        assert!(queue.pop().is_none());
    }

    fn info(height: usize, columns: &[(&str, Type, u16)]) -> TableInfo {
        TableInfo::new(
            height,
            columns
                .iter()
                .map(|(name, dtype, width)| {
                    ColumnInfo::new((*name).to_owned(), dtype.clone(), *width)
                })
                .collect(),
        )
    }

    #[test]
    fn table_info_state_fetches_the_info() {
        let mut state = TableInfoState::new(Query::new("SELECT 1 AS a, 'xyz' AS b").unwrap());
        let deadline = Instant::now() + Duration::from_secs(30);
        while state.info() == Some(Fetch::Fetching) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the table info"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            state.info(),
            Some(Fetch::Value(&info(
                1,
                &[("a", Type::Int, 1), ("b", Type::Text, 3)]
            )))
        );
        assert!(matches!(state, TableInfoState::Value(_)));
    }

    #[test]
    fn table_info_is_fetched_on_new() {
        let mut table = table("SELECT 1 AS a, 'xyz' AS b");
        assert!(matches!(table.info, TableInfoState::Fetching(_)));
        settle(&mut table).unwrap();
        assert_eq!(
            table.info(),
            Some(Fetch::Value(&info(
                1,
                &[("a", Type::Int, 1), ("b", Type::Text, 3)]
            )))
        );
    }

    #[test]
    fn failed_table_info_stays_failed() {
        let mut table = table("SELECT * FROM read_csv('/nonexistent/tabiew/missing.csv')");
        settle(&mut table).unwrap();
        assert!(matches!(table.info, TableInfoState::Failed));
        assert_eq!(table.info(), None);
        assert!(table.update().is_ok());
        assert_eq!(table.info(), None);
    }

    #[test]
    fn reader_without_reads_fetches_nothing() {
        let mut table = table("SELECT 1 AS a");
        drop(table.reader());
        assert!(table.fetchers.queue.is_empty());
    }

    #[test]
    fn first_read_is_fetching() {
        let mut table = table("SELECT 1 AS a");
        let reader = table.reader();
        assert_eq!(reader.get(0, 0), Some(Fetch::Fetching));
        drop(reader);
        assert_eq!(table.fetchers.queue.len(), 1);
        assert!(table.fetching.contains(&(0, 0)));
    }

    #[test]
    fn values_are_available_after_update() {
        let mut table = table("SELECT 1 AS a, 'x' AS b");
        let reader = table.reader();
        reader.get(0, 0);
        reader.get(0, 1);
        drop(reader);
        settle(&mut table).unwrap();
        let reader = table.reader();
        assert_eq!(reader.get(0, 0), Some(Fetch::Value("1")));
        assert_eq!(reader.get(0, 1), Some(Fetch::Value("x")));
    }

    #[test]
    fn values_can_be_held_while_reading() {
        let mut table = table("SELECT 1 AS a, 'x' AS b");
        let reader = table.reader();
        reader.get(0, 0);
        reader.get(0, 1);
        drop(reader);
        settle(&mut table).unwrap();
        let reader = table.reader();
        let first = reader.get(0, 0);
        let second = reader.get(0, 1);
        assert_eq!(first, Some(Fetch::Value("1")));
        assert_eq!(second, Some(Fetch::Value("x")));
    }

    #[test]
    fn cells_outside_the_shape_are_none() {
        let mut table = table("SELECT 1 AS a");
        settle(&mut table).unwrap();
        let reader = table.reader();
        assert_eq!(reader.get(1, 0), None);
        assert_eq!(reader.get(0, 1), None);
        drop(reader);
        assert!(table.fetchers.queue.is_empty());
    }

    #[test]
    fn requested_cells_are_not_requested_twice() {
        let mut table = table("SELECT 1 AS a");
        table.reader().get(0, 0);
        let reader = table.reader();
        assert_eq!(reader.get(0, 0), Some(Fetch::Fetching));
        drop(reader);
        assert_eq!(table.fetchers.queue.len(), 1);
    }

    #[test]
    fn missing_cells_share_one_fetcher() {
        let mut table = table("SELECT range AS a, range * 10 AS b FROM range(5)");
        settle(&mut table).unwrap();
        let reader = table.reader();
        reader.get(1, 0);
        reader.get(3, 1);
        drop(reader);
        assert_eq!(table.fetchers.queue.len(), 1);
        settle(&mut table).unwrap();
        let reader = table.reader();
        assert_eq!(reader.get(1, 0), Some(Fetch::Value("1")));
        assert_eq!(reader.get(3, 1), Some(Fetch::Value("30")));
        assert_eq!(reader.get(0, 0), Some(Fetch::Fetching));
    }

    #[test]
    fn queued_fetchers_are_drained_in_order() {
        let mut table = table("SELECT range AS a FROM range(10)");
        table.reader().get(1, 0);
        table.reader().get(7, 0);
        assert_eq!(table.fetchers.queue.len(), 2);
        settle(&mut table).unwrap();
        let reader = table.reader();
        assert_eq!(reader.get(1, 0), Some(Fetch::Value("1")));
        assert_eq!(reader.get(7, 0), Some(Fetch::Value("7")));
    }

    #[test]
    fn rows_are_fetched_at_their_position() {
        let mut table = table("SELECT range AS a FROM range(100)");
        settle(&mut table).unwrap();
        table.reader().get(50, 0);
        settle(&mut table).unwrap();
        let reader = table.reader();
        assert_eq!(reader.get(50, 0), Some(Fetch::Value("50")));
        assert_eq!(reader.get(0, 0), Some(Fetch::Fetching));
    }

    #[test]
    fn fetched_cells_are_released() {
        let mut table = table("SELECT 1 AS a");
        table.reader().get(0, 0);
        settle(&mut table).unwrap();
        assert!(table.fetching.is_empty());
        assert!(table.fetchers.queue.is_empty());
    }

    #[test]
    fn failed_fetch_is_reported_and_released() {
        let mut table = table("SELECT error('boom') AS a");
        table.reader().get(0, 0);
        let err = settle(&mut table).unwrap_err();
        assert!(err.to_string().contains("boom"), "{err}");
        assert!(table.fetching.is_empty());
    }
}
