use crate::AppResult;
use crate::sql::{db::Query, queries::util::quote_literal};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Similarity {
    Jaccard,
    Jaro,
    JaroWinkler,
    #[default]
    Levenshtein,
    DamerauLevenshtein,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzySearch {
    pattern: String,
    similarity: Similarity,
}

impl FuzzySearch {
    pub fn new(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            similarity: Similarity::default(),
        }
    }

    pub fn with_similarity(mut self, similarity: Similarity) -> Self {
        self.similarity = similarity;
        self
    }

    pub fn build(&self, query: &Query) -> AppResult<Query> {
        let sql = query.as_str();
        let pattern = quote_literal(&self.pattern.to_lowercase());
        Query::new(match self.similarity {
            Similarity::Jaccard => format!(
                "SELECT * FROM ({sql}\n) \
                 ORDER BY list_max(list_transform(string_split(concat_ws(chr(0), *COLUMNS(*)), chr(0)), \
                 lambda x: CASE WHEN lower(x) = '' OR {pattern} = '' THEN 0 ELSE jaccard(lower(x), {pattern}) END)) DESC"
            ),
            Similarity::Jaro => format!(
                "SELECT * FROM ({sql}\n) \
                 ORDER BY list_max(list_transform(string_split(concat_ws(chr(0), *COLUMNS(*)), chr(0)), \
                 lambda x: jaro_similarity(lower(x), {pattern}))) DESC"
            ),
            Similarity::JaroWinkler => format!(
                "SELECT * FROM ({sql}\n) \
                 ORDER BY list_max(list_transform(string_split(concat_ws(chr(0), *COLUMNS(*)), chr(0)), \
                 lambda x: jaro_winkler_similarity(lower(x), {pattern}))) DESC"
            ),
            Similarity::Levenshtein => format!(
                "SELECT * FROM ({sql}\n) \
                 ORDER BY list_min(list_transform(string_split(concat_ws(chr(0), *COLUMNS(*)), chr(0)), \
                 lambda x: levenshtein(lower(x), {pattern}))) ASC"
            ),
            Similarity::DamerauLevenshtein => format!(
                "SELECT * FROM ({sql}\n) \
                 ORDER BY list_min(list_transform(string_split(concat_ws(chr(0), *COLUMNS(*)), chr(0)), \
                 lambda x: damerau_levenshtein(lower(x), {pattern}))) ASC"
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::db::{Database, DatabaseConfig, ValueRef};

    fn db() -> Database {
        DatabaseConfig::default().open_in_memory().unwrap()
    }

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
    }

    fn column(db: &Database, query: &Query, col: usize) -> Vec<String> {
        let mut stmt = db.prepare(query.as_str()).unwrap();
        let mut rows = stmt.query([]).unwrap();
        let mut texts = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            texts.push(match row.get_ref(col).unwrap() {
                ValueRef::Null => "NULL".to_owned(),
                ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                other => panic!("expected text, got {other:?}"),
            });
        }
        texts
    }

    fn ranked(search: FuzzySearch, sql: &str, col: usize) -> Vec<String> {
        column(&db(), &search.build(&query(sql)).unwrap(), col)
    }

    const FRUITS: &str = "SELECT * FROM (VALUES \
        (1, 'Pineapple'), \
        (2, 'apple'), \
        (3, 'ape'), \
        (4, 'a_p_e'), \
        (5, 'pear')) v(n, s)";

    const SIMILARITIES: [Similarity; 5] = [
        Similarity::Jaccard,
        Similarity::Jaro,
        Similarity::JaroWinkler,
        Similarity::Levenshtein,
        Similarity::DamerauLevenshtein,
    ];

    #[test]
    fn default_similarity_is_levenshtein() {
        assert_eq!(Similarity::default(), Similarity::Levenshtein);
    }

    #[test]
    fn build_wraps_the_source_query() {
        let built = FuzzySearch::new("x")
            .build(&query("SELECT 1 AS a"))
            .unwrap();
        assert!(
            built
                .as_str()
                .starts_with("SELECT * FROM (SELECT 1 AS a\n) ORDER BY")
        );
    }

    #[test]
    fn every_row_is_returned() {
        assert_eq!(ranked(FuzzySearch::new("zzz"), FRUITS, 1).len(), 5);
    }

    #[test]
    fn closest_match_comes_first() {
        assert_eq!(
            ranked(
                FuzzySearch::new("ape"),
                "SELECT * FROM (VALUES ('Pineapple'), ('apple'), ('ape'), ('pear')) v(s)",
                0
            ),
            ["ape", "apple", "pear", "Pineapple"]
        );
    }

    #[test]
    fn every_similarity_puts_the_exact_match_first() {
        for similarity in SIMILARITIES {
            let rows = ranked(
                FuzzySearch::new("ape").with_similarity(similarity),
                FRUITS,
                1,
            );
            assert_eq!(rows.len(), 5, "{similarity:?}");
            assert_eq!(rows[0], "ape", "{similarity:?}");
        }
    }

    #[test]
    fn lowercase_patterns_ignore_case() {
        assert_eq!(
            ranked(
                FuzzySearch::new("ape"),
                "SELECT * FROM (VALUES ('apex'), ('Ape')) v(s)",
                0
            ),
            ["Ape", "apex"]
        );
    }

    #[test]
    fn uppercase_patterns_ignore_case() {
        assert_eq!(
            ranked(
                FuzzySearch::new("APE"),
                "SELECT * FROM (VALUES ('apex'), ('ape')) v(s)",
                0
            ),
            ["ape", "apex"]
        );
    }

    #[test]
    fn rows_are_ranked_by_their_best_column() {
        let db = db();
        let built = FuzzySearch::new("ape")
            .build(&query(
                "SELECT * FROM (VALUES ('zzzz', 'apex'), ('ape', 'zzzz')) v(a, b)",
            ))
            .unwrap();
        assert_eq!(column(&db, &built, 0), ["ape", "zzzz"]);
        assert_eq!(column(&db, &built, 1), ["zzzz", "apex"]);
    }

    #[test]
    fn quotes_in_the_pattern_are_literal() {
        assert_eq!(
            ranked(
                FuzzySearch::new("it's"),
                "SELECT * FROM (VALUES ('its'), ('it''s')) v(s)",
                0
            ),
            ["it's", "its"]
        );
    }

    #[test]
    fn empty_cells_and_patterns_are_ranked() {
        let db = db();
        for similarity in SIMILARITIES {
            for pattern in ["", "a"] {
                let built = FuzzySearch::new(pattern)
                    .with_similarity(similarity)
                    .build(&query("SELECT * FROM (VALUES (''), ('a'), (NULL)) v(s)"))
                    .unwrap();
                assert_eq!(
                    column(&db, &built, 0).len(),
                    3,
                    "{similarity:?} {pattern:?}"
                );
            }
        }
    }
}
