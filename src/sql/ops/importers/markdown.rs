use std::path::{Path, PathBuf};

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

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
pub struct Markdown {}

impl Markdown {
    pub fn new() -> Self {
        Self {}
    }

    pub fn run(&self, path: impl AsRef<Path>) -> Receiver<()> {
        Appender::new().run(MarkdownSource {
            path: path.as_ref().to_path_buf(),
        })
    }
}

struct MarkdownSource {
    path: PathBuf,
}

impl Source for MarkdownSource {
    type Item = MarkdownTable;

    fn tables(self) -> impl Iterator<Item = AppResult<Self::Item>> {
        let tables = match self.read() {
            Ok(tables) => tables.into_iter().map(Ok).collect(),
            Err(err) => vec![Err(err)],
        };
        tables.into_iter()
    }
}

impl MarkdownSource {
    fn read(&self) -> AppResult<Vec<MarkdownTable>> {
        let stem = table_name(&self.path)?;
        let contents = std::fs::read_to_string(&self.path)?;
        let tables = collect_tables(Parser::new_ext(&contents, Options::ENABLE_TABLES));
        let count = tables.len();
        Ok(tables
            .into_iter()
            .enumerate()
            .map(|(idx, (headers, rows))| {
                let name = if count == 1 {
                    stem.clone()
                } else {
                    format!("{stem}_{}", idx + 1)
                };
                MarkdownTable::new(name, headers, rows)
            })
            .collect())
    }
}

struct MarkdownTable {
    name: String,
    schema: Schema,
    rows: Vec<Vec<String>>,
}

impl MarkdownTable {
    fn new(name: String, headers: Vec<String>, rows: Vec<Vec<String>>) -> Self {
        let mut names: Vec<String> = Vec::with_capacity(headers.len());
        for header in headers {
            let name = available_col_name(&header, |name| !names.iter().any(|n| n == name));
            names.push(name);
        }
        Self {
            name,
            schema: Schema::new(names.into_iter().map(|name| (name, Type::Text)).collect()),
            rows,
        }
    }
}

impl Table for MarkdownTable {
    fn name(&self) -> &str {
        &self.name
    }

    fn schema(&self) -> &Schema {
        &self.schema
    }

    fn rows(self) -> impl Iterator<Item = AppResult<Row>> {
        self.rows
            .into_iter()
            .map(|row| Ok(row.into_iter().map(Value::Text).collect()))
    }
}

fn collect_tables(parser: Parser) -> Vec<(Vec<String>, Vec<Vec<String>>)> {
    let mut tables = Vec::new();
    let mut headers = Vec::new();
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();

    let mut in_head = false;
    let mut in_cell = false;

    for event in parser {
        match event {
            Event::Start(Tag::Table(_)) => {
                headers.clear();
                rows.clear();
            }
            Event::End(TagEnd::Table) => {
                tables.push((std::mem::take(&mut headers), std::mem::take(&mut rows)));
            }
            Event::Start(Tag::TableHead) => in_head = true,
            Event::End(TagEnd::TableHead) => in_head = false,
            Event::Start(Tag::TableRow) => row.clear(),
            Event::End(TagEnd::TableRow) if !in_head => {
                rows.push(std::mem::take(&mut row));
            }
            Event::Start(Tag::TableCell) => {
                in_cell = true;
                cell.clear();
            }
            Event::End(TagEnd::TableCell) => {
                in_cell = false;
                let value = std::mem::take(&mut cell).trim().to_owned();
                if in_head {
                    headers.push(value);
                } else {
                    row.push(value);
                }
            }
            Event::Text(s) | Event::Code(s) if in_cell => cell.push_str(&s),
            Event::SoftBreak | Event::HardBreak if in_cell => cell.push(' '),
            _ => {}
        }
    }

    tables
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
        MarkdownSource { path }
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
    fn single_table_is_named_after_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "fruits.md",
            "# Fruits\n\n| name | color |\n|---|---|\n| apple | red |\n| `kiwi` | green |\n",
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
    fn several_tables_are_numbered() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "doc.md",
            "| a |\n|---|\n| 1 |\n\ntext\n\n| b |\n|---|\n| 2 |\n",
        );
        let names: Vec<_> = tables(path).into_iter().map(|(name, ..)| name).collect();
        assert_eq!(names, ["doc_1", "doc_2"]);
    }

    #[test]
    fn rows_follow_the_header_width() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "ragged.md",
            "| a | b |\n|---|---|\n| 1 |\n| 2 | 3 | 4 |\n",
        );
        assert_eq!(
            tables(path)[0].2,
            vec![vec![text("1"), text("")], vec![text("2"), text("3")],]
        );
    }

    #[test]
    fn duplicate_and_empty_headers_get_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "dups.md",
            "| a | a |  |\n|---|---|---|\n| 1 | 2 | 3 |\n",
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
        let path = write(dir.path(), "prose.md", "# Title\n\nJust text.\n");
        assert!(tables(path).is_empty());
    }

    #[test]
    fn missing_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        let mut tables = MarkdownSource {
            path: dir.path().join("missing.md"),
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
            "markdown_run_through_worker.md",
            "| name | qty |\n|---|---|\n| apple | 3 |\n| pear |  |\n",
        );
        wait(&Markdown::new().run(&path)).unwrap();

        let (send, recv) = channel();
        submit(move |db| {
            send.send((|| {
                let mut stmt = db.prepare(
                    "SELECT string_agg(name || ':' || qty, ',' ORDER BY name) \
                     FROM markdown_run_through_worker",
                )?;
                let mut rows = stmt.query([])?;
                let row = rows.next()?.expect("query returned no rows");
                match row.get_ref(0)? {
                    ValueRef::Text(bytes) => Ok(String::from_utf8_lossy(bytes).into_owned()),
                    other => panic!("expected text, got {other:?}"),
                }
            })())
        });
        assert_eq!(wait(&recv).unwrap(), "apple:3,pear:");
    }
}
