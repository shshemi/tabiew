use std::{
    error::Error,
    sync::atomic::{AtomicUsize, Ordering},
};

use duckdb::{
    core::{DataChunkHandle, Inserter, LogicalTypeHandle, LogicalTypeId},
    vtab::{BindInfo, InitInfo, TableFunctionInfo, VTab},
};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::misc::available_col_name::available_col_name;

pub struct ReadMarkdown;

pub struct ReadMarkdownBind {
    width: usize,
    rows: Vec<Vec<String>>,
}

pub struct ReadMarkdownInit {
    columns: Vec<u64>,
    cursor: AtomicUsize,
}

impl VTab for ReadMarkdown {
    type BindData = ReadMarkdownBind;
    type InitData = ReadMarkdownInit;

    fn bind(bind: &BindInfo) -> Result<Self::BindData, Box<dyn Error>> {
        let tables = tables(&read_path(bind)?);
        let index = match bind.get_named_parameter("table_index") {
            Some(value) if !value.is_null() => value.to_int64(),
            _ => 1,
        };
        let count = tables.len();
        let (headers, rows) = usize::try_from(index)
            .ok()
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| tables.into_iter().nth(index))
            .ok_or_else(|| format!("table {index} not found, the file has {count} tables"))?;
        if headers.is_empty() {
            return Err(format!("table {index} has no columns").into());
        }

        let mut taken: Vec<String> = Vec::with_capacity(headers.len());
        for header in &headers {
            let name = available_col_name(header, |name| {
                let name = name.to_lowercase();
                !taken.iter().any(|taken| taken.to_lowercase() == name)
            });
            bind.add_result_column(&name, LogicalTypeId::Varchar.into());
            taken.push(name);
        }
        Ok(ReadMarkdownBind {
            width: headers.len(),
            rows,
        })
    }

    fn init(init: &InitInfo) -> Result<Self::InitData, Box<dyn Error>> {
        Ok(ReadMarkdownInit {
            columns: init.get_column_indices(),
            cursor: AtomicUsize::new(0),
        })
    }

    fn func(
        func: &TableFunctionInfo<Self>,
        output: &mut DataChunkHandle,
    ) -> Result<(), Box<dyn Error>> {
        let bind = func.get_bind_data();
        let init = func.get_init_data();
        let capacity = unsafe { duckdb::ffi::duckdb_vector_size() } as usize;
        let start = init.cursor.fetch_add(capacity, Ordering::Relaxed);
        if start >= bind.rows.len() {
            output.set_len(0);
            return Ok(());
        }
        let rows = &bind.rows[start..bind.rows.len().min(start + capacity)];

        for (out, column) in init.columns.iter().enumerate() {
            let Some(column) = usize::try_from(*column)
                .ok()
                .filter(|column| *column < bind.width)
            else {
                continue;
            };
            let mut vector = output.flat_vector(out);
            for (idx, row) in rows.iter().enumerate() {
                match row.get(column) {
                    Some(value) => vector.insert(idx, value.as_str()),
                    None => vector.set_null(idx),
                }
            }
        }
        output.set_len(rows.len());
        Ok(())
    }

    fn supports_pushdown() -> bool {
        true
    }

    fn parameters() -> Option<Vec<LogicalTypeHandle>> {
        Some(vec![LogicalTypeId::Varchar.into()])
    }

    fn named_parameters() -> Option<Vec<(String, LogicalTypeHandle)>> {
        Some(vec![(
            "table_index".to_owned(),
            LogicalTypeId::Bigint.into(),
        )])
    }
}

pub struct MarkdownTables;

pub struct MarkdownTablesBind {
    shapes: Vec<(usize, usize)>,
}

pub struct MarkdownTablesInit {
    cursor: AtomicUsize,
}

impl VTab for MarkdownTables {
    type BindData = MarkdownTablesBind;
    type InitData = MarkdownTablesInit;

