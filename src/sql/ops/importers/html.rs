use std::path::{Path, PathBuf};

use scraper::{ElementRef, Html as Document, Selector};

use crate::{
    AppResult,
    misc::available_col_name::available_col_name,
    sql::{
        db::{Type, Value},
        ops::{
            fetchers::schema::Schema,
            importers::appender::{Appender, Row, Source, Table},
            reply::Receiver,
            util::table_name,
        },
    },
};

#[derive(Debug, Clone, Default)]
pub struct Html {}

impl Html {
    pub fn new() -> Self {
        Self {}
    }

    pub fn run(&self, path: impl AsRef<Path>) -> Receiver<()> {
        Appender::new().run(HtmlSource {
            path: path.as_ref().to_path_buf(),
        })
    }
}

struct HtmlSource {
    path: PathBuf,
}

impl Source for HtmlSource {
    type Item = HtmlTable;

    fn tables(self) -> impl Iterator<Item = AppResult<Self::Item>> {
        let tables = match self.read() {
            Ok(tables) => tables.into_iter().map(Ok).collect(),
            Err(err) => vec![Err(err)],
        };
        tables.into_iter()
    }
}

impl HtmlSource {
    fn read(&self) -> AppResult<Vec<HtmlTable>> {
        let stem = table_name(&self.path)?;
        let contents = std::fs::read_to_string(&self.path)?;
        let document = Document::parse_document(&contents);
        let table_selector = Selector::parse("table").unwrap();
        let tables: Vec<_> = document.select(&table_selector).collect();
        let count = tables.len();
        Ok(tables
            .into_iter()
            .enumerate()
            .map(|(idx, table)| {
                let name = if count == 1 {
                    stem.clone()
                } else {
                    format!("{stem}_{}", idx + 1)
                };
                HtmlTable::new(name, table)
            })
            .collect())
    }
}

struct HtmlTable {
    name: String,
    schema: Schema,
    rows: Vec<Vec<String>>,
}

impl HtmlTable {
    fn new(name: String, table: ElementRef) -> Self {
        let thead_th_selector = Selector::parse("thead th").unwrap();
        let tr_selector = Selector::parse("tr").unwrap();
        let cell_selector = Selector::parse("th, td").unwrap();

        let headers: Vec<String> = table.select(&thead_th_selector).map(cell_text).collect();
        let has_headers = !headers.is_empty();

        let rows: Vec<Vec<String>> = table
            .select(&tr_selector)
            .filter(|tr| {
                !has_headers
                    || !tr.ancestors().any(|node| {
                        ElementRef::wrap(node).is_some_and(|e| e.value().name() == "thead")
                    })
            })
            .map(|tr| tr.select(&cell_selector).map(cell_text).collect())
            .collect();

        let names: Vec<String> = if has_headers {
            let mut names: Vec<String> = Vec::with_capacity(headers.len());
            for header in headers {
                let name = available_col_name(&header, |name| !names.iter().any(|n| n == name));
                names.push(name);
            }
            names
        } else {
            let width = rows.iter().map(Vec::len).max().unwrap_or(0);
            (1..=width).map(|idx| format!("column_{idx}")).collect()
        };

        Self {
            name,
            schema: Schema::new(names.into_iter().map(|name| (name, Type::Text)).collect()),
            rows,
        }
    }
}

impl Table for HtmlTable {
    fn name(&self) -> &str {
        &self.name
    }

    fn schema(&self) -> &Schema {
        &self.schema
    }

    fn rows(self) -> impl Iterator<Item = AppResult<Row>> {
        let width = self.schema.len();
        self.rows.into_iter().map(move |row| {
            let mut cells = row.into_iter();
            Ok((0..width)
                .map(|_| match cells.next() {
                    Some(cell) => Value::Text(cell),
                    None => Value::Null,
                })
                .collect())
        })
    }
}

