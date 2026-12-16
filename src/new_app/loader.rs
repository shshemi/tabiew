use std::{
    io::{IsTerminal, stdin},
    path::Path,
};

use anyhow::{anyhow, bail};
use indexmap::IndexMap;
use itertools::Itertools;

use crate::{
    AppResult,
    args::{Args, Format, Type},
    net::remote_file::RemoteFile,
    new_tui::{
        pane::{Pane, TableDescription},
        popups::importers::{Import, Source, import_job::ImportJob},
    },
    sql::{
        self, Query,
        ops::{
            extensions::{self, Extension, Install, IsInstalled, Token},
            fetchers::db_schema::Table,
            importers,
        },
        queries::Slice,
    },
};

pub fn load(args: &Args) -> AppResult<Vec<Pane>> {
    let mut panes = Vec::new();
    for tables in same_columns(import_all(args, &args.multiparts)?) {
        panes.push(pane(args, &tables)?);
    }
    for table in import_all(args, &args.sources)? {
        panes.push(pane(args, &[table])?);
    }
    if panes.is_empty() && !stdin().is_terminal() {
        for table in import(args, &Source::Stdin)? {
            panes.push(pane(args, &[table])?);
        }
    }
    Ok(panes)
}

fn pane(args: &Args, tables: &[Table]) -> AppResult<Pane> {
    let name = tables.first().map(Table::name).unwrap_or_default();
    Ok(Pane::new(
        rows(args, tables)?,
        TableDescription::Table(name.to_owned()),
    ))
}

fn rows(args: &Args, tables: &[Table]) -> AppResult<Query> {
    let parts = tables
        .iter()
        .map(|table| match args.max_rows {
            Some(max_rows) => Slice::new()
                .with_limit(u64::try_from(max_rows)?)
                .build(&table.query()?),
            None => table.query(),
        })
        .collect::<AppResult<Vec<_>>>()?;
    Query::new(
        &parts
            .iter()
            .map(|part| format!("SELECT * FROM ({})", part.as_str()))
            .join(" UNION ALL "),
    )
}

fn same_columns(tables: Vec<Table>) -> Vec<Vec<Table>> {
    let mut groups = IndexMap::<Vec<(String, String)>, Vec<Table>>::new();
    for table in tables {
        let columns = table
            .columns()
            .iter()
            .map(|column| (column.name().to_owned(), column.dtype().to_owned()))
            .collect();
        groups.entry(columns).or_default().push(table);
    }
    groups.into_values().collect()
}

fn import_all(args: &Args, sources: &[String]) -> AppResult<Vec<Table>> {
    let mut tables = Vec::new();
    for source in sources {
        let imported =
            import(args, &source.parse()?).map_err(|err| anyhow!("{source}: {err:#}"))?;
        tables.extend(imported);
    }
    Ok(tables)
}

fn import(args: &Args, source: &Source) -> AppResult<Vec<Table>> {
    match source {
        Source::Stdin => run(&importer(args, Path::new(""))?, &sql::temp_path()?),
        Source::File(path) => run(&importer(args, path)?, path),
        Source::Url(url) => {
            let file = RemoteFile::new(url.to_owned()).wait()?;
            let import = importer(args, file.path())?;
            let tables = run(&import, file.path())?;
            if import.attaches_file() {
                file.keep();
            }
            Ok(tables)
        }
    }
}

fn run(import: &Import, path: &Path) -> AppResult<Vec<Table>> {
    let job = ImportJob::new(import, path, path.to_string_lossy().into_owned());
    Ok(job.wait()?.tables().to_vec())
}

