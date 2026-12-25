//! Fuzzy string matching, a port of the DuckDB extension rapidfuzz (query-farm/rapidfuzz): the ratios of
//! rapidfuzz.fuzz, the distances and similarities of the metrics, edit operations, and the best matches of a list.
//!
//! Strings are compared by characters, Unicode code points, like DuckDB's extension. The metrics come from the crate
//! rapidfuzz; the ratios and the edit operations are translations of rapidfuzz-cpp, so the scores are the same.
//! docs/rapidfuzz.md has the functions and what differs from DuckDB.

#![forbid(unsafe_code)]

mod alignment;
mod arguments;
mod fuzz;
mod metrics;
mod scorer;

use std::sync::Arc;

use dbdcx::Error;
use dbdcx::arrow_array::builder::{Float64Builder, Int64Builder, StringBuilder};
use dbdcx::arrow_array::cast::AsArray;
use dbdcx::arrow_array::{ArrayRef, RecordBatch};
use dbdcx::arrow_buffer::Buffer;
use dbdcx::arrow_schema::{DataType, Field, Schema};
use dbdcx::functions::{
    Description, HostContext, Metadata, ScalarFunction, ScalarRunContext, ScalarWork, ScalarWorker,
};
use serde::Serialize;

use arguments::{Arguments, Chars};
use metrics::Score;
use scorer::Scorer;

/// The scorers: `rapidfuzz_<ratio>(s1, s2, score_cutoff)` and `rapidfuzz_<metric>_<variant>(s1, s2, <options>,
/// score_cutoff)`, which the name of the call selects.
struct ScoreFunction {
    arguments: Arguments,
    scorer: Scorer,
    s1: Chars,
    s2: Chars,
}

impl ScalarFunction for ScoreFunction {
    async fn describe_call(metadata: &Metadata, _: &HostContext) -> Result<Description, Error> {
        let scorer = Scorer::new(&Arguments::new(metadata)?)?;
        Description::scalar(if scorer.kind.counts() {
            DataType::Int64
        } else {
            DataType::Float64
        })
    }

    async fn run(metadata: &Metadata, cx: &mut ScalarRunContext<'_>) -> Result<(), Error> {
        cx.yield_work(ScalarWork::new(Self::worker).constant_state(metadata.bytes()))
            .await?;
        Ok(())
    }
}

impl ScoreFunction {
    async fn worker(state: &Buffer, worker: &mut ScalarWorker<'_>) -> Result<Vec<u8>, Error> {
        let metadata = Metadata::parse(state.to_vec())?;
        let arguments = Arguments::new(&metadata)?.known()?;
        let scorer = Scorer::new(&arguments)?;
        let mut evaluator = Self {
            arguments,
            scorer,
            s1: Chars::default(),
            s2: Chars::default(),
        };
        worker.map_batches(async |batch, _| evaluator.evaluate(batch)).await?;
        Ok(Vec::new())
    }

    fn evaluate(&mut self, batch: &RecordBatch) -> Result<ArrayRef, Error> {
        let (first, second) = (self.arguments.strings(0, batch)?, self.arguments.strings(1, batch)?);
        let mut score = |row| -> Result<Option<Score>, Error> {
            let (Some(s1), Some(s2)) = (first.get(row), second.get(row)) else {
                return Ok(None);
            };
            let score = self.scorer.score(self.s1.of(s1), self.s2.of(s2));
            score.map(Some).map_err(|e| self.arguments.error(e))
        };
        let (mut counts, mut fractions) = (Int64Builder::new(), Float64Builder::new());
        for row in 0..batch.num_rows() {
            match score(row)? {
                Some(Score::Count(count)) => counts.append_value(count as i64),
                Some(Score::Fraction(fraction)) => fractions.append_value(fraction),
                None if self.scorer.kind.counts() => counts.append_null(),
                None => fractions.append_null(),
            }
        }
        Ok(match self.scorer.kind.counts() {
            true => Arc::new(counts.finish()),
            false => Arc::new(fractions.finish()),
        })
    }
}

/// A scalar result of the type JSON.
fn json() -> Result<Description, Error> {
    let json = [("dbdcx:type".to_owned(), "JSON".to_owned())];
    let result = Field::new("result", DataType::Utf8, true).with_metadata(json);
    Description::from_schema(&Schema::new(vec![result]))
}

