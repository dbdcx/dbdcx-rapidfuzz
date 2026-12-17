//! The compiled extension through `dbdcx-driver`: the cases of DuckDB's extension with its results, and the results
//! of Python's rapidfuzz for random strings, in tests/expected.json from tests/expected.py.
//!
//! The cases and their results are those of test/sql of query-farm/rapidfuzz, Copyright 2018-2025 Stichting DuckDB
//! Foundation, under the MIT license in LICENSES/duckdb-rapidfuzz.txt.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use dbdcx::arrow_array::builder::{ListBuilder, StringBuilder};
use dbdcx::arrow_array::cast::AsArray;
use dbdcx::arrow_array::types::{Float64Type, Int64Type};
use dbdcx::arrow_array::{ArrayRef, BooleanArray, Float64Array, Int64Array, RecordBatch, StringArray, new_null_array};
use dbdcx::arrow_ipc::writer::StreamWriter;
use dbdcx::arrow_schema::{DataType, Field, Schema};
use dbdcx_driver::{Argument, Call, Extension, Kind, Session};
use serde_json::{Value, json};

/// One session for all tests, whose calls reuse its instance.
fn session() -> MutexGuard<'static, Session> {
    static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(|| {
        let path = std::env::var_os("RAPIDFUZZ_WASM").expect("RAPIDFUZZ_WASM is set by bazel test");
        Mutex::new(Extension::load_file(path).unwrap().session(1).unwrap())
    });
    SESSION.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An argument: a column of the batch, or a constant of the call.
enum Arg {
    Column(ArrayRef),
    Constant(ArrayRef),
}

/// The results of a call as JSON values, those of JSON parsed, or its error. The columns are next to each other: the
/// driver takes them as one stream.
fn call(function: &str, arguments: Vec<Arg>) -> Result<Vec<Value>, String> {
    let mut call = Call::new(Kind::Scalar, function);
    let mut columns = vec![];
    for argument in arguments {
        match argument {
            Arg::Column(column) if columns.is_empty() => {
                call.arguments.push(Argument::Input(vec![]));
                columns.push(column);
            }
            Arg::Column(column) => columns.push(column),
            Arg::Constant(value) => call.arguments.push(Argument::Constant(value)),
        }
    }
    for argument in &mut call.arguments {
        if let Argument::Input(stream) = argument {
            *stream = input(&columns);
        }
    }
    let output = session().run(&call, &()).map_err(|e| e.0)?;
    let batch = output.one_batch().map_err(|e| e.0)?;
    Ok(values(batch.column(0)))
}

fn input(columns: &[ArrayRef]) -> Vec<u8> {
    let fields: Vec<_> = columns
        .iter()
        .enumerate()
        .map(|(i, column)| Field::new(format!("c{i}"), column.data_type().clone(), true))
        .collect();
    let schema = Arc::new(Schema::new(fields));
    let batch = RecordBatch::try_new(schema.clone(), columns.to_vec()).unwrap();
    let mut bytes = vec![];
    let mut writer = StreamWriter::try_new(&mut bytes, &schema).unwrap();
    writer.write(&batch).unwrap();
    writer.finish().unwrap();
    drop(writer);
    bytes
}

fn values(column: &ArrayRef) -> Vec<Value> {
    match column.data_type() {
        DataType::Int64 => column.as_primitive::<Int64Type>().iter().map(|v| json!(v)).collect(),
        DataType::Float64 => column.as_primitive::<Float64Type>().iter().map(|v| json!(v)).collect(),
        DataType::Utf8 => column
            .as_string::<i32>()
            .iter()
            .map(|v| v.map_or(Value::Null, |text| serde_json::from_str(text).unwrap()))
            .collect(),
        other => panic!("a result of {other}"),
    }
}

fn texts(values: &[Option<&str>]) -> ArrayRef {
    Arc::new(StringArray::from(values.to_vec()))
}

fn text(value: &str) -> ArrayRef {
    texts(&[Some(value)])
}

fn int(value: i64) -> ArrayRef {
    Arc::new(Int64Array::from(vec![value]))
}

fn double(value: f64) -> ArrayRef {
    Arc::new(Float64Array::from(vec![value]))
}

fn boolean(value: bool) -> ArrayRef {
    Arc::new(BooleanArray::from(vec![value]))
}

fn lists(lists: &[Option<Vec<Option<&str>>>]) -> ArrayRef {
    let field = Field::new("element", DataType::Utf8, true);
    let mut builder = ListBuilder::new(StringBuilder::new()).with_field(field);
    for list in lists {
        match list {
            Some(list) => {
                for value in list {
                    builder.values().append_option(*value);
                }
                builder.append(true);
            }
            None => builder.append(false),
        }
    }
    Arc::new(builder.finish())
}

/// The parameters after s1 and s2 of a scorer, with their types: the options and the score cutoff.
fn parameters(function: &str) -> Vec<(&'static str, DataType)> {
    let mut parameters = match function {
        _ if function.starts_with("rapidfuzz_levenshtein_") => vec![
            ("insert_cost", DataType::Int64),
            ("delete_cost", DataType::Int64),
            ("replace_cost", DataType::Int64),
        ],
        _ if function.starts_with("rapidfuzz_hamming_") => vec![("pad", DataType::Boolean)],
        _ if function.starts_with("rapidfuzz_jaro_winkler_") => vec![("prefix_weight", DataType::Float64)],
        _ => vec![],
    };
    let counts =
        !function.ends_with("ratio") && !function.contains("normalized") && !function.starts_with("rapidfuzz_jaro_");
    parameters.push(("score_cutoff", if counts { DataType::Int64 } else { DataType::Float64 }));
    parameters
}