fn importer(args: &Args, path: &Path) -> AppResult<Import> {
    let format = args.format.clone().unwrap_or_else(|| {
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("tsv") => Format::Tsv,
            Some("parquet" | "pqt") => Format::Parquet,
            Some("json") => Format::Json,
            Some("jsonl") => Format::Jsonl,
            Some("arrow") => Format::Arrow,
            Some("avro") => Format::Avro,
            Some("fwf") => Format::Fwf,
            Some("db" | "sqlite") => Format::Sqlite,
            Some("xls" | "xlsx" | "xlsm" | "xlsb") => Format::Excel,
            Some("html" | "htm") => Format::Html,
            Some("md" | "markdown") => Format::Markdown,
            Some(_) | None => Format::Csv,
        }
    });
    Ok(match format {
        Format::Dsv | Format::Csv => csv(args, args.separator),
        Format::Tsv => csv(args, '\t'),
        Format::Parquet => {
            let importer = importers::Parquet::new(token::<extensions::Parquet>()?);
            Import::new(move |path| importer.run(path))
        }
        Format::Json => json(args, importers::JsonFormat::Auto)?,
        Format::Jsonl => json(args, importers::JsonFormat::NewlineDelimited)?,
        Format::Arrow => Import::new(|path| importers::Arrow::new().run(path)),
        Format::Avro => {
            let importer = importers::Avro::new(token::<extensions::Avro>()?);
            Import::new(move |path| importer.run(path))
        }
        Format::Fwf => fwf(args)?,
        Format::Sqlite => {
            if args.sqlite_key.is_some() {
                bail!("encrypted SQLite files are not supported")
            }
            let importer = importers::Sqlite::new(token::<extensions::SqliteScanner>()?);
            Import::new(move |path| importer.run(path)).with_attached_file()
        }
        Format::Excel => {
            let importer = importers::Excel::new(token::<extensions::Excel>()?);
            Import::new(move |path| importer.run(path))
        }
        Format::Logfmt => Import::new(|path| importers::Logfmt::new().run(path)),
        Format::Html => Import::new(|path| importers::Html::new().run(path)),
        Format::Markdown => Import::new(|path| importers::Markdown::new().run(path)),
    })
}

fn csv(args: &Args, separator: char) -> Import {
    let importer = importers::Csv::new()
        .with_delim(separator)
        .with_quote(args.quote_char)
        .with_header(!args.no_header)
        .with_ignore_errors(args.ignore_errors);
    let importer = match args.truncate_ragged_lines {
        true => importer.with_strict_mode(false).with_null_padding(true),
        false => importer,
    };
    let importer = match (args.no_type_inference, type_candidates(args)) {
        (true, _) => importer.with_all_varchar(true),
        (false, Some(types)) => importer.with_auto_type_candidates(types),
        (false, None) => importer,
    };
    Import::new(move |path| importer.run(path))
}

fn type_candidates(args: &Args) -> Option<Vec<String>> {
    args.infer_types
        .inner()
        .iter()
        .map(|dtype| match dtype {
            Type::All => None,
            Type::Int => Some("BIGINT"),
            Type::Float => Some("DOUBLE"),
            Type::Boolean => Some("BOOLEAN"),
            Type::Date => Some("DATE"),
            Type::Datetime => Some("TIMESTAMP"),
        })
        .chain([Some("VARCHAR")])
        .map(|dtype| dtype.map(str::to_owned))
        .collect()
}

fn json(args: &Args, format: importers::JsonFormat) -> AppResult<Import> {
    let importer = importers::Json::new(token::<extensions::Json>()?).with_format(format);
    let importer = match args.ignore_errors {
        true => importer.with_ignore_errors(true),
        false => importer,
    };
    Ok(Import::new(move |path| importer.run(path)))
}

fn fwf(args: &Args) -> AppResult<Import> {
    let importer = importers::Fwf::new()
        .with_header(!args.no_header)
        .with_separator_length(u64::try_from(args.separator_length)?)
        .with_flexible_width(!args.no_flexible_width);
    let widths = args
        .widths
        .split(',')
        .map(str::trim)
        .filter(|width| !width.is_empty())
        .map(str::parse)
        .collect::<Result<Vec<u64>, _>>()?;
    let importer = match widths.is_empty() {
        true => importer,
        false => importer.with_widths(widths),
    };
    Ok(Import::new(move |path| importer.run(path)))
}

fn token<E: Extension>() -> AppResult<Token<E>> {
    if let Some(token) = IsInstalled::new().run().recv_blocking()? {
        return Ok(token);
    }
    confirm_download(E::as_sql())?;
    Install::new().run::<E>().recv_blocking()?;
    IsInstalled::new()
        .run()
        .recv_blocking()?
        .ok_or_else(|| anyhow!("the '{}' extension could not be installed", E::as_sql()))
}