fn cell_text(elem: ElementRef) -> String {
    elem.text().collect::<String>().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::{
        db::ValueRef,
        ops::{Next, reply::channel},
        worker::submit,
    };

    fn wait<T>(recv: &Receiver<T>) -> AppResult<T> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match recv.recv() {
                Next::Value(value) => return value,
                Next::Done => panic!("sender dropped without sending a value"),
                Next::Empty if Instant::now() > deadline => panic!("timed out waiting for a value"),
                Next::Empty => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    fn write(dir: &Path, name: &str, contents: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn tables(path: PathBuf) -> Vec<(String, Vec<String>, Vec<Row>)> {
        HtmlSource { path }
            .tables()
            .map(|table| {
                let table = table.unwrap();
                let name = table.name().to_owned();
                let columns = table.schema().names().map(str::to_owned).collect();
                let rows = table.rows().map(Result::unwrap).collect();
                (name, columns, rows)
            })
            .collect()
    }

    fn text(value: &str) -> Value {
        Value::Text(value.to_owned())
    }

    #[test]
    fn thead_cells_become_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "fruits.html",
            "<table>\
             <thead><tr><th>name</th><th>color</th></tr></thead>\
             <tbody><tr><td> apple </td><td><b>red</b></td></tr>\
             <tr><td>kiwi</td><td>green</td></tr></tbody>\
             </table>",
        );
        assert_eq!(
            tables(path),
            vec![(
                "fruits".to_owned(),
                vec!["name".to_owned(), "color".to_owned()],
                vec![
                    vec![text("apple"), text("red")],
                    vec![text("kiwi"), text("green")],
                ],
            )]
        );
    }

    #[test]
    fn tables_without_thead_get_numbered_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "plain.html",
            "<table><tr><td>1</td><td>2</td></tr><tr><td>3</td><td>4</td><td>5</td></tr></table>",
        );
        let (_, columns, rows) = tables(path).remove(0);
        assert_eq!(columns, ["column_1", "column_2", "column_3"]);
        assert_eq!(
            rows,
            vec![
                vec![text("1"), text("2"), Value::Null],
                vec![text("3"), text("4"), text("5")],
            ]
        );
    }

    #[test]
    fn rows_follow_the_header_width() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "ragged.html",
            "<table><thead><tr><th>a</th><th>b</th></tr></thead>\
             <tr><td>1</td></tr><tr><td>2</td><td>3</td><td>4</td></tr></table>",
        );
        assert_eq!(
            tables(path)[0].2,
            vec![vec![text("1"), Value::Null], vec![text("2"), text("3")],]
        );
    }

    #[test]
    fn several_tables_are_numbered() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "page.html",
            "<p>intro</p><table><tr><td>1</td></tr></table>\
             <table><tr><td>2</td></tr></table>",
        );
        let names: Vec<_> = tables(path).into_iter().map(|(name, ..)| name).collect();
        assert_eq!(names, ["page_1", "page_2"]);
    }

    #[test]
    fn duplicate_and_empty_headers_get_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "dups.html",
            "<table><thead><tr><th>a</th><th>a</th><th></th></tr></thead>\
             <tr><td>1</td><td>2</td><td>3</td></tr></table>",
        );
        let columns = &tables(path)[0].1;
        assert_eq!(columns.len(), 3);
        assert_eq!(columns[0], "a");
        assert_ne!(columns[1], "a");
        assert!(!columns[2].is_empty());
    }

    #[test]
    fn files_without_tables_have_no_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "prose.html", "<h1>Title</h1><p>Just text.</p>");
        assert!(tables(path).is_empty());
    }

    #[test]
    fn missing_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        let mut tables = HtmlSource {
            path: dir.path().join("missing.html"),
        }
        .tables();
        assert!(tables.next().unwrap().is_err());
        assert!(tables.next().is_none());
    }

    #[test]
    fn run_imports_through_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "html_run_through_worker.html",
            "<table><thead><tr><th>name</th><th>qty</th></tr></thead>\
             <tr><td>apple</td><td>3</td></tr><tr><td>pear</td></tr></table>",
        );
        wait(&Html::new().run(&path)).unwrap();

        let (send, recv) = channel();
        submit(move |db| {
            send.send((|| {
                let mut stmt = db.prepare(
                    "SELECT string_agg(name || ':' || coalesce(qty, 'NULL'), ',' ORDER BY name) \
                     FROM html_run_through_worker",
                )?;
                let mut rows = stmt.query([])?;
                let row = rows.next()?.expect("query returned no rows");
                match row.get_ref(0)? {
                    ValueRef::Text(bytes) => Ok(String::from_utf8_lossy(bytes).into_owned()),
                    other => panic!("expected text, got {other:?}"),
                }
            })())
        });
        assert_eq!(wait(&recv).unwrap(), "apple:3,pear:NULL");
    }
}