/// The constants of the parameters after s1 and s2: those named, like `name := value` in DuckDB, else NULL.
fn options(function: &str, named: &[(&str, ArrayRef)]) -> Vec<Arg> {
    let parameters = parameters(function).into_iter();
    let value = |(name, data_type): (&str, DataType)| {
        let value = named.iter().find(|(named, _)| *named == name);
        Arg::Constant(value.map_or_else(|| new_null_array(&data_type, 1), |(_, value)| value.clone()))
    };
    parameters.map(value).collect()
}

/// A scorer of two columns of strings.
fn scores(function: &str, s1: &[Option<&str>], s2: &[Option<&str>], named: &[(&str, ArrayRef)]) -> Vec<Value> {
    try_scores(function, s1, s2, named).unwrap()
}

fn try_scores(
    function: &str,
    s1: &[Option<&str>],
    s2: &[Option<&str>],
    named: &[(&str, ArrayRef)],
) -> Result<Vec<Value>, String> {
    let mut arguments = vec![Arg::Column(texts(s1)), Arg::Column(texts(s2))];
    arguments.extend(options(function, named));
    call(function, arguments)
}

/// A scorer of two strings.
fn score(function: &str, s1: &str, s2: &str, named: &[(&str, ArrayRef)]) -> Value {
    scores(function, &[Some(s1)], &[Some(s2)], named).remove(0)
}

fn error(function: &str, s1: &str, s2: &str, named: &[(&str, ArrayRef)]) -> String {
    try_scores(function, &[Some(s1)], &[Some(s2)], named).unwrap_err()
}

#[track_caller]
fn assert_contains(error: &str, expected: &str) {
    assert!(error.contains(expected), "{error:?} does not contain {expected:?}");
}

// test/sql/rapidfuzz.test

#[test]
fn scores_the_ratios() {
    let cases = [
        ("ratio", "this is a test", "this is a test!", 96.55172413793103),
        ("partial_ratio", "this is a test", "this is a test!", 100.0),
        (
            "token_sort_ratio",
            "fuzzy wuzzy was a bear",
            "wuzzy fuzzy was a bear",
            100.0,
        ),
        (
            "partial_token_sort_ratio",
            "fuzzy was a bear",
            "wuzzy fuzzy was a bear",
            100.0,
        ),
        ("token_set_ratio", "fuzzy was a bear", "fuzzy fuzzy was a bear", 100.0),
        (
            "partial_token_set_ratio",
            "fuzzy was a bear",
            "fuzzy fuzzy was a bear",
            100.0,
        ),
        (
            "partial_token_set_ratio",
            "fuzzy was a bear but not a dog",
            "fuzzy was a bear",
            100.0,
        ),
        ("token_ratio", "fuzzy was a bear", "wuzzy fuzzy was a bear", 100.0),
        (
            "partial_token_ratio",
            "fuzzy was a bear",
            "wuzzy fuzzy was a bear",
            100.0,
        ),
        ("wratio", "this is a test", "this is a new test!!!", 85.5),
        ("qratio", "this is a test", "this is a new test!!!", 80.0),
        // QRatio scores empty strings as 0, ratio as 100
        ("qratio", "", "", 0.0),
        ("ratio", "", "", 100.0),
    ];
    for (ratio, s1, s2, expected) in cases {
        assert_eq!(
            score(&format!("rapidfuzz_{ratio}"), s1, s2, &[]),
            json!(expected),
            "{ratio}"
        );
    }
}

#[test]
fn scores_the_metrics() {
    let cases = [
        (
            "levenshtein",
            "kitten",
            "sitting",
            json!([3, 4, 0.42857142857142855, 0.5714285714285714]),
        ),
        (
            "damerau_levenshtein",
            "ca",
            "abc",
            json!([2, 1, 0.6666666666666666, 0.33333333333333337]),
        ),
        // OSA cannot edit a transposed pair again, so it needs one more edit than Damerau-Levenshtein here
        ("osa", "ca", "abc", json!([3, 0, 1.0, 0.0])),
        (
            "osa",
            "postfix",
            "pretext",
            json!([5, 2, 0.7142857142857143, 0.2857142857142857]),
        ),
        (
            "indel",
            "kitten",
            "sitting",
            json!([5, 8, 0.38461538461538464, 0.6153846153846154]),
        ),
        (
            "lcs_seq",
            "postfix",
            "pretext",
            json!([4, 3, 0.5714285714285714, 0.4285714285714286]),
        ),
        (
            "hamming",
            "karolin",
            "kathrin",
            json!([3, 4, 0.42857142857142855, 0.5714285714285714]),
        ),
        (
            "jaro",
            "duck",
            "duke",
            json!([
                0.16666666666666663,
                0.8333333333333334,
                0.16666666666666663,
                0.8333333333333334
            ]),
        ),
        (
            "jaro_winkler",
            "duck",
            "duke",
            json!([
                0.1333333333333333,
                0.8666666666666667,
                0.1333333333333333,
                0.8666666666666667
            ]),
        ),
        (
            "prefix",
            "prefix",
            "pretext",
            json!([4, 3, 0.5714285714285714, 0.4285714285714286]),
        ),
        ("postfix", "postfix", "pretext", json!([7, 0, 1.0, 0.0])),
    ];
    for (family, s1, s2, expected) in cases {
        let variants = ["distance", "similarity", "normalized_distance", "normalized_similarity"];
        let scores: Vec<_> = variants
            .iter()
            .map(|variant| score(&format!("rapidfuzz_{family}_{variant}"), s1, s2, &[]))
            .collect();
        assert_eq!(json!(scores), expected, "{family}");
    }
}