    fn bind(bind: &BindInfo) -> Result<Self::BindData, Box<dyn Error>> {
        let shapes = tables(&read_path(bind)?)
            .into_iter()
            .map(|(headers, rows)| (headers.len(), rows.len()))
            .collect();
        bind.add_result_column("table_index", LogicalTypeId::Bigint.into());
        bind.add_result_column("columns", LogicalTypeId::Bigint.into());
        bind.add_result_column("rows", LogicalTypeId::Bigint.into());
        Ok(MarkdownTablesBind { shapes })
    }

    fn init(_: &InitInfo) -> Result<Self::InitData, Box<dyn Error>> {
        Ok(MarkdownTablesInit {
            cursor: AtomicUsize::new(0),
        })
    }

    fn func(
        func: &TableFunctionInfo<Self>,
        output: &mut DataChunkHandle,
    ) -> Result<(), Box<dyn Error>> {
        let shapes = &func.get_bind_data().shapes;
        let capacity = unsafe { duckdb::ffi::duckdb_vector_size() } as usize;
        let start = func
            .get_init_data()
            .cursor
            .fetch_add(capacity, Ordering::Relaxed);
        if start >= shapes.len() {
            output.set_len(0);
            return Ok(());
        }
        let end = shapes.len().min(start + capacity);
        let len = end - start;
        {
            let mut vector = output.flat_vector(0);
            let slice = unsafe { vector.as_mut_slice_with_len::<i64>(len) };
            for (slot, index) in slice.iter_mut().zip(start..end) {
                *slot = i64::try_from(index + 1)?;
            }
        }
        {
            let mut vector = output.flat_vector(1);
            let slice = unsafe { vector.as_mut_slice_with_len::<i64>(len) };
            for (slot, (columns, _)) in slice.iter_mut().zip(&shapes[start..end]) {
                *slot = i64::try_from(*columns)?;
            }
        }
        {
            let mut vector = output.flat_vector(2);
            let slice = unsafe { vector.as_mut_slice_with_len::<i64>(len) };
            for (slot, (_, rows)) in slice.iter_mut().zip(&shapes[start..end]) {
                *slot = i64::try_from(*rows)?;
            }
        }
        output.set_len(len);
        Ok(())
    }

    fn parameters() -> Option<Vec<LogicalTypeHandle>> {
        Some(vec![LogicalTypeId::Varchar.into()])
    }
}

fn read_path(bind: &BindInfo) -> Result<String, Box<dyn Error>> {
    let path = bind.get_parameter(0);
    if path.is_null() {
        return Err("markdown path must not be NULL".into());
    }
    Ok(std::fs::read_to_string(path.to_string())?)
}

