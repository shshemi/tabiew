use std::{
    collections::HashSet,
    error::Error,
    fs::File,
    io::{BufRead, BufReader, Lines},
    sync::{Mutex, PoisonError},
};

use duckdb::{
    core::{DataChunkHandle, Inserter, LogicalTypeHandle, LogicalTypeId},
    vtab::{BindInfo, InitInfo, TableFunctionInfo, VTab},
};

use crate::misc::available_col_name::available_col_name;

pub struct ReadFwf;

pub struct BindData {
    path: String,
    widths: Vec<usize>,
    separator_length: usize,
    flexible_width: bool,
    header: bool,
}

pub struct InitData {
    columns: Vec<u64>,
    lines: Mutex<Option<Lines<BufReader<File>>>>,
}

impl VTab for ReadFwf {
    type BindData = BindData;
    type InitData = InitData;

    fn bind(bind: &BindInfo) -> Result<Self::BindData, Box<dyn Error>> {
        let path = bind.get_parameter(0);
        if path.is_null() {
            return Err("fwf path must not be NULL".into());
        }
        let path = path.to_string();

        let header = match bind.get_named_parameter("header") {
            Some(value) if !value.is_null() => value.to_bool(),
            _ => true,
        };
        let separator_length = match bind.get_named_parameter("separator_length") {
            Some(value) if !value.is_null() => usize::try_from(value.to_int64())?,
            _ => 1,
        };
        let flexible_width = match bind.get_named_parameter("flexible_width") {
            Some(value) if !value.is_null() => value.to_bool(),
            _ => true,
        };
        let widths = match bind.get_named_parameter("widths") {
            Some(value) if !value.is_null() => {
                let mut widths = Vec::new();
                for width in value.to_list().unwrap_or_default() {
                    widths.push(usize::try_from(width.to_int64())?);
                }
                widths
            }
            _ => infer_widths(&path)?,
        };
        if widths.is_empty() {
            return Err(format!("no fixed width columns found in {path}").into());
        }

        let names: Vec<String> = if header {
            let mut lines = BufReader::new(File::open(&path)?).lines();
            let line = next_line(&mut lines)?.ok_or("fixed width header is missing")?;
            split(&line, &widths, separator_length, flexible_width)?
                .into_iter()
                .map(|name| name.trim().to_owned())
                .collect()
        } else {
            (1..=widths.len())
                .map(|idx| format!("column_{idx}"))
                .collect()
        };
        let mut taken: Vec<String> = Vec::with_capacity(names.len());
        for name in names {
            let name = available_col_name(&name, |name| {
                let name = name.to_lowercase();
                !taken.iter().any(|taken| taken.to_lowercase() == name)
            });
            bind.add_result_column(&name, LogicalTypeId::Varchar.into());
            taken.push(name);
        }

        Ok(BindData {
            path,
            widths,
            separator_length,
            flexible_width,
            header,
        })
    }

    fn init(init: &InitInfo) -> Result<Self::InitData, Box<dyn Error>> {
        init.set_max_threads(1);
        Ok(InitData {
            columns: init.get_column_indices(),
            lines: Mutex::new(None),
        })
    }