#[test]
fn counts_are_bigint_and_the_rest_double() {
    let cases = [
        ("rapidfuzz_ratio", json!(0.0)),
        ("rapidfuzz_levenshtein_distance", json!(1)),
        ("rapidfuzz_levenshtein_similarity", json!(0)),
        ("rapidfuzz_levenshtein_normalized_distance", json!(1.0)),
        ("rapidfuzz_jaro_winkler_distance", json!(1.0)),
    ];
    for (function, expected) in cases {
        assert_eq!(score(function, "a", "b", &[]), expected, "{function}");
    }
}

#[test]
fn null_strings_have_null_scores() {
    let (a, b) = (
        [Some("kitten"), None, Some("kitten"), Some("")],
        [Some("sitting"), Some("sitting"), None, Some("")],
    );
    assert_eq!(
        scores("rapidfuzz_levenshtein_distance", &a, &b, &[]),
        [json!(3), json!(null), json!(null), json!(0)]
    );
    let ratios = scores("rapidfuzz_jaro_similarity", &[None, Some("a")], &[Some("a"), None], &[]);
    assert_eq!(ratios, [json!(null), json!(null)]);
    // A constant
    let mut arguments = vec![Arg::Column(texts(&a)), Arg::Constant(text("sitting"))];
    arguments.extend(options("rapidfuzz_levenshtein_distance", &[]));
    let distances = call("rapidfuzz_levenshtein_distance", arguments).unwrap();
    assert_eq!(distances, [json!(3), json!(null), json!(3), json!(7)]);
    let arguments = vec![
        Arg::Constant(text("kitten")),
        Arg::Column(texts(&b)),
        Arg::Constant(new_null_array(&DataType::Float64, 1)),
    ];
    let ratios = call("rapidfuzz_ratio", arguments).unwrap();
    assert_eq!(
        ratios,
        [
            json!(61.53846153846154),
            json!(61.53846153846154),
            json!(null),
            json!(0.0)
        ]
    );
    let arguments = vec![
        Arg::Column(texts(&a)),
        Arg::Constant(new_null_array(&DataType::Utf8, 1)),
        Arg::Constant(new_null_array(&DataType::Float64, 1)),
    ];
    assert_eq!(call("rapidfuzz_ratio", arguments).unwrap(), vec![Value::Null; 4]);
}

// test/sql/rapidfuzz_options.test

#[test]
fn cuts_off_the_scores() {
    let kitten = |function: &str, named: &[(&str, ArrayRef)]| score(function, "kitten", "sitting", named);
    // Distances above the cutoff are the cutoff + 1
    let distance = "rapidfuzz_levenshtein_distance";
    let cutoff = |value| [("score_cutoff", int(value))];
    assert_eq!(
        [
            kitten(distance, &cutoff(1)),
            kitten(distance, &cutoff(3)),
            kitten(distance, &cutoff(0))
        ],
        [json!(2), json!(3), json!(1)]
    );
    // Similarities below the cutoff are 0
    let similarity = "rapidfuzz_levenshtein_similarity";
    assert_eq!(
        [kitten(similarity, &cutoff(5)), kitten(similarity, &cutoff(4))],
        [json!(0), json!(4)]
    );
    // Normalized distances above the cutoff are 1, normalized similarities below it 0
    let fraction = |value| [("score_cutoff", double(value))];
    let normalized_distance = "rapidfuzz_levenshtein_normalized_distance";
    let normalized_similarity = "rapidfuzz_levenshtein_normalized_similarity";
    assert_eq!(
        [
            kitten(normalized_distance, &fraction(0.4)),
            kitten(normalized_distance, &fraction(0.5)),
            kitten(normalized_similarity, &fraction(0.6)),
            kitten(normalized_similarity, &fraction(0.5)),
        ],
        [
            json!(1.0),
            json!(0.42857142857142855),
            json!(0.0),
            json!(0.5714285714285714)
        ]
    );
    let test = |cutoff| {
        score(
            "rapidfuzz_ratio",
            "this is a test",
            "this is a test!",
            &fraction(cutoff),
        )
    };
    assert_eq!([test(97.0), test(96.0)], [json!(0.0), json!(96.55172413793103)]);
    assert_eq!(
        [
            score("rapidfuzz_jaro_winkler_distance", "duck", "duke", &fraction(0.1)),
            score("rapidfuzz_jaro_winkler_similarity", "duck", "duke", &fraction(0.9)),
        ],
        [json!(1.0), json!(0.0)]
    );
    // NULL is no cutoff
    assert_eq!(kitten(distance, &[]), json!(3));
    assert_eq!(kitten("rapidfuzz_ratio", &[]), json!(61.53846153846154));
}

#[test]
fn filters_with_the_cutoff() {
    let names = [
        Some("Jonathan"),
        Some("Johnathan"),
        Some("Jonathon"),
        Some("Nathan"),
        Some("Joan"),
    ];
    let distances = scores(
        "rapidfuzz_levenshtein_distance",
        &names,
        &[Some("Jonathan"); 5],
        &[("score_cutoff", int(1))],
    );
    let near = names
        .iter()
        .zip(&distances)
        .filter(|(_, distance)| distance.as_i64() <= Some(1));
    let mut near: Vec<_> = near.map(|(name, _)| name.unwrap()).collect();
    near.sort();
    assert_eq!(near, ["Johnathan", "Jonathan", "Jonathon"]);
}

