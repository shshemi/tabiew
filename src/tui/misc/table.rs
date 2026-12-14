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
                shape::{self, Shape},
                table_slice::{self, TableSlice},
                widths::{self, Widths},
            },
        },
    },
    tui::misc::fragmented_table::FragmentedTable,
};

type Position = (usize, usize);

#[derive(Debug)]
pub struct Table {
    query: Query,
    shape: ShapeState,
    widths: WidthsState,
    data: FragmentedTable,
    fetching: HashSet<Position>,
    fetchers: ReceiversQueue<HashSet<Position>, TableSlice>,
}

impl Table {
    pub fn new(query: Query) -> Self {
        let shape = ShapeState::new(query.clone());
        let widths = WidthsState::new(query.clone());
        Self {
            query,
            shape,
            widths,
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

    pub fn shape(&mut self) -> Option<Fetch<Shape>> {
        self.shape.shape()
    }

    pub fn widths(&mut self) -> Option<Fetch<&Widths>> {
        self.widths.widths()
    }

    pub fn update(&mut self) -> AppResult<()> {
        self.update_shape();
        self.update_widths();
        self.update_table()
    }

    fn update_shape(&mut self) {
        self.shape.shape();
    }

    fn update_widths(&mut self) {
        self.widths.widths();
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
enum ShapeState {
    Fetching(Receiver<Shape>),
    Value(Shape),
    Failed,
}

impl ShapeState {
    fn new(query: Query) -> Self {
        ShapeState::Fetching(shape::Fetcher::new(query).run())
    }

    fn shape(&mut self) -> Option<Fetch<Shape>> {
        match self {
            ShapeState::Fetching(recv) => match recv.recv() {
                Next::Value(Ok(shape)) => {
                    *self = ShapeState::Value(shape);
                    Some(Fetch::Value(shape))
                }
                Next::Value(Err(_)) | Next::Done => {
                    *self = ShapeState::Failed;
                    None
                }
                Next::Empty => Some(Fetch::Fetching),
            },
            ShapeState::Value(shape) => Some(Fetch::Value(*shape)),
            ShapeState::Failed => None,
        }
    }
}

#[derive(Debug)]
enum WidthsState {
    Fetching(Receiver<Widths>),
    Value(Widths),
    Failed,
}

impl WidthsState {
    fn new(query: Query) -> Self {
        WidthsState::Fetching(widths::Fetcher::new(query).run())
    }

    fn widths(&mut self) -> Option<Fetch<&Widths>> {
        self.poll();
        match &*self {
            WidthsState::Fetching(_) => Some(Fetch::Fetching),
            WidthsState::Value(widths) => Some(Fetch::Value(widths)),
            WidthsState::Failed => None,
        }
    }

    fn poll(&mut self) {
        let next = match self {
            WidthsState::Fetching(recv) => recv.recv(),
            WidthsState::Value(_) | WidthsState::Failed => return,
        };
        match next {
            Next::Value(Ok(widths)) => *self = WidthsState::Value(widths),
            Next::Value(Err(_)) | Next::Done => *self = WidthsState::Failed,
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
        let inside = match &self.table.shape {
            ShapeState::Value(shape) => row < shape.height() && col < shape.width(),
            ShapeState::Fetching(_) | ShapeState::Failed => true,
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

    fn table(sql: &str) -> Table {
        Table::new(Query::new(sql).unwrap())
    }

    fn settle(table: &mut Table) -> AppResult<()> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut result = Ok(());
        while matches!(table.shape, ShapeState::Fetching(_))
            || matches!(table.widths, WidthsState::Fetching(_))
            || !table.fetchers.queue.is_empty()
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

    #[test]
    fn shape_state_fetches_the_shape() {
        let mut state = ShapeState::new(Query::new("SELECT 1 AS a, 2 AS b").unwrap());
        let deadline = Instant::now() + Duration::from_secs(30);
        while state.shape() == Some(Fetch::Fetching) {
            assert!(Instant::now() < deadline, "timed out waiting for the shape");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(state.shape(), Some(Fetch::Value(Shape::new(1, 2))));
        assert!(matches!(state, ShapeState::Value(_)));
    }

    #[test]
    fn shape_is_fetched_on_new() {
        let mut table = table("SELECT 1 AS a, 2 AS b");
        assert!(matches!(table.shape, ShapeState::Fetching(_)));
        settle(&mut table).unwrap();
        assert_eq!(table.shape(), Some(Fetch::Value(Shape::new(1, 2))));
    }

    #[test]
    fn failed_shape_stays_failed() {
        let mut table = table("SELECT * FROM read_csv('/nonexistent/tabiew/missing.csv')");
        settle(&mut table).unwrap();
        assert!(matches!(table.shape, ShapeState::Failed));
        assert_eq!(table.shape(), None);
        assert!(table.update().is_ok());
        assert_eq!(table.shape(), None);
    }

    #[test]
    fn widths_state_fetches_the_widths() {
        let mut state = WidthsState::new(Query::new("SELECT 1 AS a, 'xyz' AS b").unwrap());
        let deadline = Instant::now() + Duration::from_secs(30);
        while state.widths() == Some(Fetch::Fetching) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the widths"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(state.widths(), Some(Fetch::Value(&Widths::new(vec![1, 3]))));
        assert!(matches!(state, WidthsState::Value(_)));
    }

    #[test]
    fn widths_are_fetched_on_new() {
        let mut table = table("SELECT 1 AS a, 'xyz' AS b");
        assert!(matches!(table.widths, WidthsState::Fetching(_)));
        settle(&mut table).unwrap();
        assert_eq!(table.widths(), Some(Fetch::Value(&Widths::new(vec![1, 3]))));
    }

    #[test]
    fn failed_widths_stay_failed() {
        let mut table = table("SELECT * FROM read_csv('/nonexistent/tabiew/missing.csv')");
        settle(&mut table).unwrap();
        assert!(matches!(table.widths, WidthsState::Failed));
        assert_eq!(table.widths(), None);
        assert!(table.update().is_ok());
        assert_eq!(table.widths(), None);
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