fn to_json(value: &impl Serialize) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|e| Error::new(e.to_string()))
}

/// The partial ratio and where it is, as JSON.
#[derive(Serialize)]
struct PartialRatioAlignment {
    score: f64,
    s1_start: usize,
    s1_end: usize,
    s2_start: usize,
    s2_end: usize,
}

/// Edit operations as JSON: `rapidfuzz_levenshtein_editops`, `rapidfuzz_levenshtein_opcodes`,
/// `rapidfuzz_indel_editops`, `rapidfuzz_indel_opcodes` and `rapidfuzz_partial_ratio_alignment`, of `(s1, s2)`.
struct AlignmentFunction {
    arguments: Arguments,
    s1: Chars,
    s2: Chars,
}

impl AlignmentFunction {
    fn align(&self, s1: &[char], s2: &[char]) -> Result<String, Error> {
        let editops = match self.arguments.function() {
            "rapidfuzz_levenshtein_editops" | "rapidfuzz_levenshtein_opcodes" => alignment::levenshtein_editops(s1, s2),
            "rapidfuzz_indel_editops" | "rapidfuzz_indel_opcodes" => alignment::indel_editops(s1, s2),
            _ => {
                let alignment = fuzz::partial_ratio_alignment(s1, s2, 0.0);
                return to_json(&PartialRatioAlignment {
                    score: alignment.score,
                    s1_start: alignment.src_start,
                    s1_end: alignment.src_end,
                    s2_start: alignment.dest_start,
                    s2_end: alignment.dest_end,
                });
            }
        };
        let editops = editops.map_err(|e| self.arguments.error(e))?;
        if self.arguments.function().ends_with("_opcodes") {
            to_json(&alignment::opcodes(&editops, s1.len(), s2.len()))
        } else {
            to_json(&editops)
        }
    }
}

impl ScalarFunction for AlignmentFunction {
    async fn describe_call(_: &Metadata, _: &HostContext) -> Result<Description, Error> {
        json()
    }

    async fn run(metadata: &Metadata, cx: &mut ScalarRunContext<'_>) -> Result<(), Error> {
        cx.yield_work(ScalarWork::new(Self::worker).constant_state(metadata.bytes()))
            .await?;
        Ok(())
    }
}

impl AlignmentFunction {
    async fn worker(state: &Buffer, worker: &mut ScalarWorker<'_>) -> Result<Vec<u8>, Error> {
        let metadata = Metadata::parse(state.to_vec())?;
        let mut evaluator = Self {
            arguments: Arguments::new(&metadata)?,
            s1: Chars::default(),
            s2: Chars::default(),
        };
        worker.map_batches(async |batch, _| evaluator.evaluate(batch)).await?;
        Ok(Vec::new())
    }

    fn evaluate(&mut self, batch: &RecordBatch) -> Result<ArrayRef, Error> {
        let (first, second) = (self.arguments.strings(0, batch)?, self.arguments.strings(1, batch)?);
        let mut results = StringBuilder::new();
        let (mut c1, mut c2) = (std::mem::take(&mut self.s1), std::mem::take(&mut self.s2));
        for row in 0..batch.num_rows() {
            match (first.get(row), second.get(row)) {
                (Some(s1), Some(s2)) => results.append_value(self.align(c1.of(s1), c2.of(s2))?),
                _ => results.append_null(),
            }
        }
        (self.s1, self.s2) = (c1, c2);
        Ok(Arc::new(results.finish()))
    }
}

/// A match of `rapidfuzz_extract` as JSON: the choice, its score and its position in the list, from 1.
#[derive(Serialize)]
struct Match<'a> {
    choice: &'a str,
    score: f64,
    choice_index: usize,
}

/// The best matches of a query in a list: `rapidfuzz_extract(query, choices, scorer, top_k, score_cutoff)` and
/// `rapidfuzz_extract_one(query, choices, scorer, score_cutoff)`.
///
/// Translated from query-farm/rapidfuzz (src/rapidfuzz_extract_functions.cpp), Copyright 2018-2025 Stichting DuckDB
/// Foundation, under the MIT license in LICENSES/duckdb-rapidfuzz.txt.
struct ExtractFunction {
    arguments: Arguments,
    extractor: Extractor,
}