#[test]
fn checks_the_cutoff() {
    let ratio = |cutoff| error("rapidfuzz_ratio", "a", "b", &[("score_cutoff", double(cutoff))]);
    assert_contains(
        &ratio(101.0),
        "rapidfuzz_ratio: score_cutoff must be between 0 and 100, got 101",
    );
    assert_contains(&ratio(-1.0), "rapidfuzz_ratio: score_cutoff must be between 0 and 100");
    assert_contains(
        &ratio(f64::NAN),
        "rapidfuzz_ratio: score_cutoff must be between 0 and 100",
    );
    let function = "rapidfuzz_levenshtein_normalized_distance";
    assert_contains(
        &error(function, "a", "b", &[("score_cutoff", double(1.5))]),
        "rapidfuzz_levenshtein_normalized_distance: score_cutoff must be between 0 and 1",
    );
    assert_contains(
        &error("rapidfuzz_levenshtein_distance", "a", "b", &[("score_cutoff", int(-1))]),
        "rapidfuzz_levenshtein_distance: score_cutoff must not be negative, got -1",
    );
}

#[test]
fn options_are_constants() {
    let arguments = vec![
        Arg::Column(texts(&[Some("Jonathan"), Some("Joan")])),
        Arg::Column(texts(&[Some("x"), Some("x")])),
        Arg::Column(Arc::new(Float64Array::from(vec![8.0, 4.0]))),
    ];
    let error = call("rapidfuzz_ratio", arguments).unwrap_err();
    assert_contains(&error, "rapidfuzz_ratio: score_cutoff must be a constant");
}

#[test]
fn weighs_the_levenshtein_edits() {
    let kitten = |function: &str, named: &[(&str, ArrayRef)]| score(function, "kitten", "sitting", named);
    let replace = [("replace_cost", int(2))];
    assert_eq!(kitten("rapidfuzz_levenshtein_distance", &replace), json!(5));
    assert_eq!(kitten("rapidfuzz_levenshtein_similarity", &replace), json!(8));
    let ones = [
        ("insert_cost", int(1)),
        ("delete_cost", int(1)),
        ("replace_cost", int(1)),
    ];
    assert_eq!(kitten("rapidfuzz_levenshtein_distance", &ones), json!(3));
    assert_eq!(
        kitten("rapidfuzz_levenshtein_normalized_distance", &replace),
        json!(0.38461538461538464)
    );
    assert_eq!(
        kitten("rapidfuzz_levenshtein_normalized_similarity", &replace),
        json!(0.6153846153846154)
    );
    // Insertions and deletions weigh differently, so the order of the arguments matters
    let delete = [("delete_cost", int(3))];
    assert_eq!(
        score("rapidfuzz_levenshtein_distance", "abc", "abcdef", &delete),
        json!(3)
    );
    assert_eq!(
        score("rapidfuzz_levenshtein_distance", "abcdef", "abc", &delete),
        json!(9)
    );
    // Also with a constant
    let column = texts(&[Some("abc"), Some("abcdef")]);
    for (constant_first, expected) in [(false, [json!(3), json!(0)]), (true, [json!(9), json!(0)])] {
        let mut arguments = vec![Arg::Column(column.clone()), Arg::Constant(text("abcdef"))];
        if constant_first {
            arguments.reverse();
        }
        arguments.extend(options("rapidfuzz_levenshtein_distance", &delete));
        assert_eq!(call("rapidfuzz_levenshtein_distance", arguments).unwrap(), expected);
    }
    let free = [
        ("insert_cost", int(0)),
        ("delete_cost", int(0)),
        ("replace_cost", int(0)),
    ];
    assert_eq!(score("rapidfuzz_levenshtein_distance", "abc", "xyz", &free), json!(0));
    assert_eq!(
        score("rapidfuzz_levenshtein_normalized_distance", "abc", "xyz", &free),
        json!(0.0)
    );
    assert_contains(
        &error("rapidfuzz_levenshtein_distance", "a", "b", &[("insert_cost", int(-1))]),
        "rapidfuzz_levenshtein_distance: insert_cost must not be negative, got -1",
    );
}

#[test]
fn pads_for_hamming() {
    assert_eq!(score("rapidfuzz_hamming_distance", "abc", "abcde", &[]), json!(2));
    assert_eq!(
        score("rapidfuzz_hamming_normalized_distance", "abc", "abcde", &[]),
        json!(0.4)
    );
    let no_pad = [("pad", boolean(false))];
    assert_eq!(
        score("rapidfuzz_hamming_distance", "karolin", "kathrin", &no_pad),
        json!(3)
    );
    assert_contains(
        &error("rapidfuzz_hamming_distance", "abc", "abcde", &no_pad),
        "rapidfuzz_hamming_distance: with pad := false both strings must have the same length, got 3 and 5 characters",
    );
    let error = try_scores(
        "rapidfuzz_hamming_similarity",
        &[Some("abc"), Some("abcdef")],
        &[Some("abc"); 2],
        &no_pad,
    );
    assert_contains(
        &error.unwrap_err(),
        "with pad := false both strings must have the same length",
    );
}

#[test]
fn weighs_the_prefix_for_jaro_winkler() {
    let martha = |named: &[(&str, ArrayRef)]| score("rapidfuzz_jaro_winkler_similarity", "martha", "marhta", named);
    assert_eq!(
        [
            martha(&[("prefix_weight", double(0.0))]),
            martha(&[]),
            martha(&[("prefix_weight", double(0.25))])
        ],
        [
            json!(0.9444444444444445),
            json!(0.9611111111111111),
            json!(0.9861111111111112)
        ]
    );
    // Without the bonus it is Jaro
    assert_eq!(
        score("rapidfuzz_jaro_similarity", "martha", "marhta", &[]),
        json!(0.9444444444444445)
    );
    let weight = |value| {
        error(
            "rapidfuzz_jaro_winkler_similarity",
            "a",
            "b",
            &[("prefix_weight", double(value))],
        )
    };
    assert_contains(
        &weight(0.3),
        "rapidfuzz_jaro_winkler_similarity: prefix_weight must be between 0 and 0.25, got 0.3",
    );
    assert_contains(&weight(-0.1), "prefix_weight must be between 0 and 0.25");
}