    fn func(
        func: &TableFunctionInfo<Self>,
        output: &mut DataChunkHandle,
    ) -> Result<(), Box<dyn Error>> {
        let bind = func.get_bind_data();
        let init = func.get_init_data();
        let mut lines = init.lines.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.is_none() {
            let mut opened = BufReader::new(File::open(&bind.path)?).lines();
            if bind.header {
                next_line(&mut opened)?;
            }
            *lines = Some(opened);
        }
        let lines = lines.as_mut().ok_or("fixed width reader is not open")?;

        let capacity = unsafe { duckdb::ffi::duckdb_vector_size() } as usize;
        let mut rows = Vec::with_capacity(capacity);
        while rows.len() < capacity {
            let Some(line) = next_line(lines)? else {
                break;
            };
            let fields = split(
                &line,
                &bind.widths,
                bind.separator_length,
                bind.flexible_width,
            )?;
            let row: Vec<Option<String>> = init
                .columns
                .iter()
                .map(|column| {
                    usize::try_from(*column)
                        .ok()
                        .and_then(|column| fields.get(column))
                        .map(|value| value.trim().to_owned())
                })
                .collect();
            rows.push(row);
        }

        for (out, column) in init.columns.iter().enumerate() {
            if usize::try_from(*column).map_or(true, |column| column >= bind.widths.len()) {
                continue;
            }
            let mut vector = output.flat_vector(out);
            for (idx, row) in rows.iter().enumerate() {
                match &row[out] {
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
        Some(vec![
            (
                "widths".to_owned(),
                LogicalTypeHandle::list(&LogicalTypeId::Bigint.into()),
            ),
            ("header".to_owned(), LogicalTypeId::Boolean.into()),
            ("separator_length".to_owned(), LogicalTypeId::Bigint.into()),
            ("flexible_width".to_owned(), LogicalTypeId::Boolean.into()),
        ])
    }
}

fn next_line(lines: &mut Lines<BufReader<File>>) -> Result<Option<String>, std::io::Error> {
    for line in lines {
        let line = line?;
        if !line.trim_end().is_empty() {
            return Ok(Some(line));
        }
    }
    Ok(None)
}

fn split<'a>(
    line: &'a str,
    widths: &[usize],
    separator_length: usize,
    flexible_width: bool,
) -> Result<Vec<&'a str>, Box<dyn Error>> {
    let mut fields = Vec::with_capacity(widths.len());
    let mut start = 0;
    for width in widths {
        let rest = &line[start..];
        let end = match rest.char_indices().nth(*width) {
            Some((offset, _)) => start + offset,
            None if flexible_width || rest.chars().count() == *width => line.len(),
            None => return Err(format!("line {line:?} is shorter than the column widths").into()),
        };
        fields.push(&line[start..end]);
        start = match line[end..].char_indices().nth(separator_length) {
            Some((offset, _)) => end + offset,
            None => line.len(),
        };
    }
    Ok(fields)
}

fn infer_widths(path: &str) -> Result<Vec<usize>, Box<dyn Error>> {
    let mut length = 0;
    let mut spaces: Option<HashSet<usize>> = None;
    for line in BufReader::new(File::open(path)?).lines() {
        let line = line?;
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        length = length.max(line.chars().count());
        let line_spaces: HashSet<usize> = line
            .chars()
            .enumerate()
            .filter_map(|(idx, c)| c.is_whitespace().then_some(idx))
            .collect();
        spaces = Some(match spaces {
            Some(spaces) => spaces.intersection(&line_spaces).copied().collect(),
            None => line_spaces,
        });
    }
    let Some(mut spaces) = spaces else {
        return Ok(Vec::new());
    };
    let mut leading = 0;
    while spaces.remove(&leading) {
        leading += 1;
    }
    let mut boundaries: Vec<usize> = spaces.into_iter().collect();
    boundaries.push(length);
    boundaries.sort_unstable();

    let mut widths = Vec::new();
    let mut start = 0;
    for (idx, boundary) in boundaries.iter().enumerate() {
        match boundaries.get(idx + 1) {
            Some(next) if next - boundary > 1 => {
                widths.push(boundary - start);
                start = boundary + 1;
            }
            Some(_) => {}
            None => widths.push(boundary - start),
        }
    }
    Ok(widths)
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

    fn texts(db: &Database, sql: &str, path: &Path) -> Result<Vec<String>, String> {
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

    const PEOPLE: &str = "name  age city\n\
                          ann   31  oslo\n\
                          bob   4   rome\n";

    #[test]
    fn widths_and_header_are_inferred() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "people.txt", PEOPLE);
        assert_eq!(
            texts(
                &db(),
                "SELECT string_agg(column_name, ',') FROM (DESCRIBE SELECT * FROM read_fwf(?))",
                &path
            ),
            Ok(vec!["name,age,city".to_owned()])
        );
        assert_eq!(
            texts(
                &db(),
                "SELECT name || '|' || age || '|' || city FROM read_fwf(?)",
                &path
            ),
            Ok(vec!["ann|31|oslo".to_owned(), "bob|4|rome".to_owned()])
        );
    }