struct Extractor {
    scorer: Scorer,
    /// At most this many matches; 1 for `rapidfuzz_extract_one`
    top_k: usize,
    query: Chars,
    choice: Chars,
}

impl Extractor {
    const DEFAULT_TOP_K: i64 = 5;

    fn new(arguments: &Arguments) -> Result<Self, Error> {
        let one = arguments.function() == "rapidfuzz_extract_one";
        let name = arguments.string(2, "scorer")?.unwrap_or("wratio");
        let cutoff = arguments.double(if one { 3 } else { 4 }, "score_cutoff")?;
        let scorer = Scorer::similarity(name, cutoff).map_err(|e| arguments.error(e))?;
        let top_k = match one {
            true => 1,
            false => arguments.integer(3, "top_k")?.unwrap_or(Self::DEFAULT_TOP_K),
        };
        let top_k = match usize::try_from(top_k) {
            Ok(top_k) if top_k >= 1 => top_k,
            _ => return Err(arguments.error(format!("top_k must be at least 1, got {top_k}"))),
        };
        Ok(Self {
            scorer,
            top_k,
            query: Chars::default(),
            choice: Chars::default(),
        })
    }

    /// The best matches, best first; ties keep the order of the list. NULL choices are skipped.
    fn extract<'a>(&mut self, query: &str, choices: impl Iterator<Item = Option<&'a str>>) -> Vec<Match<'a>> {
        let Score::Fraction(cutoff) = self.scorer.cutoff else {
            unreachable!("extract ranks by fractions");
        };
        let query = self.query.of(query);
        let mut matches = vec![];
        for (index, choice) in choices.enumerate() {
            let Some(choice) = choice else {
                continue;
            };
            let score = match self.scorer.score(query, self.choice.of(choice)) {
                Ok(Score::Fraction(score)) => score,
                _ => unreachable!("the similarities of extract have no errors"),
            };
            if score >= cutoff {
                matches.push(Match {
                    choice,
                    score,
                    choice_index: index + 1,
                });
            }
        }
        matches.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.choice_index.cmp(&b.choice_index)));
        matches.truncate(self.top_k);
        matches
    }
}

impl ScalarFunction for ExtractFunction {
    async fn describe_call(metadata: &Metadata, _: &HostContext) -> Result<Description, Error> {
        Extractor::new(&Arguments::new(metadata)?)?;
        json()
    }

    async fn run(metadata: &Metadata, cx: &mut ScalarRunContext<'_>) -> Result<(), Error> {
        cx.yield_work(ScalarWork::new(Self::worker).constant_state(metadata.bytes()))
            .await?;
        Ok(())
    }
}

impl ExtractFunction {
    async fn worker(state: &Buffer, worker: &mut ScalarWorker<'_>) -> Result<Vec<u8>, Error> {
        let metadata = Metadata::parse(state.to_vec())?;
        let arguments = Arguments::new(&metadata)?.known()?;
        let extractor = Extractor::new(&arguments)?;
        let mut evaluator = Self { arguments, extractor };
        worker.map_batches(async |batch, _| evaluator.evaluate(batch)).await?;
        Ok(Vec::new())
    }

    fn evaluate(&mut self, batch: &RecordBatch) -> Result<ArrayRef, Error> {
        let (queries, lists) = (self.arguments.strings(0, batch)?, self.arguments.lists(1, batch)?);
        let one = self.arguments.function() == "rapidfuzz_extract_one";
        let mut results = StringBuilder::new();
        for row in 0..batch.num_rows() {
            let (Some(query), Some(list)) = (queries.get(row), lists.get(row)) else {
                results.append_null();
                continue;
            };
            let matches = self.extractor.extract(query, list.as_string::<i32>().iter());
            match (one, matches.first()) {
                (false, _) => results.append_value(to_json(&matches)?),
                (true, Some(best)) => results.append_value(to_json(best)?),
                (true, None) => results.append_null(),
            }
        }
        Ok(Arc::new(results.finish()))
    }
}