// test/sql/rapidfuzz_extract.test

const TEAMS: [Option<&str>; 3] = [Some("New York Jets"), Some("New York Giants"), Some("Dallas Cowboys")];

/// `rapidfuzz_extract(query, choices, scorer, top_k, score_cutoff)` or, without top_k, `rapidfuzz_extract_one`.
fn try_extract(
    query: Option<&str>,
    choices: Option<Vec<Option<&str>>>,
    scorer: Option<&str>,
    top_k: Option<Option<i64>>,
    cutoff: Option<f64>,
) -> Result<Value, String> {
    let mut arguments = vec![Arg::Column(texts(&[query])), Arg::Column(lists(&[choices]))];
    arguments.push(Arg::Constant(texts(&[scorer])));
    let function = match top_k {
        Some(top_k) => {
            arguments.push(Arg::Constant(Arc::new(Int64Array::from(vec![top_k]))));
            "rapidfuzz_extract"
        }
        None => "rapidfuzz_extract_one",
    };
    arguments.push(Arg::Constant(Arc::new(Float64Array::from(vec![cutoff]))));
    Ok(call(function, arguments)?.remove(0))
}

fn extract(
    query: &str,
    choices: &[Option<&str>],
    scorer: Option<&str>,
    top_k: Option<i64>,
    cutoff: Option<f64>,
) -> Value {
    try_extract(Some(query), Some(choices.to_vec()), scorer, Some(top_k), cutoff).unwrap()
}

fn extract_one(query: &str, choices: &[Option<&str>], scorer: Option<&str>, cutoff: Option<f64>) -> Value {
    try_extract(Some(query), Some(choices.to_vec()), scorer, None, cutoff).unwrap()
}

fn matches(matches: &[(&str, f64, usize)]) -> Value {
    let matches = matches
        .iter()
        .map(|(choice, score, index)| json!({"choice": choice, "score": score, "choice_index": index}));
    Value::Array(matches.collect())
}

#[test]
fn extracts_the_best_matches() {
    assert_eq!(
        extract("new york jets", &TEAMS, Some("token_sort_ratio"), Some(2), None),
        matches(&[
            ("New York Jets", 76.92307692307692, 1),
            ("New York Giants", 64.28571428571428, 2)
        ])
    );
    // WRatio by default, at most 5
    let cowboys = matches(&[
        ("Dallas Cowboys", 83.07692307692308, 3),
        ("New York Jets", 30.000000000000004, 1),
        ("New York Giants", 27.692307692307693, 2),
    ]);
    assert_eq!(extract("cowboys", &TEAMS, None, None, None), cowboys);
    let best = matches(&[("Dallas Cowboys", 83.07692307692308, 3)]);
    assert_eq!(extract_one("cowboys", &TEAMS, None, None), best[0]);
    // NULL choices are skipped but keep their position; DuckDB's top_k := NULL is all, here a large top_k
    let cafes = [Some("cafe"), None, Some("caffè"), Some("café"), Some("tea")];
    assert_eq!(
        extract(
            "café",
            &cafes,
            Some("levenshtein_normalized_similarity"),
            Some(10),
            None
        ),
        matches(&[("café", 1.0, 4), ("cafe", 0.75, 1), ("caffè", 0.6, 3), ("tea", 0.0, 5)])
    );
    let names = [Some("marhta"), Some("martha"), Some("mart")];
    assert_eq!(
        extract(
            "martha",
            &names,
            Some("jaro_winkler_normalized_similarity"),
            Some(2),
            None
        ),
        matches(&[("martha", 1.0, 2), ("marhta", 0.9611111111111111, 1)])
    );
    // Ties keep the order of the choices
    assert_eq!(
        extract(
            "aaa",
            &[Some("aab"), Some("aba"), Some("baa")],
            Some("ratio"),
            None,
            None
        ),
        matches(&[
            ("aab", 66.66666666666667, 1),
            ("aba", 66.66666666666667, 2),
            ("baa", 66.66666666666667, 3)
        ])
    );
    // The cutoff drops weak matches; extract_one is NULL when nothing qualifies
    assert_eq!(extract("new york", &TEAMS, None, None, Some(80.0)), json!([]));
    assert_eq!(extract_one("zzz", &TEAMS, None, Some(50.0)), json!(null));
    assert_eq!(extract("cowboys", &TEAMS, None, None, Some(50.0)), best);
    // Scorer names in any case
    assert_eq!(
        extract_one("cowboys", &[Some("Dallas Cowboys")], Some("WRatio"), None)["score"],
        json!(83.07692307692308)
    );
    assert_eq!(extract_one("giants", &TEAMS, None, None)["choice_index"], json!(2));
}

#[test]
fn extracts_from_null_and_empty_lists() {
    let null = try_extract(None, Some(vec![Some("a")]), None, Some(None), None).unwrap();
    let null_list = try_extract(Some("a"), None, None, Some(None), None).unwrap();
    assert_eq!([null, null_list], [json!(null), json!(null)]);
    assert_eq!(extract("a", &[], None, None, None), json!([]));
    assert_eq!(extract_one("a", &[None], None, None), json!(null));
}