fn tables(contents: &str) -> Vec<(Vec<String>, Vec<Vec<String>>)> {
    collect_tables(Parser::new_ext(contents, Options::ENABLE_TABLES))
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
    use std::path::{Path, PathBuf};

    use crate::sql::db::{Database, DatabaseConfig, ValueRef};

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn write(dir: &Path, name: &str, contents: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn texts(sql: &str, path: &Path) -> Result<Vec<String>, String> {
        let db = db();
        let mut stmt = db.prepare(sql).map_err(|err| err.to_string())?;
        let mut rows = stmt
            .query([path.to_str().unwrap()])
            .map_err(|err| err.to_string())?;
        let mut texts = Vec::new();
        while let Some(row) = rows.next().map_err(|err| err.to_string())? {
            texts.push(match row.get_ref(0).map_err(|err| err.to_string())? {
                ValueRef::Null => "NULL".to_owned(),
                ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                other => panic!("expected text, got {other:?}"),
            });
        }
        Ok(texts)
    }

    fn strings(values: &[&str]) -> Result<Vec<String>, String> {
        Ok(values.iter().map(|value| (*value).to_owned()).collect())
    }

    #[test]
    fn header_and_rows_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "fruits.md",
            "# Fruits\n\n| name | color |\n|---|---|\n| apple | red |\n| `kiwi` | green |\n",
        );
        assert_eq!(
            texts("SELECT name || ':' || color FROM read_markdown(?)", &path),
            strings(&["apple:red", "kiwi:green"])
        );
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
            texts("SELECT a || '|' || b FROM read_markdown(?)", &path),
            strings(&["1|", "2|3"])
        );
    }

    #[test]
    fn soft_breaks_become_spaces() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "inline.md", "| a |\n|---|\n| *x* **y** |\n");
        assert_eq!(
            texts("SELECT a FROM read_markdown(?)", &path),
            strings(&["x y"])
        );
    }

    #[test]
    fn tables_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "doc.md",
            "| a | b |\n|---|---|\n| 1 | 2 |\n\ntext\n\n| c |\n|---|\n| 3 |\n| 4 |\n",
        );
        assert_eq!(
            texts(
                "SELECT table_index || ':' || columns || 'x' || rows FROM markdown_tables(?)",
                &path
            ),
            strings(&["1:2x1", "2:1x2"])
        );
        assert_eq!(
            texts("SELECT c FROM read_markdown(?, table_index := 2)", &path),
            strings(&["3", "4"])
        );
    }

    #[test]
    fn first_table_is_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "two.md",
            "| a |\n|---|\n| 1 |\n\n| b |\n|---|\n| 2 |\n",
        );
        assert_eq!(
            texts("SELECT a FROM read_markdown(?)", &path),
            strings(&["1"])
        );
    }

    #[test]
    fn missing_tables_fail() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "one.md", "| a |\n|---|\n| 1 |\n");
        for index in ["0", "2", "-1"] {
            let err = texts(
                &format!("SELECT * FROM read_markdown(?, table_index := {index})"),
                &path,
            )
            .unwrap_err();
            assert!(err.contains("not found"), "{index}: {err}");
        }
        let prose = write(dir.path(), "prose.md", "# Title\n");
        assert!(texts("SELECT * FROM read_markdown(?)", &prose).is_err());
    }

    #[test]
    fn files_without_tables_list_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "prose.md", "# Title\n\nJust text.\n");
        assert_eq!(
            texts("SELECT count(*)::VARCHAR FROM markdown_tables(?)", &path),
            strings(&["0"])
        );
    }

    #[test]
    fn duplicate_and_case_colliding_headers_get_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "dups.md",
            "| a | A | a |  |\n|---|---|---|---|\n| 1 | 2 | 3 | 4 |\n",
        );
        assert_eq!(
            texts(
                "SELECT string_agg(column_name, ',') FROM (DESCRIBE SELECT * FROM read_markdown(?))",
                &path
            ),
            strings(&["a,A_2,a_3,column"])
        );
    }

    #[test]
    fn projection_returns_columns_in_query_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "proj.md",
            "| a | b | c |\n|---|---|---|\n| 1 | 2 | 3 |\n",
        );
        assert_eq!(
            texts("SELECT c || a FROM read_markdown(?)", &path),
            strings(&["31"])
        );
        assert_eq!(
            texts("SELECT count(*)::VARCHAR FROM read_markdown(?)", &path),
            strings(&["1"])
        );
    }

    #[test]
    fn chunk_boundaries_lose_no_rows() {
        let dir = tempfile::tempdir().unwrap();
        for count in [2048, 2049] {
            let contents: String = std::iter::once("| n |\n|---|\n".to_owned())
                .chain((0..count).map(|n| format!("| {n} |\n")))
                .collect();
            let path = write(dir.path(), &format!("edge_{count}.md"), &contents);
            assert_eq!(
                texts(
                    "SELECT count(*)::VARCHAR || ' ' || max(n::INTEGER)::VARCHAR FROM read_markdown(?)",
                    &path
                ),
                Ok(vec![format!("{count} {}", count - 1)])
            );
        }
    }

    #[test]
    fn null_paths_fail() {
        let db = db();
        for sql in [
            "SELECT * FROM read_markdown(?)",
            "SELECT * FROM markdown_tables(?)",
        ] {
            let mut stmt = db.prepare(sql).unwrap();
            let err = stmt.query([Option::<String>::None]).err().unwrap();
            assert!(err.to_string().contains("must not be NULL"), "{sql}: {err}");
        }
    }

    #[test]
    fn missing_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.md");
        assert!(texts("SELECT * FROM read_markdown(?)", &path).is_err());
        assert!(texts("SELECT * FROM markdown_tables(?)", &path).is_err());
    }
}