dbdcx::export! {
    scalar "rapidfuzz_ratio" => ScoreFunction,
    scalar "rapidfuzz_partial_ratio" => ScoreFunction,
    scalar "rapidfuzz_token_sort_ratio" => ScoreFunction,
    scalar "rapidfuzz_partial_token_sort_ratio" => ScoreFunction,
    scalar "rapidfuzz_token_set_ratio" => ScoreFunction,
    scalar "rapidfuzz_partial_token_set_ratio" => ScoreFunction,
    scalar "rapidfuzz_token_ratio" => ScoreFunction,
    scalar "rapidfuzz_partial_token_ratio" => ScoreFunction,
    scalar "rapidfuzz_wratio" => ScoreFunction,
    scalar "rapidfuzz_qratio" => ScoreFunction,
    scalar "rapidfuzz_levenshtein_distance" => ScoreFunction,
    scalar "rapidfuzz_levenshtein_similarity" => ScoreFunction,
    scalar "rapidfuzz_levenshtein_normalized_distance" => ScoreFunction,
    scalar "rapidfuzz_levenshtein_normalized_similarity" => ScoreFunction,
    scalar "rapidfuzz_damerau_levenshtein_distance" => ScoreFunction,
    scalar "rapidfuzz_damerau_levenshtein_similarity" => ScoreFunction,
    scalar "rapidfuzz_damerau_levenshtein_normalized_distance" => ScoreFunction,
    scalar "rapidfuzz_damerau_levenshtein_normalized_similarity" => ScoreFunction,
    scalar "rapidfuzz_osa_distance" => ScoreFunction,
    scalar "rapidfuzz_osa_similarity" => ScoreFunction,
    scalar "rapidfuzz_osa_normalized_distance" => ScoreFunction,
    scalar "rapidfuzz_osa_normalized_similarity" => ScoreFunction,
    scalar "rapidfuzz_indel_distance" => ScoreFunction,
    scalar "rapidfuzz_indel_similarity" => ScoreFunction,
    scalar "rapidfuzz_indel_normalized_distance" => ScoreFunction,
    scalar "rapidfuzz_indel_normalized_similarity" => ScoreFunction,
    scalar "rapidfuzz_lcs_seq_distance" => ScoreFunction,
    scalar "rapidfuzz_lcs_seq_similarity" => ScoreFunction,
    scalar "rapidfuzz_lcs_seq_normalized_distance" => ScoreFunction,
    scalar "rapidfuzz_lcs_seq_normalized_similarity" => ScoreFunction,
    scalar "rapidfuzz_hamming_distance" => ScoreFunction,
    scalar "rapidfuzz_hamming_similarity" => ScoreFunction,
    scalar "rapidfuzz_hamming_normalized_distance" => ScoreFunction,
    scalar "rapidfuzz_hamming_normalized_similarity" => ScoreFunction,
    scalar "rapidfuzz_jaro_distance" => ScoreFunction,
    scalar "rapidfuzz_jaro_similarity" => ScoreFunction,
    scalar "rapidfuzz_jaro_normalized_distance" => ScoreFunction,
    scalar "rapidfuzz_jaro_normalized_similarity" => ScoreFunction,
    scalar "rapidfuzz_jaro_winkler_distance" => ScoreFunction,
    scalar "rapidfuzz_jaro_winkler_similarity" => ScoreFunction,
    scalar "rapidfuzz_jaro_winkler_normalized_distance" => ScoreFunction,
    scalar "rapidfuzz_jaro_winkler_normalized_similarity" => ScoreFunction,
    scalar "rapidfuzz_prefix_distance" => ScoreFunction,
    scalar "rapidfuzz_prefix_similarity" => ScoreFunction,
    scalar "rapidfuzz_prefix_normalized_distance" => ScoreFunction,
    scalar "rapidfuzz_prefix_normalized_similarity" => ScoreFunction,
    scalar "rapidfuzz_postfix_distance" => ScoreFunction,
    scalar "rapidfuzz_postfix_similarity" => ScoreFunction,
    scalar "rapidfuzz_postfix_normalized_distance" => ScoreFunction,
    scalar "rapidfuzz_postfix_normalized_similarity" => ScoreFunction,
    scalar "rapidfuzz_levenshtein_editops" => AlignmentFunction,
    scalar "rapidfuzz_levenshtein_opcodes" => AlignmentFunction,
    scalar "rapidfuzz_indel_editops" => AlignmentFunction,
    scalar "rapidfuzz_indel_opcodes" => AlignmentFunction,
    scalar "rapidfuzz_partial_ratio_alignment" => AlignmentFunction,
    scalar "rapidfuzz_extract" => ExtractFunction,
    scalar "rapidfuzz_extract_one" => ExtractFunction,
}