#[test]
fn extracts_for_every_row() {
    let queries = texts(&[Some("jets"), Some("giants"), Some("cowboys"), None]);
    let choices = lists(&vec![Some(TEAMS.to_vec()); 4]);
    let arguments = vec![
        Arg::Column(queries),
        Arg::Column(choices),
        Arg::Constant(text("partial_ratio")),
        Arg::Constant(new_null_array(&DataType::Float64, 1)),
    ];
    let best = call("rapidfuzz_extract_one", arguments).unwrap();
    let choices: Vec<_> = best.iter().map(|best| best["choice"].clone()).collect();
    assert_eq!(
        choices,
        [
            json!("New York Jets"),
            json!("New York Giants"),
            json!("Dallas Cowboys"),
            json!(null)
        ]
    );
    // A constant list
    let arguments = vec![
        Arg::Column(texts(&[Some("cowboys")])),
        Arg::Constant(lists(&[Some(TEAMS.to_vec())])),
        Arg::Constant(new_null_array(&DataType::Utf8, 1)),
        Arg::Constant(new_null_array(&DataType::Float64, 1)),
    ];
    let mut call = Call::new(Kind::Scalar, "rapidfuzz_extract_one");
    for argument in arguments {
        call.arguments.push(match argument {
            Arg::Column(column) => Argument::Input(input(&[column])),
            Arg::Constant(value) => Argument::Constant(value),
        });
    }
    let output = session().run(&call, &()).unwrap();
    let text = output
        .one_batch()
        .unwrap()
        .column(0)
        .as_string::<i32>()
        .value(0)
        .to_owned();
    // The fields in the order of DuckDB's struct
    assert_eq!(
        text,
        r#"{"choice":"Dallas Cowboys","score":83.07692307692308,"choice_index":3}"#
    );
}

#[test]
fn checks_the_arguments_of_extract() {
    let error =
        |scorer, top_k, cutoff| try_extract(Some("a"), Some(vec![Some("b")]), scorer, top_k, cutoff).unwrap_err();
    assert_contains(
        &error(Some("levenshtein_distance"), Some(None), None),
        "rapidfuzz_extract: unknown scorer 'levenshtein_distance', expected one of:",
    );
    assert_contains(
        &error(None, Some(Some(0)), None),
        "rapidfuzz_extract: top_k must be at least 1, got 0",
    );
    assert_contains(
        &error(Some("levenshtein_normalized_similarity"), Some(None), Some(2.0)),
        "rapidfuzz_extract: score_cutoff for scorer 'levenshtein_normalized_similarity' must be between 0 and 1, got 2",
    );
}

// test/sql/rapidfuzz_alignment.test

fn align(function: &str, s1: &str, s2: &str) -> Value {
    call(function, vec![Arg::Column(text(s1)), Arg::Column(text(s2))])
        .unwrap()
        .remove(0)
}

fn editops(ops: &[(&str, usize, usize)]) -> Value {
    let ops = ops
        .iter()
        .map(|(op, s1, s2)| json!({"operation": op, "s1_pos": s1, "s2_pos": s2}));
    Value::Array(ops.collect())
}

fn opcodes(ops: &[(&str, usize, usize, usize, usize)]) -> Value {
    let ops = ops.iter().map(|(op, s1_start, s1_end, s2_start, s2_end)| {
        json!({"operation": op, "s1_start": s1_start, "s1_end": s1_end, "s2_start": s2_start, "s2_end": s2_end})
    });
    Value::Array(ops.collect())
}

fn alignment(score: f64, s1_start: usize, s1_end: usize, s2_start: usize, s2_end: usize) -> Value {
    json!({"score": score, "s1_start": s1_start, "s1_end": s1_end, "s2_start": s2_start, "s2_end": s2_end})
}

#[test]
fn finds_the_edit_operations() {
    assert_eq!(
        align("rapidfuzz_levenshtein_editops", "kitten", "sitting"),
        editops(&[("replace", 0, 0), ("replace", 4, 4), ("insert", 6, 6)])
    );
    assert_eq!(
        align("rapidfuzz_levenshtein_opcodes", "kitten", "sitting"),
        opcodes(&[
            ("replace", 0, 1, 0, 1),
            ("equal", 1, 4, 1, 4),
            ("replace", 4, 5, 4, 5),
            ("equal", 5, 6, 5, 6),
            ("insert", 6, 6, 6, 7),
        ])
    );
    assert_eq!(
        align("rapidfuzz_indel_editops", "kitten", "sitting"),
        editops(&[
            ("insert", 0, 0),
            ("delete", 0, 1),
            ("insert", 4, 4),
            ("delete", 4, 5),
            ("insert", 6, 6)
        ])
    );
    assert_eq!(
        align("rapidfuzz_indel_opcodes", "kitten", "sitting"),
        opcodes(&[
            ("insert", 0, 0, 0, 1),
            ("delete", 0, 1, 1, 1),
            ("equal", 1, 4, 1, 4),
            ("insert", 4, 4, 4, 5),
            ("delete", 4, 5, 5, 5),
            ("equal", 5, 6, 5, 6),
            ("insert", 6, 6, 6, 7),
        ])
    );
    assert_eq!(
        align("rapidfuzz_partial_ratio_alignment", "a certain string", "cetain"),
        alignment(83.33333333333334, 2, 8, 0, 6)
    );
    // Positions count characters
    assert_eq!(
        align("rapidfuzz_levenshtein_editops", "café", "cafe"),
        editops(&[("replace", 3, 3)])
    );
    assert_eq!(
        align("rapidfuzz_levenshtein_editops", "日本", "日本語"),
        editops(&[("insert", 2, 2)])
    );
    assert_eq!(
        align("rapidfuzz_partial_ratio_alignment", "東京タワー", "東京"),
        alignment(100.0, 0, 2, 0, 2)
    );
    assert_eq!(
        align("rapidfuzz_partial_ratio_alignment", "the quick brown fox", "quack")["s1_start"],
        json!(4)
    );
    assert_eq!(align("rapidfuzz_levenshtein_editops", "", ""), json!([]));
    assert_eq!(align("rapidfuzz_levenshtein_opcodes", "", ""), json!([]));
    assert_eq!(
        align("rapidfuzz_partial_ratio_alignment", "", ""),
        alignment(100.0, 0, 0, 0, 0)
    );
    assert_eq!(
        align("rapidfuzz_levenshtein_opcodes", "abc", "abc"),
        opcodes(&[("equal", 0, 3, 0, 3)])
    );
    let editops = call(
        "rapidfuzz_levenshtein_editops",
        vec![
            Arg::Column(texts(&[Some("kitten"), Some("flaw"), None, Some("x")])),
            Arg::Column(texts(&[Some("sitting"), Some("lawn"), Some("x"), None])),
        ],
    )
    .unwrap();
    let lengths: Vec<_> = editops.iter().map(|ops| ops.as_array().map(Vec::len)).collect();
    assert_eq!(lengths, [Some(3), Some(2), None, None]);
}