    #[test]
    fn explicit_widths_are_used() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "codes.txt", "AB12xy\nCD34zw\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT column_1 || '|' || column_2 || '|' || column_3 \
                 FROM read_fwf(?, widths := [2, 2, 2], separator_length := 0, header := false)",
                &path
            ),
            Ok(vec!["AB|12|xy".to_owned(), "CD|34|zw".to_owned()])
        );
    }

    #[test]
    fn separator_length_skips_characters_between_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "sep.txt", "AB|12|xy\nCD|34|zw\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT column_1 || column_2 || column_3 \
                 FROM read_fwf(?, widths := [2, 2, 2], separator_length := 1, header := false)",
                &path
            ),
            Ok(vec!["AB12xy".to_owned(), "CD34zw".to_owned()])
        );
    }

    #[test]
    fn separators_past_the_end_of_a_line_leave_empty_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "short_sep.txt", "AB||12\nABx\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT column_1 || '|' || column_2 \
                 FROM read_fwf(?, widths := [2, 2], separator_length := 2, header := false)",
                &path,
            ),
            Ok(vec!["AB|12".to_owned(), "AB|".to_owned()])
        );
    }

    #[test]
    fn widths_count_characters_not_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "unicode.txt", "név  ár\nÅse  9é\nbo   12\n");
        assert_eq!(
            texts(&db(), "SELECT név || '|' || ár FROM read_fwf(?)", &path),
            Ok(vec!["Åse|9é".to_owned(), "bo|12".to_owned()])
        );
    }

    #[test]
    fn header_is_the_first_non_blank_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "blank_head.txt",
            "\n   \nAB 12\nCD 34\n",
        );
        assert_eq!(
            texts(
                &db(),
                "SELECT AB || ':' || \"12\" FROM read_fwf(?, widths := [2, 2])",
                &path
            ),
            Ok(vec!["CD:34".to_owned()])
        );
    }

    #[test]
    fn flexible_width_takes_the_rest_of_short_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "flex.txt", "AB12xy\nCD3\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT column_1 || '|' || column_2 || '|' || column_3 \
                 FROM read_fwf(?, widths := [2, 2, 2], separator_length := 0, header := false)",
                &path
            ),
            Ok(vec!["AB|12|xy".to_owned(), "CD|3|".to_owned()])
        );
    }

    #[test]
    fn strict_width_rejects_short_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "strict.txt", "AB12xy\nCD3\n");
        assert!(
            texts(
                &db(),
                "SELECT * FROM read_fwf(?, widths := [2, 2, 2], separator_length := 0, header := false, flexible_width := false)",
                &path
            )
            .is_err()
        );
    }

    #[test]
    fn empty_lines_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "gaps.txt", "name  age\n\nann   31\n\n");
        assert_eq!(
            texts(&db(), "SELECT name FROM read_fwf(?)", &path),
            Ok(vec!["ann".to_owned()])
        );
    }

    #[test]
    fn leading_spaces_keep_columns_aligned() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "right.txt", "  id name\n   1 ann\n  22 bob\n");
        assert_eq!(
            texts(&db(), "SELECT id || ':' || name FROM read_fwf(?)", &path),
            Ok(vec!["1:ann".to_owned(), "22:bob".to_owned()])
        );
    }

    #[test]
    fn default_separator_is_one_character() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "default_sep.txt", "AB 12\nCD 34\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT column_1 || column_2 FROM read_fwf(?, widths := [2, 2], header := false)",
                &path
            ),
            Ok(vec!["AB12".to_owned(), "CD34".to_owned()])
        );
    }

    #[test]
    fn duplicate_and_empty_headers_get_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "dups.txt", "a  A  x\n1  2  3\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT string_agg(column_name, ',') FROM (DESCRIBE SELECT * FROM read_fwf(?))",
                &path
            ),
            Ok(vec!["a,A_2,x".to_owned()])
        );
    }

    #[test]
    fn projection_returns_columns_in_query_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "proj.txt", PEOPLE);
        assert_eq!(
            texts(&db(), "SELECT city || name FROM read_fwf(?)", &path),
            Ok(vec!["osloann".to_owned(), "romebob".to_owned()])
        );
        assert_eq!(
            texts(&db(), "SELECT count(*)::VARCHAR FROM read_fwf(?)", &path),
            Ok(vec!["2".to_owned()])
        );
    }

    #[test]
    fn chunk_boundaries_lose_no_rows() {
        let dir = tempfile::tempdir().unwrap();
        for count in [2048, 2049] {
            let contents: String = std::iter::once("n    \n".to_owned())
                .chain((0..count).map(|n| format!("{n:<5}\n")))
                .collect();
            let path = write(dir.path(), &format!("edge_{count}.txt"), &contents);
            assert_eq!(
                texts(
                    &db(),
                    "SELECT count(*)::VARCHAR || ' ' || max(n::INTEGER)::VARCHAR FROM read_fwf(?, widths := [5])",
                    &path
                ),
                Ok(vec![format!("{count} {}", count - 1)])
            );
        }
    }

    #[test]
    fn null_paths_fail() {
        let db = db();
        let mut stmt = db.prepare("SELECT * FROM read_fwf(?)").unwrap();
        let err = stmt.query([Option::<String>::None]).err().unwrap();
        assert!(err.to_string().contains("must not be NULL"), "{err}");
    }

    #[test]
    fn missing_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            texts(
                &db(),
                "SELECT * FROM read_fwf(?)",
                &dir.path().join("missing.txt")
            )
            .is_err()
        );
    }

    #[test]
    fn empty_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "empty.txt", "\n\n");
        assert!(texts(&db(), "SELECT * FROM read_fwf(?)", &path).is_err());
    }
}
