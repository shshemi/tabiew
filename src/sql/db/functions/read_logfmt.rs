use std::{
    error::Error,
    fs::File,
    io::{BufRead, BufReader, Lines},
    sync::{Mutex, PoisonError},
};

use duckdb::{
    core::{DataChunkHandle, Inserter, LogicalTypeHandle, LogicalTypeId},
    vtab::{BindInfo, InitInfo, TableFunctionInfo, VTab},
};
use indexmap::IndexSet;
use logfmt_zerocopy::Logfmt;

use crate::misc::available_col_name::available_col_name;

pub struct ReadLogfmt;

pub struct BindData {
    path: String,
    keys: IndexSet<String>,
}

pub struct InitData {
    columns: Vec<u64>,
    lines: Mutex<Option<Lines<BufReader<File>>>>,
}

impl VTab for ReadLogfmt {
    type BindData = BindData;
    type InitData = InitData;

    fn bind(bind: &BindInfo) -> Result<Self::BindData, Box<dyn Error>> {
        let path = bind.get_parameter(0);
        if path.is_null() {
            return Err("logfmt path must not be NULL".into());
        }
        let path = path.to_string();
        let mut keys = IndexSet::new();
        for line in BufReader::new(File::open(&path)?).lines() {
            for (key, _) in line?.logfmt() {
                if !keys.contains(key) {
                    keys.insert(key.to_owned());
                }
            }
        }
        if keys.is_empty() {
            return Err(format!("no logfmt keys found in {path}").into());
        }
        let mut names: Vec<String> = Vec::with_capacity(keys.len());
        for key in &keys {
            let name = available_col_name(key, |name| {
                let name = name.to_lowercase();
                !names.iter().any(|taken| taken.to_lowercase() == name)
            });
            bind.add_result_column(&name, LogicalTypeId::Varchar.into());
            names.push(name);
        }
        Ok(BindData { path, keys })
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
        let mut outputs = vec![None; bind.keys.len()];
        for (out, column) in init.columns.iter().enumerate() {
            if let Some(slot) = usize::try_from(*column)
                .ok()
                .and_then(|column| outputs.get_mut(column))
            {
                *slot = Some(out);
            }
        }
        let mut lines = init.lines.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.is_none() {
            *lines = Some(BufReader::new(File::open(&bind.path)?).lines());
        }
        let lines = lines.as_mut().ok_or("logfmt reader is not open")?;

        let capacity = unsafe { duckdb::ffi::duckdb_vector_size() } as usize;
        let mut rows = Vec::with_capacity(capacity);
        while rows.len() < capacity {
            let Some(line) = lines.next() else {
                break;
            };
            let line = line?;
            let mut row = vec![None; init.columns.len()];
            for (key, value) in line.logfmt() {
                if let Some(out) = bind.keys.get_index_of(key).and_then(|idx| outputs[idx]) {
                    row[out] = Some(value.to_owned());
                }
            }
            rows.push(row);
        }

        for (out, column) in init.columns.iter().enumerate() {
            if usize::try_from(*column).map_or(true, |column| column >= bind.keys.len()) {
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

    fn texts(db: &Database, sql: &str, path: &Path) -> Vec<String> {
        let mut stmt = db.prepare(sql).unwrap();
        let mut rows = stmt.query([path.to_str().unwrap()]).unwrap();
        let mut texts = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            texts.push(match row.get_ref(0).unwrap() {
                ValueRef::Null => "NULL".to_owned(),
                ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                other => panic!("expected text, got {other:?}"),
            });
        }
        texts
    }

    #[test]
    fn columns_are_the_union_of_keys_in_first_seen_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "union.log", "a=1\nb=2 a=3\nc=4\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT string_agg(column_name || ':' || column_type, ',') \
                 FROM (DESCRIBE SELECT * FROM read_logfmt(?))",
                &path
            ),
            ["a:VARCHAR,b:VARCHAR,c:VARCHAR"]
        );
    }

    #[test]
    fn lines_become_rows_with_nulls_for_missing_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "app.log",
            "level=info msg=started\nlevel=warn\nmsg=\"disk almost full\"\n",
        );
        assert_eq!(
            texts(
                &db(),
                "SELECT coalesce(level, 'NULL') || '|' || coalesce(msg, 'NULL') FROM read_logfmt(?)",
                &path
            ),
            ["info|started", "warn|NULL", "NULL|disk almost full"]
        );
    }

    #[test]
    fn repeated_keys_keep_the_last_value() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "repeat.log", "a=1 a=2\n");
        assert_eq!(texts(&db(), "SELECT a FROM read_logfmt(?)", &path), ["2"]);
    }

    #[test]
    fn empty_lines_are_empty_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "gaps.log", "a=1\n\na=2\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT coalesce(a, 'NULL') FROM read_logfmt(?)",
                &path
            ),
            ["1", "NULL", "2"]
        );
    }

    #[test]
    fn files_larger_than_a_chunk_are_streamed() {
        let dir = tempfile::tempdir().unwrap();
        let contents: String = (0..5000).map(|n| format!("n={n}\n")).collect();
        let path = write(dir.path(), "big.log", &contents);
        assert_eq!(
            texts(
                &db(),
                "SELECT count(*)::VARCHAR || ' ' || max(n::INTEGER)::VARCHAR FROM read_logfmt(?)",
                &path
            ),
            ["5000 4999"]
        );
    }

    #[test]
    fn projected_columns_are_returned_in_query_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "wide.log",
            "a=1 b=2 c=3
