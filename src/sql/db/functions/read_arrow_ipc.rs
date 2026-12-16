use std::{
    error::Error,
    fs::File,
    sync::{Mutex, PoisonError},
};

use arrow_ipc::reader::FileReader;
use duckdb::{
    arrow::record_batch::RecordBatch,
    core::{DataChunkHandle, LogicalTypeHandle, LogicalTypeId},
    vtab::{
        BindInfo, InitInfo, TableFunctionInfo, VTab, record_batch_to_duckdb_data_chunk,
        to_duckdb_logical_type_for_field,
    },
};

use crate::misc::available_col_name::available_col_name;

pub struct ReadArrowIpc;

pub struct BindData {
    path: String,
    width: usize,
}

pub struct InitData {
    columns: Vec<u64>,
    scan: Mutex<Option<Scan>>,
}

struct Scan {
    reader: FileReader<File>,
    batch: Option<RecordBatch>,
    offset: usize,
}

impl VTab for ReadArrowIpc {
    type BindData = BindData;
    type InitData = InitData;

    fn bind(bind: &BindInfo) -> Result<Self::BindData, Box<dyn Error>> {
        let path = bind.get_parameter(0);
        if path.is_null() {
            return Err("arrow path must not be NULL".into());
        }
        let path = path.to_string();
        let schema = FileReader::try_new(File::open(&path)?, None)?.schema();
        if schema.fields().is_empty() {
            return Err(format!("arrow file {path} has no columns").into());
        }

        let mut taken: Vec<String> = Vec::with_capacity(schema.fields().len());
        for field in schema.fields() {
            let name = available_col_name(field.name(), |name| {
                let name = name.to_lowercase();
                !taken.iter().any(|taken| taken.to_lowercase() == name)
            });
            bind.add_result_column(&name, to_duckdb_logical_type_for_field(field)?);
            taken.push(name);
        }
        Ok(BindData {
            path,
            width: schema.fields().len(),
        })
    }

    fn init(init: &InitInfo) -> Result<Self::InitData, Box<dyn Error>> {
        init.set_max_threads(1);
        Ok(InitData {
            columns: init.get_column_indices(),
            scan: Mutex::new(None),
        })
    }

    fn func(
        func: &TableFunctionInfo<Self>,
        output: &mut DataChunkHandle,
    ) -> Result<(), Box<dyn Error>> {
        let bind = func.get_bind_data();
        let init = func.get_init_data();
        let mut scan = init.scan.lock().unwrap_or_else(PoisonError::into_inner);
        if scan.is_none() {
            let mut projection = Vec::with_capacity(init.columns.len());
            for column in &init.columns {
                let column = usize::try_from(*column)?;
                if column >= bind.width {
                    return Err(format!("arrow column {column} does not exist").into());
                }
                projection.push(column);
            }
            *scan = Some(Scan {
                reader: FileReader::try_new(File::open(&bind.path)?, Some(projection))?,
                batch: None,
                offset: 0,
            });
        }
        let scan = scan.as_mut().ok_or("arrow reader is not open")?;

        loop {
            if let Some(batch) = &scan.batch
                && scan.offset < batch.num_rows()
            {
                let capacity = unsafe { duckdb::ffi::duckdb_vector_size() } as usize;
                let len = capacity.min(batch.num_rows() - scan.offset);
                record_batch_to_duckdb_data_chunk(&batch.slice(scan.offset, len), output)?;
                scan.offset += len;
                return Ok(());
            }
            match scan.reader.next() {
                Some(batch) => {
                    scan.batch = Some(batch?);
                    scan.offset = 0;
                }
                None => {
                    output.set_len(0);
                    return Ok(());
                }
            }
        }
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
    use std::{
        path::{Path, PathBuf},
        sync::Arc,
    };

    use arrow_ipc::{
        CompressionType,
        writer::{FileWriter, IpcWriteOptions},
    };
    use duckdb::arrow::{
        array::{ArrayRef, BooleanArray, Date32Array, Float64Array, Int64Array, StringArray},
        datatypes::{Field, Schema},
        record_batch::RecordBatch,
    };

    use crate::sql::db::{Database, DatabaseConfig, ValueRef};

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn write(dir: &Path, name: &str, batches: &[RecordBatch]) -> PathBuf {
        let path = dir.join(name);
        let mut writer =
            FileWriter::try_new(std::fs::File::create(&path).unwrap(), &batches[0].schema())
                .unwrap();
        for batch in batches {
            writer.write(batch).unwrap();
        }
        writer.finish().unwrap();
        path
    }

    fn batch(columns: Vec<(&str, ArrayRef)>) -> RecordBatch {
        let fields: Vec<Field> = columns
            .iter()
            .map(|(name, array)| Field::new(*name, array.data_type().clone(), true))
            .collect();
        RecordBatch::try_new(
            Arc::new(Schema::new(fields)),
            columns.into_iter().map(|(_, array)| array).collect(),
        )
        .unwrap()
    }

    fn numbers(range: std::ops::Range<i64>) -> RecordBatch {
        batch(vec![(
            "n",
            Arc::new(Int64Array::from(range.collect::<Vec<_>>())),
        )])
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

    fn typed() -> RecordBatch {
        batch(vec![
            ("i", Arc::new(Int64Array::from(vec![Some(1), None]))),
            ("s", Arc::new(StringArray::from(vec![Some("a"), None]))),
            ("f", Arc::new(Float64Array::from(vec![1.5, 2.5]))),
            ("b", Arc::new(BooleanArray::from(vec![true, false]))),
            ("d", Arc::new(Date32Array::from(vec![19723, 0]))),
        ])
    }

    #[test]
    fn column_types_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "typed.arrow", &[typed()]);
        assert_eq!(
            texts(
                "SELECT string_agg(column_name || ':' || column_type, ',') \
                 FROM (DESCRIBE SELECT * FROM read_arrow_ipc(?))",
                &path
            ),
            strings(&["i:BIGINT,s:VARCHAR,f:DOUBLE,b:BOOLEAN,d:DATE"])
        );
    }

