use std::{
    error::Error,
    sync::atomic::{AtomicUsize, Ordering},
};

use duckdb::{
    core::{DataChunkHandle, Inserter, LogicalTypeHandle, LogicalTypeId},
    vtab::{BindInfo, InitInfo, TableFunctionInfo, VTab},
};
use scraper::{ElementRef, Html, Selector};

use crate::misc::available_col_name::available_col_name;

pub struct ReadHtml;

pub struct ReadHtmlBind {
    width: usize,
    rows: Vec<Vec<String>>,
}

pub struct ReadHtmlInit {
    columns: Vec<u64>,
    cursor: AtomicUsize,
}

impl VTab for ReadHtml {
    type BindData = ReadHtmlBind;
    type InitData = ReadHtmlInit;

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
        Ok(ReadHtmlBind {
            width: headers.len(),
            rows,
        })
    }

    fn init(init: &InitInfo) -> Result<Self::InitData, Box<dyn Error>> {
        Ok(ReadHtmlInit {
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

pub struct HtmlTables;

pub struct HtmlTablesBind {
    shapes: Vec<(usize, usize)>,
}

pub struct HtmlTablesInit {
    cursor: AtomicUsize,
}

impl VTab for HtmlTables {
    type BindData = HtmlTablesBind;
    type InitData = HtmlTablesInit;

    fn bind(bind: &BindInfo) -> Result<Self::BindData, Box<dyn Error>> {
        let shapes = tables(&read_path(bind)?)
            .into_iter()
            .map(|(headers, rows)| (headers.len(), rows.len()))
            .collect();
        bind.add_result_column("table_index", LogicalTypeId::Bigint.into());
        bind.add_result_column("columns", LogicalTypeId::Bigint.into());
        bind.add_result_column("rows", LogicalTypeId::Bigint.into());
        Ok(HtmlTablesBind { shapes })
    }

    fn init(_: &InitInfo) -> Result<Self::InitData, Box<dyn Error>> {
        Ok(HtmlTablesInit {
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
        return Err("html path must not be NULL".into());
    }
    Ok(std::fs::read_to_string(path.to_string())?)
}

fn tables(contents: &str) -> Vec<(Vec<String>, Vec<Vec<String>>)> {
    let document = Html::parse_document(contents);
    let table_selector = Selector::parse("table").unwrap();
    document.select(&table_selector).map(table).collect()
}

fn table(table: ElementRef) -> (Vec<String>, Vec<Vec<String>>) {
    let thead_th_selector = Selector::parse("thead th").unwrap();
    let tr_selector = Selector::parse("tr").unwrap();
    let cell_selector = Selector::parse("th, td").unwrap();

    let headers: Vec<String> = table.select(&thead_th_selector).map(cell_text).collect();
    let has_headers = !headers.is_empty();

    let rows: Vec<Vec<String>> = table
        .select(&tr_selector)
        .filter(|tr| {
            !has_headers
                || !tr
                    .ancestors()
                    .any(|node| ElementRef::wrap(node).is_some_and(|e| e.value().name() == "thead"))
        })
        .map(|tr| tr.select(&cell_selector).map(cell_text).collect())
        .collect();

    let headers = if has_headers {
        headers
    } else {
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        (1..=width).map(|idx| format!("column_{idx}")).collect()
    };
    (headers, rows)
}

fn cell_text(elem: ElementRef) -> String {
    elem.text().collect::<String>().trim().to_owned()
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
    fn thead_cells_become_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "fruits.html",
            "<table><thead><tr><th>name</th><th>color</th></tr></thead>\
             <tbody><tr><td> apple </td><td><b>red</b></td></tr>\
             <tr><td>kiwi</td><td>green</td></tr></tbody></table>",
        );
        assert_eq!(
            texts("SELECT name || ':' || color FROM read_html(?)", &path),
            strings(&["apple:red", "kiwi:green"])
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
        assert_eq!(
            texts(
                "SELECT column_1 || column_2 || coalesce(column_3, 'NULL') FROM read_html(?)",
                &path
            ),
            strings(&["12NULL", "345"])
        );
    }

    #[test]
    fn short_rows_are_padded_and_long_rows_cut() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "ragged.html",
            "<table><thead><tr><th>a</th><th>b</th></tr></thead>\
             <tr><td>1</td></tr><tr><td>2</td><td>3</td><td>4</td></tr></table>",
        );
        assert_eq!(
            texts(
                "SELECT a || '|' || coalesce(b, 'NULL') FROM read_html(?)",
                &path
            ),
            strings(&["1|NULL", "2|3"])
        );
    }

    #[test]
    fn tables_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "page.html",
            "<p>intro</p><table><tr><td>1</td></tr></table>\
             <table><tr><td>2</td><td>3</td></tr><tr><td>4</td></tr></table>",
        );
        assert_eq!(
            texts(
                "SELECT table_index || ':' || columns || 'x' || rows FROM html_tables(?)",
                &path
            ),
            strings(&["1:1x1", "2:2x2"])
        );
        assert_eq!(
            texts("SELECT column_2 FROM read_html(?, table_index := 2)", &path),
            strings(&["3", "NULL"])
        );
    }

    #[test]
    fn first_table_is_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "two.html",
            "<table><tr><td>1</td></tr></table><table><tr><td>2</td></tr></table>",
        );
        assert_eq!(
            texts("SELECT column_1 FROM read_html(?)", &path),
            strings(&["1"])
        );
    }

    #[test]
    fn missing_tables_fail() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "one.html", "<table><tr><td>1</td></tr></table>");
        for index in ["0", "2", "-1"] {
            let err = texts(
                &format!("SELECT * FROM read_html(?, table_index := {index})"),
                &path,
            )
            .unwrap_err();
            assert!(err.contains("not found"), "{index}: {err}");
        }
        let prose = write(dir.path(), "prose.html", "<h1>Title</h1>");
        assert!(texts("SELECT * FROM read_html(?)", &prose).is_err());
    }

    #[test]
    fn files_without_tables_list_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "prose.html", "<h1>Title</h1><p>Just text.</p>");
        assert_eq!(
            texts("SELECT count(*)::VARCHAR FROM html_tables(?)", &path),
            strings(&["0"])
        );
    }

    #[test]
    fn duplicate_and_case_colliding_headers_get_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "dups.html",
            "<table><thead><tr><th>a</th><th>A</th><th>a</th><th></th></tr></thead>\
             <tr><td>1</td><td>2</td><td>3</td><td>4</td></tr></table>",
        );
        assert_eq!(
            texts(
                "SELECT string_agg(column_name, ',') FROM (DESCRIBE SELECT * FROM read_html(?))",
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
            "proj.html",
            "<table><thead><tr><th>a</th><th>b</th><th>c</th></tr></thead>\
             <tr><td>1</td><td>2</td><td>3</td></tr></table>",
        );
        assert_eq!(
            texts("SELECT c || a FROM read_html(?)", &path),
            strings(&["31"])
        );
        assert_eq!(
            texts("SELECT count(*)::VARCHAR FROM read_html(?)", &path),
            strings(&["1"])
        );
    }

    #[test]
    fn chunk_boundaries_lose_no_rows() {
        let dir = tempfile::tempdir().unwrap();
        for count in [2048, 2049] {
            let contents: String =
                std::iter::once("<table><thead><tr><th>n</th></tr></thead>".to_owned())
                    .chain((0..count).map(|n| format!("<tr><td>{n}</td></tr>")))
                    .chain(std::iter::once("</table>".to_owned()))
                    .collect();
            let path = write(dir.path(), &format!("edge_{count}.html"), &contents);
            assert_eq!(
                texts(
                    "SELECT count(*)::VARCHAR || ' ' || max(n::INTEGER)::VARCHAR FROM read_html(?)",
                    &path
                ),
                Ok(vec![format!("{count} {}", count - 1)])
            );
        }
    }

    #[test]
    fn null_paths_fail() {
        let db = db();
        for sql in ["SELECT * FROM read_html(?)", "SELECT * FROM html_tables(?)"] {
            let mut stmt = db.prepare(sql).unwrap();
            let err = stmt.query([Option::<String>::None]).err().unwrap();
            assert!(err.to_string().contains("must not be NULL"), "{sql}: {err}");
        }
    }

    #[test]
    fn missing_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.html");
        assert!(texts("SELECT * FROM read_html(?)", &path).is_err());
        assert!(texts("SELECT * FROM html_tables(?)", &path).is_err());
    }
}