// test/sql/rapidfuzz_unicode.test

#[test]
fn counts_characters() {
    let cases = [
        ("rapidfuzz_levenshtein_distance", "café", "cafe", json!(1)),
        ("rapidfuzz_levenshtein_similarity", "café", "cafe", json!(3)),
        (
            "rapidfuzz_levenshtein_normalized_similarity",
            "café",
            "cafe",
            json!(0.75),
        ),
        ("rapidfuzz_hamming_distance", "日本語", "日本人", json!(1)),
        ("rapidfuzz_indel_distance", "😀🦆", "🦆😀", json!(2)),
        ("rapidfuzz_lcs_seq_similarity", "😀a😃b", "a😀b😃", json!(2)),
        ("rapidfuzz_prefix_similarity", "ñandú", "ñandu", json!(4)),
        ("rapidfuzz_postfix_similarity", "crème brûlée", "brûlée", json!(6)),
        (
            "rapidfuzz_jaro_winkler_similarity",
            "Müller",
            "Mueller",
            json!(0.8042857142857143),
        ),
        ("rapidfuzz_ratio", "naïve café", "naive cafe", json!(80.0)),
        ("rapidfuzz_partial_ratio", "東京タワー", "東京", json!(100.0)),
        ("rapidfuzz_token_sort_ratio", "東京 タワー", "タワー 東京", json!(100.0)),
    ];
    for (function, s1, s2, expected) in cases {
        assert_eq!(score(function, s1, s2, &[]), expected, "{function}({s1}, {s2})");
    }
    assert_eq!(
        score(
            "rapidfuzz_hamming_distance",
            "日本語",
            "日本人",
            &[("pad", boolean(false))]
        ),
        json!(1)
    );
    let words = [Some("cafe"), Some("café"), Some("CAFÉ"), Some("kaffee"), Some("")];
    let distance = "rapidfuzz_levenshtein_distance";
    let column = |constant: &str, first: bool| {
        let mut arguments = vec![Arg::Column(texts(&words)), Arg::Constant(text(constant))];
        if first {
            arguments.reverse();
        }
        arguments.extend(options(distance, &[]));
        call(distance, arguments).unwrap()
    };
    assert_eq!(
        column("café", false),
        [json!(1), json!(0), json!(4), json!(4), json!(4)]
    );
    assert_eq!(column("cafe", true), [json!(0), json!(1), json!(4), json!(3), json!(4)]);
    let mut arguments = vec![Arg::Column(texts(&words)), Arg::Constant(text("café"))];
    arguments.extend(options("rapidfuzz_ratio", &[]));
    assert_eq!(
        call("rapidfuzz_ratio", arguments).unwrap(),
        [json!(75.0), json!(100.0), json!(0.0), json!(40.0), json!(0.0)]
    );
}

// test/sql/rapidfuzz_cached.test: DuckDB scores a constant with cached scorers, which must not change the scores

/// Every scorer of the extension
fn scorers() -> Vec<String> {
    let ratios = [
        "ratio",
        "partial_ratio",
        "token_sort_ratio",
        "partial_token_sort_ratio",
        "token_set_ratio",
        "partial_token_set_ratio",
        "token_ratio",
        "partial_token_ratio",
        "wratio",
        "qratio",
    ];
    let families = [
        "levenshtein",
        "damerau_levenshtein",
        "osa",
        "indel",
        "lcs_seq",
        "hamming",
        "jaro",
        "jaro_winkler",
        "prefix",
        "postfix",
    ];
    let variants = ["distance", "similarity", "normalized_distance", "normalized_similarity"];
    let mut scorers: Vec<_> = ratios.iter().map(|ratio| format!("rapidfuzz_{ratio}")).collect();
    for family in families {
        scorers.extend(variants.iter().map(|variant| format!("rapidfuzz_{family}_{variant}")));
    }
    scorers
}