fn confirm_download(extension: &str) -> AppResult<()> {
    let needed = format!("DuckDB's '{extension}' extension is needed");
    if !stdin().is_terminal() {
        bail!("{needed}, but it is not installed");
    }
    eprint!("{needed}. Download it? [y/N] ");
    let mut answer = String::new();
    stdin().read_line(&mut answer)?;
    match answer.trim().eq_ignore_ascii_case("y") {
        true => Ok(()),
        false => bail!("{needed}"),
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::sql::ops::fetchers::table_slice;

    fn write(dir: &Path, name: &str, content: &str) -> String {
        let path = dir.join(name);
        std::fs::write(&path, content).unwrap();
        path.to_str().unwrap().to_owned()
    }

    fn loaded(args: &[&str]) -> AppResult<Vec<(String, Vec<String>)>> {
        load(&Args::parse_from([&["tw"], args].concat()))?
            .into_iter()
            .map(|pane| {
                let query = pane.table().query().clone();
                let slice = table_slice::Fetcher::new(query).run().recv_blocking()?;
                let cells = slice
                    .positions()
                    .filter_map(|(row, col)| slice.get(row, col))
                    .map(str::to_owned)
                    .collect();
                Ok((pane.title().to_owned(), cells))
            })
            .collect()
    }

    fn cells(name: &str, cells: &[&str]) -> (String, Vec<String>) {
        (
            name.to_owned(),
            cells.iter().map(|cell| (*cell).to_owned()).collect(),
        )
    }

    #[test]
    fn every_source_gets_a_pane() {
        let dir = tempfile::tempdir().unwrap();
        let csv = write(dir.path(), "loader_a.csv", "a,b\n1,x\n2,y\n");
        let tsv = write(dir.path(), "loader_b.tsv", "c\td\n3\tz\n");
        let json = write(dir.path(), "loader_c.json", r#"[{"e": 4}]"#);
        assert_eq!(
            loaded(&[&csv, &tsv, &json]).unwrap(),
            [
                cells("loader_a", &["1", "x", "2", "y"]),
                cells("loader_b", &["3", "z"]),
                cells("loader_c", &["4"]),
            ]
        );
    }

    #[test]
    fn csv_options_are_followed() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "loader_options.csv", "1;'a;b'\n2;c\n3;d\n");
        assert_eq!(
            loaded(&[
                "--separator",
                ";",
                "--quote-char",
                "'",
                "--no-header",
                "--max-rows",
                "2",
                &path
            ])
            .unwrap(),
            [cells("loader_options", &["1", "a;b", "2", "c"])]
        );
    }

    #[test]
    fn only_the_wanted_types_are_inferred() {
        let dir = tempfile::tempdir().unwrap();
        let content = "n,d\n1,2024-01-02\n";
        let types = |name: &str, args: &[&str]| {
            let path = write(dir.path(), name, content);
            let args = [&["tw"], args, &[path.as_str()]].concat();
            let args = Args::parse_from(args);
            import_all(&args, &args.sources).unwrap()[0]
                .columns()
                .iter()
                .map(|column| column.dtype().to_owned())
                .collect_vec()
        };
        assert_eq!(types("loader_default.csv", &[]), ["BIGINT", "VARCHAR"]);
        assert_eq!(
            types("loader_none.csv", &["--no-type-inference"]),
            ["VARCHAR", "VARCHAR"]
        );
        assert_eq!(
            types("loader_all.csv", &["--infer-types", "all"]),
            ["BIGINT", "DATE"]
        );
    }

    #[test]
    fn parts_with_the_same_columns_are_joined() {
        let dir = tempfile::tempdir().unwrap();
        let first = write(dir.path(), "loader_part_1.csv", "a\n1\n2\n");
        let other = write(dir.path(), "loader_part_2.csv", "b\n9\n");
        let second = write(dir.path(), "loader_part_3.csv", "a\n3\n");
        assert_eq!(
            loaded(&["--multiparts", &first, &other, &second]).unwrap(),
            [
                cells("loader_part_1", &["1", "2", "3"]),
                cells("loader_part_2", &["9"]),
            ]
        );
    }

    #[test]
    fn errors_name_the_source() {
        let err = loaded(&["/nonexistent/tabiew/loader.csv"]).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("/nonexistent/tabiew/loader.csv: "),
            "{err}"
        );
        assert!(loaded(&["ftp://example.org/a.csv"]).is_err());
    }
}