    #[test]
    fn values_and_nulls_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "values.arrow", &[typed()]);
        assert_eq!(
            texts(
                "SELECT concat_ws('|', coalesce(i::VARCHAR, 'NULL'), coalesce(s, 'NULL'), f, b, d) \
                 FROM read_arrow_ipc(?)",
                &path
            ),
            strings(&["1|a|1.5|true|2024-01-01", "NULL|NULL|2.5|false|1970-01-01"])
        );
    }

    #[test]
    fn projection_returns_columns_in_query_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "proj.arrow", &[typed()]);
        assert_eq!(
            texts(
                "SELECT d::VARCHAR || '|' || f::VARCHAR FROM read_arrow_ipc(?) WHERE b",
                &path
            ),
            strings(&["2024-01-01|1.5"])
        );
        assert_eq!(
            texts("SELECT count(*)::VARCHAR FROM read_arrow_ipc(?)", &path),
            strings(&["2"])
        );
    }

    #[test]
    fn compressed_files_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let batch = numbers(0..10_000);
        let plain = write(dir.path(), "plain.arrow", std::slice::from_ref(&batch));
        let size = |path: &Path| std::fs::metadata(path).unwrap().len();
        for (name, compression) in [
            ("lz4.feather", CompressionType::LZ4_FRAME),
            ("zstd.feather", CompressionType::ZSTD),
        ] {
            let path = dir.path().join(name);
            let options = IpcWriteOptions::default()
                .try_with_compression(Some(compression))
                .unwrap();
            let file = std::fs::File::create(&path).unwrap();
            let mut writer =
                FileWriter::try_new_with_options(file, &batch.schema(), options).unwrap();
            writer.write(&batch).unwrap();
            writer.finish().unwrap();
            assert!(size(&path) < size(&plain), "{name} is not compressed");
            assert_eq!(
                texts(
                    "SELECT count(*)::VARCHAR || ' ' || sum(n)::VARCHAR FROM read_arrow_ipc(?)",
                    &path
                ),
                strings(&["10000 49995000"]),
                "{name}"
            );
        }
    }

    #[test]
    fn large_batches_are_split_into_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "large.arrow", &[numbers(0..5000)]);
        assert_eq!(
            texts(
                "SELECT count(*)::VARCHAR || ' ' || sum(n)::VARCHAR FROM read_arrow_ipc(?)",
                &path
            ),
            strings(&["5000 12497500"])
        );
    }

    #[test]
    fn many_batches_and_empty_batches_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "many.arrow",
            &[
                numbers(0..3),
                numbers(3..3),
                numbers(3..2049),
                numbers(2049..2050),
            ],
        );
        assert_eq!(
            texts(
                "SELECT count(*)::VARCHAR || ' ' || max(n)::VARCHAR FROM read_arrow_ipc(?)",
                &path
            ),
            strings(&["2050 2049"])
        );
    }

    #[test]
    fn case_colliding_names_get_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "case.arrow",
            &[batch(vec![
                ("a", Arc::new(Int64Array::from(vec![1]))),
                ("A", Arc::new(Int64Array::from(vec![2]))),
            ])],
        );
        assert_eq!(
            texts(
                "SELECT string_agg(column_name, ',') FROM (DESCRIBE SELECT * FROM read_arrow_ipc(?))",
                &path
            ),
            strings(&["a,A_2"])
        );
    }

    #[test]
    fn non_arrow_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake.arrow");
        std::fs::write(&path, "not an arrow file").unwrap();
        assert!(texts("SELECT * FROM read_arrow_ipc(?)", &path).is_err());
    }

    #[test]
    fn missing_files_fail() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            texts(
                "SELECT * FROM read_arrow_ipc(?)",
                &dir.path().join("missing.arrow")
            )
            .is_err()
        );
    }

    #[test]
    fn null_paths_fail() {
        let db = db();
        let mut stmt = db.prepare("SELECT * FROM read_arrow_ipc(?)").unwrap();
        let err = stmt.query([Option::<String>::None]).err().unwrap();
        assert!(err.to_string().contains("must not be NULL"), "{err}");
    }

    #[test]
    fn list_columns_are_supported() {
        let dir = tempfile::tempdir().unwrap();
        let list = duckdb::arrow::array::ListArray::from_iter_primitive::<
            duckdb::arrow::datatypes::Int64Type,
            _,
            _,
        >(vec![Some(vec![Some(1), Some(2)]), None]);
        let path = write(
            dir.path(),
            "list.arrow",
            &[batch(vec![("l", Arc::new(list) as ArrayRef)])],
        );
        assert_eq!(
            texts(
                "SELECT coalesce(l::VARCHAR, 'NULL') FROM read_arrow_ipc(?)",
                &path
            ),
            strings(&["[1, 2]", "NULL"])
        );
    }
}