#[test]
fn scores_constants_like_columns() {
    let strings: Vec<String> = (0..60)
        .map(|i: usize| {
            let text: String = (0..i % 23)
                .map(|j| ['a', 'é', '日', ' ', 'b', '3'][(i * 7 + j * j) % 6])
                .collect();
            text
        })
        .collect();
    let mut column: Vec<Option<&str>> = strings.iter().map(|text| Some(text.as_str())).collect();
    column[17] = None;
    for function in scorers() {
        for pattern in ["é日 3f c0ffee 42", "plain ascii 0123"] {
            for constant_first in [false, true] {
                let mut constant = vec![Arg::Column(texts(&column)), Arg::Constant(text(pattern))];
                let mut columns = vec![
                    Arg::Column(texts(&column)),
                    Arg::Column(texts(&vec![Some(pattern); column.len()])),
                ];
                if constant_first {
                    constant.reverse();
                    columns.reverse();
                }
                constant.extend(options(&function, &[]));
                columns.extend(options(&function, &[]));
                assert_eq!(
                    call(&function, constant).unwrap(),
                    call(&function, columns).unwrap(),
                    "{function}"
                );
            }
        }
    }
}

// tests/expected.json: the results of Python's rapidfuzz

fn expected() -> Value {
    let path = std::env::var_os("EXPECTED_JSON").expect("EXPECTED_JSON is set by bazel test");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The constant of an option or a cutoff in the JSON of Python.
fn constant(value: &Value, data_type: &DataType) -> ArrayRef {
    match (value, data_type) {
        (Value::Null, _) => new_null_array(data_type, 1),
        (_, DataType::Int64) => int(value.as_i64().unwrap()),
        (_, DataType::Float64) => double(value.as_f64().unwrap()),
        (_, DataType::Boolean) => boolean(value.as_bool().unwrap()),
        _ => unreachable!(),
    }
}

#[test]
fn scores_like_python() {
    let expected = expected();
    let pairs: Vec<(&str, &str)> = expected["pairs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| (pair[0].as_str().unwrap(), pair[1].as_str().unwrap()))
        .collect();
    let mut calls = 0;
    for (function, rows) in expected["scores"].as_object().unwrap() {
        let parameters = parameters(function);
        // The rows by their options and cutoff, which are constants
        let mut groups: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
        for row in rows.as_array().unwrap() {
            groups.entry(json!([row[1], row[2]]).to_string()).or_default().push(row);
        }
        for rows in groups.values() {
            let (options, cutoff) = (rows[0][1].as_array().unwrap(), &rows[0][2]);
            let s1: Vec<_> = rows
                .iter()
                .map(|row| Some(pairs[row[0].as_u64().unwrap() as usize].0))
                .collect();
            let s2: Vec<_> = rows
                .iter()
                .map(|row| Some(pairs[row[0].as_u64().unwrap() as usize].1))
                .collect();
            let mut arguments = vec![Arg::Column(texts(&s1)), Arg::Column(texts(&s2))];
            let values = options.iter().chain([cutoff]);
            arguments.extend(
                values
                    .zip(&parameters)
                    .map(|(value, (_, data_type))| Arg::Constant(constant(value, data_type))),
            );
            let scores = call(function, arguments).unwrap();
            calls += 1;
            for ((row, score), (s1, s2)) in rows.iter().zip(scores).zip(s1.iter().zip(&s2)) {
                assert_eq!(score, row[3], "{function}({s1:?}, {s2:?}, {options:?}, {cutoff})");
            }
        }
    }
    assert!(calls > 50 * 20, "{calls} calls");
}

#[test]
fn aligns_like_python() {
    let expected = expected();
    let pairs = expected["pairs"].as_array().unwrap();
    let s1: Vec<_> = pairs.iter().map(|pair| pair[0].as_str()).collect();
    let s2: Vec<_> = pairs.iter().map(|pair| pair[1].as_str()).collect();
    for function in [
        "levenshtein_editops",
        "levenshtein_opcodes",
        "indel_editops",
        "indel_opcodes",
        "partial_ratio_alignment",
    ] {
        let arguments = vec![Arg::Column(texts(&s1)), Arg::Column(texts(&s2))];
        let results = call(&format!("rapidfuzz_{function}"), arguments).unwrap();
        for (i, result) in results.iter().enumerate() {
            let python = &expected["alignments"][i][function];
            let n = |value: &Value, j: usize| value[j].as_u64().unwrap() as usize;
            let ops = python.as_array().unwrap().iter();
            let expected = match function {
                "partial_ratio_alignment" => {
                    let score = python[0].as_f64().unwrap();
                    alignment(score, n(python, 1), n(python, 2), n(python, 3), n(python, 4))
                }
                _ if function.ends_with("editops") => {
                    let ops = ops.map(|op| (op[0].as_str().unwrap(), n(op, 1), n(op, 2)));
                    editops(&ops.collect::<Vec<_>>())
                }
                _ => {
                    let ops = ops.map(|op| (op[0].as_str().unwrap(), n(op, 1), n(op, 2), n(op, 3), n(op, 4)));
                    opcodes(&ops.collect::<Vec<_>>())
                }
            };
            assert_eq!(*result, expected, "{function}({:?}, {:?})", s1[i], s2[i]);
        }
    }
}

#[test]
fn extracts_like_python() {
    for case in expected()["extracts"].as_array().unwrap() {
        let query = case[0].as_str();
        let choices: Vec<_> = case[1].as_array().unwrap().iter().map(Value::as_str).collect();
        let (scorer, cutoff, top_k) = (case[2].as_str(), case[3].as_f64(), case[4].as_i64());
        // NULL is 5, the default
        let result = try_extract(query, Some(choices), scorer, Some(top_k), cutoff).unwrap();
        let python = case[5].as_array().unwrap().iter();
        let python = python.map(|m| json!({"choice": m[0], "score": m[1], "choice_index": m[2]}));
        assert_eq!(result, Value::Array(python.collect()), "{case}");
    }
}
