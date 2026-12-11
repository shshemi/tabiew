use std::sync::{Mutex, OnceLock};

use anyhow::anyhow;

use crate::{
    AppResult,
    sql::db::{Database, DatabaseConfig, ValueRef},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    sql: String,
}

impl Query {
    pub fn new(sql: impl Into<String>) -> AppResult<Self> {
        Ok(Self {
            sql: validate(&sql.into())?,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.sql
    }
}

fn validate(sql: &str) -> AppResult<String> {
    static VALIDATOR: OnceLock<Mutex<Database>> = OnceLock::new();
    let db = VALIDATOR
        .get_or_init(|| Mutex::new(DatabaseConfig::default().open_in_memory().unwrap()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut stmt = db.prepare(
        "SELECT j->>'error_message', json_array_length(j->'statements'), \
         CASE WHEN json_array_length(j->'statements') = 1 THEN json_deserialize_sql(j) END \
         FROM (SELECT json_serialize_sql(?)::JSON AS j)",
    )?;
    let mut rows = stmt.query([sql])?;
    let row = rows
        .next()?
        .ok_or_else(|| anyhow!("query validation returned no rows"))?;
    match (row.get_ref(0)?, row.get_ref(1)?, row.get_ref(2)?) {
        (ValueRef::Null, ValueRef::UBigInt(1), ValueRef::Text(canonical)) => {
            Ok(String::from_utf8_lossy(canonical).into_owned())
        }
        (ValueRef::Null, ValueRef::UBigInt(0), _) => Err(anyhow!("query is empty")),
        (ValueRef::Null, ValueRef::UBigInt(count), _) => {
            Err(anyhow!("expected a single statement, found {count}"))
        }
        (ValueRef::Text(message), _, _) => Err(anyhow!("{}", String::from_utf8_lossy(message))),
        other => Err(anyhow!("unexpected query validation result: {other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;
    use crate::sql::db::Value;

    const FIXTURE: &str = "CREATE TABLE t (a INTEGER, s VARCHAR, g INTEGER, x DOUBLE, d DATE);\nINSERT INTO t VALUES (2, 'b', 0, 1.5, DATE '2024-01-02'), (1, 'a', 1, NULL, DATE '2024-03-04'), (3, NULL, 1, -2.25, NULL);\nCREATE TABLE u (a INTEGER, b INTEGER);\nINSERT INTO u VALUES (1, 10), (2, 20), (4, 40);\nCREATE TABLE n (id INTEGER, l INTEGER[], st STRUCT(k INTEGER, v VARCHAR), m MAP(VARCHAR, INTEGER), j JSON);\nINSERT INTO n VALUES (1, [1, 2, 3], {'k': 1, 'v': 'x'}, MAP {'a': 1}, '{\"p\": {\"q\": 7}}'), (2, [], {'k': 2, 'v': NULL}, MAP {}, '[1, 2]');\nCREATE TABLE \"Mixed Case\" (\"Col One\" INTEGER, \"select\" VARCHAR);\nINSERT INTO \"Mixed Case\" VALUES (1, 'kw');\nCOPY (SELECT * FROM u) TO '{dir}/data.parquet' (FORMAT parquet);";

    const FILES: [(&str, &str); 5] = [
        ("semi.csv", "a;b\n1;x\n2;y\n"),
        ("plain.csv", "n,s\n1,p\n2,q\n"),
        (
            "rows.json",
            "{\"k\": 1, \"v\": \"x\"}\n{\"k\": 2, \"v\": null}\n",
        ),
        ("fixed.txt", "aaabbb\n1  x  \n2  y  \n"),
        ("log.txt", "a=1 b=x\na=2 b=y\n"),
    ];

    const SUITE: [&str; 144] = [
        "SELECT 1 AS a",
        "SELECT a, s FROM t ORDER BY a",
        "SELECT * FROM t ORDER BY a",
        "SELECT * FROM t",
        "TABLE u",
        "FROM t SELECT a ORDER BY a",
        "FROM t ORDER BY a",
        "SELECT a + 1, a * 2.5, -a, a // 2, a % 2, 2 ** 3, a / 2 FROM t ORDER BY a",
        "SELECT count(*), count(s), count(DISTINCT g), sum(a), avg(x), min(d), max(s) FROM t",
        "SELECT g, count(*) AS c FROM t GROUP BY g ORDER BY g",
        "SELECT g, count(*) FROM t GROUP BY ALL ORDER BY ALL",
        "SELECT g, sum(a) FROM t GROUP BY g HAVING sum(a) > 2 ORDER BY g",
        "SELECT g, s, count(*) FROM t GROUP BY GROUPING SETS ((g), (s), ()) ORDER BY ALL",
        "SELECT g, count(*) FROM t GROUP BY ROLLUP (g) ORDER BY ALL",
        "SELECT g, s, count(*) FROM t GROUP BY CUBE (g, s) ORDER BY ALL",
        "SELECT count(*) FILTER (WHERE g = 1) AS c, sum(a) FILTER (a > 1) AS f FROM t",
        "SELECT string_agg(s, ',' ORDER BY a DESC) AS x, list(a ORDER BY a) AS l, arg_max(s, a) AS m FROM t",
        "SELECT a, row_number() OVER (ORDER BY a) AS rn, sum(a) OVER (PARTITION BY g ORDER BY a ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) AS w FROM t ORDER BY a",
        "SELECT a, lag(a) OVER w AS p, lead(a, 1, 0) OVER w AS n FROM t WINDOW w AS (ORDER BY a) ORDER BY a",
        "SELECT a, rank() OVER (PARTITION BY g ORDER BY a DESC) AS r FROM t QUALIFY r = 1 ORDER BY a",
        "SELECT * FROM t QUALIFY row_number() OVER (ORDER BY a DESC) <= 2 ORDER BY a",
        "SELECT a, sum(a) OVER () AS total, count(*) OVER (PARTITION BY g) AS pc FROM t ORDER BY a",
        "SELECT a, first_value(s) OVER (ORDER BY a RANGE BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) AS f FROM t ORDER BY a",
        "SELECT DISTINCT g FROM t ORDER BY g",
        "SELECT DISTINCT ON (g) g, a FROM t ORDER BY g, a DESC",
        "SELECT a FROM t ORDER BY a DESC NULLS FIRST LIMIT 2 OFFSET 1",
        "SELECT s FROM t ORDER BY s NULLS FIRST",
        "SELECT a, s FROM t ORDER BY s DESC, a ASC",
        "SELECT a FROM t ORDER BY a LIMIT 50%",
        "SELECT a FROM t ORDER BY a LIMIT 1 + 1",
        "SELECT s FROM t ORDER BY s COLLATE NOCASE NULLS LAST",
        "SELECT #1, #2 FROM t ORDER BY 1",
        "SELECT * EXCLUDE (x, d) FROM t ORDER BY a",
        "SELECT * REPLACE (a * 10 AS a) FROM t ORDER BY a",
        "SELECT * RENAME (a AS z) FROM t ORDER BY z",
        "SELECT COLUMNS('^[as]$') FROM t ORDER BY a",
        "SELECT COLUMNS(lambda c: c LIKE '%a%') FROM t ORDER BY a",
        "SELECT max(COLUMNS(* EXCLUDE (d))) FROM t",
        "SELECT t.* FROM t ORDER BY a",
        "SELECT a AS \"order\" FROM t ORDER BY \"order\"",
        "SELECT CASE WHEN a > 1 THEN 'big' WHEN a = 1 THEN 'one' ELSE 'none' END AS c, CASE g WHEN 0 THEN 'zero' ELSE 'other' END AS k FROM t ORDER BY a",
        "SELECT coalesce(s, '?') AS s, nullif(g, 0) AS g, ifnull(x, 0) AS x FROM t ORDER BY a",
        "SELECT if(a > 1, 'y', 'n') AS i, greatest(a, g) AS gr, least(a, g) AS le, a::BOOLEAN AS b FROM t ORDER BY a",
        "SELECT a BETWEEN 1 AND 2 AS b, a NOT BETWEEN 1 AND 2 AS nb, s IS NULL AS n, s IS NOT NULL AS nn, a IN (1, 3) AS i, a NOT IN (1, 3) AS ni FROM t ORDER BY a",
        "SELECT s LIKE 'a%' AS l, s ILIKE 'A%' AS il, s NOT LIKE '%b' AS nl, s SIMILAR TO '[ab]' AS st, s GLOB 'a*' AS gl, regexp_matches(s, '^b') AS rm FROM t ORDER BY a",
        "SELECT * FROM t WHERE s LIKE 'a%' ESCAPE '\\' ORDER BY a",
        "SELECT a IS DISTINCT FROM 2 AS d, a IS NOT DISTINCT FROM 2 AS nd FROM t ORDER BY a",
        "SELECT * FROM t WHERE (s = 'a' OR g = 0) AND NOT (a > 2) ORDER BY a",
        "SELECT a FROM t WHERE s IS NULL OR s <> 'b' ORDER BY a",
        "SELECT a FROM t WHERE list_contains(['a', 'b'], s) ORDER BY a",
        "SELECT count(*) AS c FROM t WHERE true",
        "SELECT a::VARCHAR AS v, CAST(a AS DOUBLE) AS d, TRY_CAST(s AS INTEGER) AS t, '42'::INTEGER + 1 AS i, 1.5::DECIMAL(4, 1) AS dec FROM t ORDER BY a",
        "SELECT DATE '2024-01-02' + INTERVAL 1 DAY AS d1, TIMESTAMP '2024-01-02 03:04:05' AS ts, INTERVAL '1 day 2 hours' AS i, d + 1 AS d2, date_trunc('month', d) AS m FROM t ORDER BY a",
        "SELECT strftime(d, '%Y/%m') AS f, year(d) AS y, extract(month FROM d) AS m FROM t ORDER BY a",
        "SELECT * FROM t WHERE d > DATE '2024-01-01' AND d < '2024-12-31'::DATE ORDER BY a",
        "SELECT epoch_ms(0) AS e, make_date(2024, 1, 2) AS m, current_date IS NOT NULL AS c",
        "SELECT 0.1 + 0.2 AS dec, 1e3 AS sci, 1_000 AS us",
        "SELECT s || '!' AS e, concat(s, a) AS c, upper(s) AS u, length(s) AS l, substring(s, 1, 1) AS sub, trim('  x  ') AS tr, replace(s, 'a', 'z') AS r FROM t ORDER BY a",
        "SELECT round(x, 1) AS r, abs(x) AS ab, floor(x) AS f, x::INTEGER AS i FROM t ORDER BY a",
        "SELECT [1, 2, 3] AS l, [1, 2, 3][2] AS e, [1, 2, 3][2:3] AS sl, 'hello'[2:3] AS ss, {'k': 1, 'v': 'x'} AS st, MAP {'a': 1} AS m",
        "SELECT l, st.k, st['v'], m['a'], len(l) FROM n ORDER BY id",
        "SELECT list_transform(l, lambda x: x * 10) AS t, list_filter(l, lambda x: x > 1) AS f, [x * 2 FOR x IN l IF x < 3] AS c FROM n ORDER BY id",
        "SELECT unnest(l) AS v FROM n ORDER BY v",
        "SELECT unnest(st) FROM n ORDER BY id",
        "SELECT j->>'$.p.q' AS q, j->'$.p' AS p, json_extract_string(j, '$[0]') AS e FROM n ORDER BY id",
        "SELECT struct_pack(k := a, v := s) AS sp, row(a, s) AS r FROM t ORDER BY a",
        "SELECT a, s FROM t INNER JOIN u USING (a) ORDER BY a",
        "SELECT t.a, u.b FROM t LEFT JOIN u ON t.a = u.a ORDER BY t.a",
        "SELECT t.a, u.b FROM t RIGHT JOIN u ON t.a = u.a ORDER BY u.a",
        "SELECT t.a AS ta, u.a AS ua FROM t FULL OUTER JOIN u ON t.a = u.a ORDER BY ALL",
        "SELECT count(*) FROM t CROSS JOIN u",
        "SELECT * FROM t NATURAL JOIN u ORDER BY a",
        "SELECT * FROM t SEMI JOIN u USING (a) ORDER BY a",
        "SELECT * FROM t ANTI JOIN u USING (a) ORDER BY a",
        "SELECT t.a, u.b FROM t ASOF JOIN u ON t.a >= u.a ORDER BY t.a",
        "SELECT * FROM t POSITIONAL JOIN u",
        "SELECT a, y FROM t, LATERAL (SELECT t.a * 10 AS y) ORDER BY a",
        "SELECT a.a, b.a AS other FROM t AS a JOIN t AS b ON a.g = b.g AND a.a < b.a ORDER BY ALL",
        "SELECT a FROM t UNION SELECT a FROM u ORDER BY a",
        "SELECT a FROM t UNION ALL SELECT a FROM u ORDER BY a",
        "SELECT a FROM t INTERSECT SELECT a FROM u ORDER BY a",
        "SELECT a FROM t EXCEPT SELECT a FROM u ORDER BY a",
        "SELECT a, s FROM t UNION BY NAME SELECT b, a FROM u ORDER BY ALL",
        "(SELECT a FROM t ORDER BY a LIMIT 1) UNION ALL (SELECT a FROM u ORDER BY a DESC LIMIT 1) ORDER BY a",
        "SELECT 'a' AS x UNION ALL SELECT 'b' ORDER BY x",
        "WITH c AS (SELECT a FROM t WHERE a > 1) SELECT * FROM c ORDER BY a",
        "WITH c1 AS (SELECT a FROM t), c2 AS (SELECT a FROM c1 WHERE a < 3) SELECT * FROM c2 ORDER BY a",
        "WITH RECURSIVE r(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM r WHERE i < 5) SELECT * FROM r ORDER BY i",
        "WITH c AS MATERIALIZED (SELECT a FROM t) SELECT * FROM c ORDER BY a",
        "SELECT * FROM (SELECT a, s FROM t WHERE a > 1) ORDER BY a",
        "SELECT * FROM (SELECT * FROM (SELECT * FROM t WHERE g = 1) WHERE a > 1) ORDER BY a",
        "SELECT * FROM (SELECT * FROM t ORDER BY a DESC LIMIT 2) ORDER BY a",
        "SELECT a, (SELECT max(b) FROM u WHERE u.a <= t.a) AS m FROM t ORDER BY a",
        "SELECT * FROM t WHERE EXISTS (SELECT 1 FROM u WHERE u.a = t.a) ORDER BY a",
        "SELECT * FROM t WHERE NOT EXISTS (SELECT 1 FROM u WHERE u.a = t.a) ORDER BY a",
        "SELECT * FROM t WHERE a IN (SELECT a FROM u) ORDER BY a",
        "SELECT * FROM t WHERE a NOT IN (SELECT a FROM u) ORDER BY a",
        "SELECT * FROM t WHERE a > ALL (SELECT a FROM u WHERE a < 2) ORDER BY a",
        "SELECT * FROM t WHERE a = ANY (SELECT a FROM u) ORDER BY a",
        "SELECT * FROM (SELECT a FROM t) AS x JOIN (SELECT a, b FROM u) AS y USING (a) ORDER BY a",
        "SELECT * FROM (WITH c AS (SELECT a FROM t) SELECT * FROM c) ORDER BY a",
        "SELECT * FROM t AS x(p, q) ORDER BY p",
        "SELECT * FROM range(3) AS r(i) ORDER BY i",
        "SELECT * FROM generate_series(1, 7, 3) ORDER BY 1",
        "SELECT * FROM t USING SAMPLE 100 PERCENT (bernoulli) ORDER BY a",
        "SELECT a FROM main.t ORDER BY a",
        "SELECT a FROM memory.main.t ORDER BY a",
        "SELECT * FROM read_csv('{dir}/semi.csv', delim = ';', header = true, columns = {'a': 'INTEGER', 'b': 'VARCHAR'}) ORDER BY a",
        "SELECT * FROM read_csv('{dir}/plain.csv', auto_detect = true, sample_size = -1) ORDER BY n",
        "SELECT * FROM '{dir}/plain.csv' ORDER BY n",
        "FROM '{dir}/plain.csv'",
        "SELECT * FROM read_json('{dir}/rows.json', format = 'newline_delimited') ORDER BY k",
        "SELECT * FROM read_parquet('{dir}/data.parquet') ORDER BY a",
        "SELECT * FROM read_fwf('{dir}/fixed.txt', widths = [3, 3]) ORDER BY 1",
        "SELECT * FROM read_logfmt('{dir}/log.txt') ORDER BY 1",
        "SHOW TABLES",
        "SHOW t",
        "DESCRIBE t",
        "DESCRIBE SELECT a, s FROM t",
        "SELECT column_name, count FROM (SUMMARIZE t) ORDER BY column_name",
        "SELECT \"Col One\", \"select\" FROM \"Mixed Case\"",
        "SELECT 1 AS \"Mixed\", 2 AS \"we\"\"ird\", 3 AS \"a b\", 4 AS \"select\"",
        "SELECT 'é☃' AS \"naïve\", 'it''s' AS q, $$dollar's$$ AS d, $tag$tagged$tag$ AS g, e'tab\\there' AS e",
        "SELECT '-- not a comment' AS a, '/* not a comment */' AS b, e'it\\'s -- not a comment' AS c, $$ -- not a comment $$ AS d",
        "SELECT \"--x\", \"/*y*/\" FROM (SELECT 1 AS \"--x\", 2 AS \"/*y*/\")",
        "SELECT a FROM t WHERE a > 1 -- trailing comment",
        "/* leading */ SELECT a FROM t ORDER BY a /* trailing */",
        "-- leading\nSELECT a FROM t ORDER BY a",
        "SELECT a -- inline\n, s FROM t ORDER BY a",
        "SELECT a /* outer /* nested */ still a comment */ FROM t ORDER BY a",
        "SELECT 1 AS a; -- note",
        "SELECT 1 AS a; /* note */",
        "SELECT 1 AS a;\n-- note",
        "SELECT 1 AS a ;; ",
        "SELECT 3-/*x*/-2 AS a",
        "SELECT 1--2",
        "\tSELECT\r\n  a\r\nFROM t -- crlf\r\nORDER BY a",
        "SELECT * REPLACE (TRY_CAST(\"s\" AS INTEGER) AS \"s\") FROM (SELECT * FROM t) ORDER BY a",
        "SELECT * FROM (SELECT * FROM t) ORDER BY list_min(list_transform(string_split(concat_ws(chr(0), *COLUMNS(*)), chr(0)), lambda x: levenshtein(lower(x), 'b'))) ASC, a",
        "SELECT * FROM (SELECT * FROM t) ORDER BY list_max(list_transform(string_split(concat_ws(chr(0), *COLUMNS(*)), chr(0)), lambda x: CASE WHEN lower(x) = '' OR 'b' = '' THEN 0 ELSE jaccard(lower(x), 'b') END)) DESC, a",
        "SELECT * FROM (SELECT * FROM t) WHERE contains(concat_ws(chr(0), *COLUMNS(*)), 'a') ORDER BY a",
        "SELECT * FROM (SELECT * FROM t) WHERE a > 1 ORDER BY a",
        "FROM (SELECT * FROM t) SELECT a, s ORDER BY a",
        "SELECT * FROM (SELECT * FROM (SELECT * FROM t) ORDER BY a DESC) LIMIT 2 OFFSET 1",
    ];

    const VALUES_SUITE: [&str; 4] = [
        "VALUES (1, 'x'), (2, 'y')",
        "SELECT * FROM (VALUES (1, 'x'), (2, 'y')) AS v(n, s) ORDER BY n",
        "SELECT * FROM (VALUES (1), (2)) v(n) WHERE n IN (SELECT a FROM u) ORDER BY n",
        "FROM (VALUES (3), (1)) v(n) ORDER BY n",
    ];

    struct Fixture {
        db: Database,
        dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            for (name, text) in FILES {
                std::fs::write(dir.path().join(name), text).unwrap();
            }
            let fixture = Self {
                db: DatabaseConfig::default().open_in_memory().unwrap(),
                dir,
            };
            fixture.db.execute_batch(&fixture.sql(FIXTURE)).unwrap();
            fixture
        }

        fn sql(&self, sql: &str) -> String {
            sql.replace("{dir}", self.dir.path().to_str().unwrap())
        }

        fn run(&self, sql: &str) -> AppResult<(Vec<String>, Vec<Vec<Value>>)> {
            let mut stmt = self.db.prepare(sql)?;
            let mut rows = stmt.query([])?;
            let names = rows.column_names();
            let mut records = Vec::new();
            while let Some(row) = rows.next()? {
                let mut record = Vec::with_capacity(names.len());
                for idx in 0..names.len() {
                    record.push(Value::from(row.get_ref(idx)?));
                }
                records.push(record);
            }
            Ok((names, records))
        }
    }

    fn canonical(sql: &str) -> String {
        Query::new(sql)
            .unwrap_or_else(|err| panic!("{sql:?}: {err}"))
            .as_str()
            .to_owned()
    }

    fn parsed(sql: &str) -> String {
        canonical(&sql.replace("{dir}", "/data"))
    }

    #[test]
    fn select_is_valid() {
        assert_eq!(canonical("SELECT a, b FROM t"), "SELECT a, b FROM t");
    }

    #[test]
    fn unknown_tables_and_columns_are_valid() {
        assert!(Query::new("SELECT missing FROM nowhere").is_ok());
    }

    #[test]
    fn duckdb_query_forms_are_valid() {
        for sql in [
            "FROM t SELECT a",
            "FROM t",
            "TABLE t",
            "SUMMARIZE t",
            "DESCRIBE t",
            "SHOW TABLES",
            "VALUES (1)",
            "WITH c AS (SELECT a FROM t) SELECT * FROM c",
        ] {
            assert!(Query::new(sql).is_ok(), "{sql}");
        }
    }

    #[test]
    fn trailing_semicolons_and_whitespace_are_trimmed() {
        assert_eq!(canonical("  SELECT * FROM t ;; \n"), "SELECT * FROM t");
    }

    #[test]
    fn semicolons_in_strings_and_comments_are_valid() {
        assert_eq!(
            canonical("SELECT ';DROP TABLE t;'"),
            "SELECT ';DROP TABLE t;'"
        );
        assert_eq!(canonical("SELECT 1 /* ; DROP TABLE t; */"), "SELECT 1");
    }

    #[test]
    fn comments_are_removed() {
        for sql in [
            "-- leading\nSELECT 1 AS a",
            "SELECT 1 AS a -- trailing",
            "/* leading */ SELECT 1 AS a /* trailing */",
            "SELECT /* inner */ 1 AS a",
            "SELECT 1 /* outer /* nested */ still a comment */ AS a",
            "SELECT 1 AS a -- crlf\r\n",
            "\tSELECT\r\n  1\r\nAS a",
        ] {
            assert_eq!(canonical(sql), "SELECT 1 AS a", "{sql:?}");
        }
    }

    #[test]
    fn semicolons_followed_by_comments_are_removed() {
        for sql in [
            "SELECT 1 AS a; -- note",
            "SELECT 1 AS a; /* note */",
            "SELECT 1 AS a;\n-- note",
            "SELECT 1 AS a ;; ",
        ] {
            assert_eq!(canonical(sql), "SELECT 1 AS a", "{sql:?}");
        }
    }

    #[test]
    fn comments_between_tokens_keep_their_meaning() {
        assert_eq!(canonical("SELECT 3-/*x*/-2 AS a"), "SELECT (3 - -2) AS a");
        assert_eq!(canonical("SELECT 1--2"), "SELECT 1");
        assert_eq!(
            Fixture::new()
                .run(&canonical("SELECT 3-/*x*/-2 AS a"))
                .unwrap()
                .1,
            vec![vec![Value::Int(5)]]
        );
    }

    #[test]
    fn comment_markers_inside_strings_and_identifiers_are_kept() {
        for (sql, expected) in [
            (
                "SELECT '-- not a comment' AS a, '/* not a comment */' AS b",
                "SELECT '-- not a comment' AS a, '/* not a comment */' AS b",
            ),
            ("SELECT e'it\\'s -- not' AS c", "SELECT 'it''s -- not' AS c"),
            ("SELECT $$ -- not $$ AS d", "SELECT ' -- not ' AS d"),
            ("SELECT 1 AS \"--x\"", "SELECT 1 AS \"--x\""),
        ] {
            assert_eq!(canonical(sql), expected, "{sql:?}");
        }
    }

    #[test]
    fn unicode_is_kept() {
        assert_eq!(
            canonical("SELECT 'é☃' AS \"naïve\""),
            "SELECT 'é☃' AS \"naïve\""
        );
    }

    #[test]
    fn parameters_are_numbered() {
        assert_eq!(canonical("SELECT ?"), "SELECT $1");
        assert_eq!(canonical("SELECT ?, ?"), "SELECT $1, $2");
        assert_eq!(canonical("SELECT $name"), "SELECT $name");
    }

    #[test]
    fn syntax_errors_fail() {
        let err = Query::new("SELEC 1").unwrap_err();
        assert!(err.to_string().contains("syntax error"));
    }

    #[test]
    fn unterminated_comments_and_strings_fail() {
        assert!(Query::new("SELECT 1 /* unterminated").is_err());
        assert!(Query::new("SELECT 'unterminated").is_err());
    }

    #[test]
    fn non_select_statements_fail() {
        for sql in [
            "DROP TABLE t",
            "CREATE TABLE u (a INTEGER)",
            "INSERT INTO t VALUES (1, 2)",
            "UPDATE t SET a = 1",
            "DELETE FROM t",
            "COPY t TO 'x.csv'",
            "ATTACH 'x.db'",
            "SET threads = 1",
            "PRAGMA version",
            "EXPLAIN SELECT 1",
            "CALL pragma_version()",
        ] {
            assert!(Query::new(sql).is_err(), "{sql}");
        }
    }

    #[test]
    fn pivot_is_rejected() {
        assert!(Query::new("PIVOT t ON g USING count(*)").is_err());
        assert!(Query::new("SELECT * FROM (PIVOT t ON g USING count(*))").is_err());
    }

    #[test]
    fn multiple_selects_fail() {
        let err = Query::new("SELECT 1; SELECT 2").unwrap_err();
        assert!(err.to_string().contains("single statement"));
    }

    #[test]
    fn multiple_statements_fail() {
        assert!(Query::new("SELECT 1; DROP TABLE t; SELECT 2").is_err());
        assert!(Query::new("SELECT 1; -- note\nSELECT 2").is_err());
    }

    #[test]
    fn wrapper_escapes_fail() {
        assert!(Query::new("t); DROP TABLE t; SELECT (1").is_err());
    }

    #[test]
    fn empty_query_fails() {
        for sql in ["", "  ;  ", "-- only a comment", "/* only a comment */"] {
            let err = Query::new(sql).unwrap_err();
            assert!(err.to_string().contains("empty"), "{sql:?}: {err}");
        }
    }

    #[test]
    fn validation_does_not_execute() {
        assert!(Query::new("SELECT error('executed')").is_ok());
    }

    #[test]
    fn canonical_queries_return_the_same_results() {
        let fixture = Fixture::new();
        for sql in SUITE.iter().chain(VALUES_SUITE.iter()) {
            let sql = fixture.sql(sql);
            let rewritten = canonical(&sql);
            let original = fixture
                .run(&sql)
                .unwrap_or_else(|err| panic!("{sql}: {err}"));
            let result = fixture
                .run(&rewritten)
                .unwrap_or_else(|err| panic!("{rewritten}: {err}"));
            assert_eq!(result, original, "{sql}\n=> {rewritten}");
        }
    }

    #[test]
    fn canonical_queries_are_stable() {
        for sql in SUITE {
            let once = parsed(sql);
            assert_eq!(canonical(&once), once, "{sql}");
        }
    }

    #[test]
    fn values_lists_keep_their_rows_when_canonicalized_again() {
        let fixture = Fixture::new();
        for sql in VALUES_SUITE {
            let original = fixture.run(sql).unwrap();
            let mut rewritten = sql.to_owned();
            for _ in 0..6 {
                rewritten = canonical(&rewritten);
                assert_eq!(
                    fixture.run(&rewritten).unwrap(),
                    original,
                    "{sql}\n=> {rewritten}"
                );
            }
        }
    }

    #[test]
    fn canonical_queries_can_be_wrapped() {
        let fixture = Fixture::new();
        for sql in SUITE.iter().chain(VALUES_SUITE.iter()) {
            let rewritten = canonical(&fixture.sql(sql));
            let (_, rows) = fixture.run(&rewritten).unwrap();
            let (_, count) = fixture
                .run(&format!("SELECT count(*) FROM ({rewritten})"))
                .unwrap_or_else(|err| panic!("{rewritten}: {err}"));
            assert_eq!(
                count,
                vec![vec![Value::BigInt(i64::try_from(rows.len()).unwrap())]],
                "{rewritten}"
            );
        }
    }

    #[test]
    fn wrapped_canonical_queries_are_already_canonical() {
        for sql in SUITE {
            let wrapped = format!("SELECT * FROM ({})", parsed(sql));
            assert_eq!(canonical(&wrapped), wrapped, "{sql}");
        }
    }

    #[test]
    fn deep_nesting_stays_canonical_and_runs() {
        let mut query = Query::new("SELECT 1 AS a").unwrap();
        for _ in 0..300 {
            let wrapped = format!("SELECT * FROM ({})", query.as_str());
            query = Query::new(wrapped.clone()).unwrap();
            assert_eq!(query.as_str(), wrapped);
        }
        assert_eq!(
            Fixture::new().run(query.as_str()).unwrap().1,
            vec![vec![Value::Int(1)]]
        );
    }

    #[test]
    fn concurrent_validation_gives_the_same_results() {
        let expected = SUITE.iter().map(|sql| parsed(sql)).collect::<Vec<_>>();
        let handles = (0..8)
            .map(|_| thread::spawn(|| SUITE.iter().map(|sql| parsed(sql)).collect::<Vec<_>>()))
            .collect::<Vec<_>>();
        for handle in handles {
            assert_eq!(handle.join().unwrap(), expected);
        }
    }
}