c=6 a=4
",
        );
        assert_eq!(
            texts(
                &db(),
                "SELECT c || '|' || a || '|' || coalesce(b, 'NULL') FROM read_logfmt(?)",
                &path
            ),
            ["3|1|2", "6|4|NULL"]
        );
        assert_eq!(
            texts(&db(), "SELECT c FROM read_logfmt(?)", &path),
            ["3", "6"]
        );
    }

    #[test]
    fn filters_on_unselected_columns_work() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "filter.log",
            "a=1 b=x
a=2 b=y
",
        );
        assert_eq!(
            texts(&db(), "SELECT a FROM read_logfmt(?) WHERE b = 'y'", &path),
            ["2"]
        );
    }

    #[test]
    fn count_needs_no_columns() {
        let dir = tempfile::tempdir().unwrap();
        let contents: String = (0..3000).map(|n| format!("n={n}\n")).collect();
        let path = write(dir.path(), "count.log", &contents);
        assert_eq!(
            texts(&db(), "SELECT count(*)::VARCHAR FROM read_logfmt(?)", &path),
            ["3000"]
        );
    }

    #[test]
    fn keys_differing_only_in_case_get_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "case.log", "Level=a level=b LEVEL=c\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT string_agg(column_name, ',') FROM (DESCRIBE SELECT * FROM read_logfmt(?))",
                &path
            ),
            ["Level,level_2,LEVEL_3"]
        );
        assert_eq!(
            texts(
                &db(),
                "SELECT \"Level\" || level_2 || \"LEVEL_3\" FROM read_logfmt(?)",
                &path
            ),
            ["abc"]
        );
    }

    #[test]
    fn renamed_keys_do_not_clash_with_existing_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "clash.log", "a=1 a_2=2 A=3\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT string_agg(column_name, ',') FROM (DESCRIBE SELECT * FROM read_logfmt(?))",
                &path
            ),
            ["a,a_2,A_3"]
        );
    }

    #[test]
    fn null_paths_fail() {
        let db = db();
        let mut stmt = db.prepare("SELECT * FROM read_logfmt(?)").unwrap();
        let err = stmt.query([Option::<String>::None]).err().unwrap();
        assert!(err.to_string().contains("must not be NULL"), "{err}");
        assert!(db.prepare("SELECT * FROM read_logfmt(NULL)").is_err());
    }

    #[test]
    fn chunk_boundaries_lose_no_rows() {
        let dir = tempfile::tempdir().unwrap();
        for count in [2047, 2048, 2049, 4096] {
            let contents: String = (0..count).map(|n| format!("n={n}\n")).collect();
            let path = write(dir.path(), &format!("edge_{count}.log"), &contents);
            assert_eq!(
                texts(
                    &db(),
                    "SELECT count(*)::VARCHAR || ' ' || max(n::INTEGER)::VARCHAR FROM read_logfmt(?)",
                    &path
                ),
                [format!("{count} {}", count - 1)]
            );
        }
    }

    #[test]
    fn crlf_line_endings_are_stripped() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "crlf.log", "a=1 b=x\r\na=2 b=y\r\n");
        assert_eq!(
            texts(&db(), "SELECT a || b FROM read_logfmt(?)", &path),
            ["1x", "2y"]
        );
    }

    #[test]
    fn value_forms() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "forms.log",
            "empty= quoted=\"two words\" equals=1=2\n",
        );
        assert_eq!(
            texts(
                &db(),
                "SELECT '[' || empty || '][' || quoted || '][' || equals || ']' FROM read_logfmt(?)",
                &path
            ),
            ["[][two words][1=2]"]
        );
    }

    #[test]
    fn self_joins_scan_independently() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "self.log", "a=1\na=2\n");
        assert_eq!(
            texts(
                &db(),
                "SELECT x.a || y.a FROM read_logfmt(?) x, read_logfmt($1) y ORDER BY 1",
                &path
            ),
            ["11", "12", "21", "22"]
        );
    }

    #[test]
    fn prepared_statements_can_run_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "again.log", "a=1\na=2\n");
        let db = db();
        let mut stmt = db
            .prepare("SELECT count(*)::VARCHAR FROM read_logfmt(?)")
            .unwrap();
        for _ in 0..2 {
            let mut rows = stmt.query([path.to_str().unwrap()]).unwrap();
            let row = rows.next().unwrap().unwrap();
            assert!(matches!(row.get_ref(0).unwrap(), ValueRef::Text(b"2")));
        }
    }

    #[test]
    fn non_utf8_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.log");
        std::fs::write(&path, b"a=\xff\xfe\n").unwrap();
        let db = db();
        let mut stmt = db.prepare("SELECT * FROM read_logfmt(?)").unwrap();
        let err = stmt.query([path.to_str().unwrap()]).err().unwrap();
        assert!(err.to_string().contains("UTF-8"), "{err}");
    }

    #[test]
    fn files_without_keys_fail() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "empty.log", "\n\n");
        let db = db();
        let mut stmt = db.prepare("SELECT * FROM read_logfmt(?)").unwrap();
        assert!(stmt.query([path.to_str().unwrap()]).is_err());
    }

    #[test]
    fn missing_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.log");
        let db = db();
        let mut stmt = db.prepare("SELECT * FROM read_logfmt(?)").unwrap();
        assert!(stmt.query([path.to_str().unwrap()]).is_err());
    }
}
