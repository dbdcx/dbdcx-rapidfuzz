# rapidfuzz

A [dbdcx](https://github.com/dbdcx/dbdc-extension-sdk) extension for fuzzy string matching, a port of the DuckDB
extension [rapidfuzz](https://github.com/query-farm/rapidfuzz) of Query.Farm, version 2.0. It has its 57 scalar
functions, with their names and the order of their arguments, so queries carry over; what differs is
[below](#differences-from-duckdb).

```sql
SELECT rapidfuzz_wratio('this is a test', 'this is a new test!!!');   -- 85.5
SELECT rapidfuzz_levenshtein_distance('café', 'cafe');                -- 1, scores count characters
SELECT rapidfuzz_extract_one('cowboys', ['New York Jets', 'New York Giants', 'Dallas Cowboys']);
-- {"choice":"Dallas Cowboys","score":83.07692307692308,"choice_index":3}
```

The scores are those of [RapidFuzz](https://github.com/rapidfuzz/rapidfuzz-cpp), which DuckDB's extension uses. The
metrics come from the crate [rapidfuzz](https://github.com/rapidfuzz/rapidfuzz-rs) 0.5, a port of rapidfuzz-cpp by its
author. The ratios of `rapidfuzz.fuzz`, the edit operations, and how the variants and the score cutoffs follow from the
metrics are translations of rapidfuzz-cpp 3.3.4, so they have the same results, to the bit. Strings are compared by
characters, Unicode code points, like in DuckDB's extension and in Python.

rapidfuzz-cpp is Copyright © 2020-present Max Bachmann and Copyright © 2011 Adam Cohen, DuckDB's extension Copyright
2018-2025 Stichting DuckDB Foundation, both under the MIT license: [LICENSES](../LICENSES). The files that translate
them say so.

## Functions

### Ratios

`rapidfuzz_<ratio>(s1, s2, score_cutoff)`, a Double from 0 to 100, like `rapidfuzz.fuzz` of Python:

| Function | |
| --- | --- |
| `rapidfuzz_ratio` | The normalized Indel similarity |
| `rapidfuzz_partial_ratio` | The best ratio of the shorter string against the substrings of the longer one of its length |
| `rapidfuzz_token_sort_ratio` | The ratio of the strings with their words sorted |
| `rapidfuzz_partial_token_sort_ratio` | The partial ratio of the strings with their words sorted |
| `rapidfuzz_token_set_ratio` | Compares the sets of words: 100 if those of one string are a subset of the other |
| `rapidfuzz_partial_token_set_ratio` | The partial ratio of the sets of words: 100 if they have a word in common |
| `rapidfuzz_token_ratio` | The higher of the token sort and the token set ratio |
| `rapidfuzz_partial_token_ratio` | The higher of the partial token sort and the partial token set ratio |
| `rapidfuzz_wratio` | `WRatio`: the ratio, partial and token scores weighted by the ratio of the lengths. A good default |
| `rapidfuzz_qratio` | `QRatio`: the ratio, but 0 if a string is empty |

Words are what is between whitespace, that of Unicode.

### Metrics

`rapidfuzz_<metric>_<variant>(s1, s2, <options>, score_cutoff)` for 10 metrics and 4 variants:

| Metric | Options | |
| --- | --- | --- |
| `levenshtein` | `insert_cost`, `delete_cost`, `replace_cost` | Insertions, deletions and substitutions, weighted by the costs, 1 by default |
| `damerau_levenshtein` | | Also swapping two characters, with edits between them |
| `osa` | | Optimal String Alignment: also swapping two adjacent characters |
| `indel` | | Insertions and deletions |
| `lcs_seq` | | The longest common subsequence |
| `hamming` | `pad` | The positions where the characters differ. With `pad`, true by default, the shorter string is padded, else strings of different lengths are an error |
| `jaro` | | Jaro, from the characters in common and their transpositions |
| `jaro_winkler` | `prefix_weight` | Jaro with a bonus for a common prefix of up to 4 characters, weighted by `prefix_weight`, 0.1 by default, at most 0.25 |
| `prefix` | | The length of the common prefix |
| `postfix` | | The length of the common suffix |

| Variant | |
| --- | --- |
| `distance` | 0 for equal strings. A BigInt, of Jaro and Jaro-Winkler a Double up to 1 |
| `similarity` | Higher if more alike. A BigInt, of Jaro and Jaro-Winkler a Double up to 1 |
| `normalized_distance` | A Double from 0 for equal strings to 1 |
| `normalized_similarity` | A Double from 0 to 1 for equal strings |

`score_cutoff` lets RapidFuzz stop early on poor matches. Distances above it are `score_cutoff + 1`, or 1 if they are
Doubles; similarities below it are 0. Its type is that of the scores; it is at least 0, at most 100 for the ratios and
1 for the other Doubles. A NULL cutoff, or none, is none.

### Edit operations

`(s1, s2)`, JSON. Positions count characters from 0, ranges exclude their end. The edits are those of rapidfuzz-cpp:
the same, not only as many.

| Function | |
| --- | --- |
| `rapidfuzz_levenshtein_editops` | The edits that turn s1 into s2: `[{"operation":"replace","s1_pos":0,"s2_pos":0}, …]`, the operation `replace`, `insert` or `delete` |
| `rapidfuzz_levenshtein_opcodes` | The blocks that turn s1 into s2: `[{"operation":"equal","s1_start":1,"s1_end":4,"s2_start":1,"s2_end":4}, …]`, the operation also `equal` |
| `rapidfuzz_indel_editops` | The same with insertions and deletions |
| `rapidfuzz_indel_opcodes` | The same with insertions and deletions |
| `rapidfuzz_partial_ratio_alignment` | The partial ratio and the substrings that have it: `{"score":83.33333333333334,"s1_start":2,"s1_end":8,"s2_start":0,"s2_end":6}` |

### Best matches

`rapidfuzz_extract(query, choices, scorer, top_k, score_cutoff)` and `rapidfuzz_extract_one(query, choices, scorer,
score_cutoff)`, like `rapidfuzz.process.extract` and `extractOne` of Python. `choices` is an array of Varchar.

- `scorer` is a ratio, e.g. `token_set_ratio`, or a normalized similarity, e.g. `jaro_winkler_normalized_similarity`,
  in any case; `wratio` by default. The options are their defaults.
- `rapidfuzz_extract` returns the best `top_k` matches, 5 by default, best first:
  `[{"choice":"Dallas Cowboys","score":83.07692307692308,"choice_index":3}, …]`. `choice_index` is the position in the
  list, from 1. Ties keep the order of the list; NULL choices and those below `score_cutoff` are skipped.
- `rapidfuzz_extract_one` returns the best match as an object, or NULL if no choice qualifies.

A NULL query or list has a NULL result.

## Types

| Argument or result | Type |
| --- | --- |
| `s1`, `s2`, `query`, `scorer` | Varchar |
| `choices` | Array of Varchar |
| `insert_cost`, `delete_cost`, `replace_cost`, `top_k` | BigInt |
| `pad` | Bool |
| `prefix_weight` | Double |
| `score_cutoff` | That of the scores: BigInt or Double |
| Results of the ratios and metrics | BigInt for counts of characters, else Double, as in DuckDB's extension |
| Results of the edit operations and best matches | JSON |

A NULL string has a NULL score.

## Differences from DuckDB

- **The options are optional parameters.** In DuckDB they are keyword-only: `rapidfuzz_ratio(a, b, score_cutoff :=
  90)`. A manifest of dbdcx has parameters in order, with names, and those after the strings are optional. Hosts that
  take arguments by name take them as in DuckDB; others by position, with NULL for those left out, e.g.
  `rapidfuzz_levenshtein_distance(a, b, NULL, NULL, NULL, 2)` for a cutoff of 2. The parameters are in DuckDB's order,
  the options before `score_cutoff`. Like in DuckDB, the options are constants.
- **NULL is the default.** A call that leaves out an optional parameter passes NULL, so NULL is the default: costs of 1,
  `pad` true, a `prefix_weight` of 0.1, the scorer `wratio`. DuckDB has errors for them. DuckDB's `top_k := NULL`
  returns all matches; here NULL is 5: pass a `top_k` of at least the length of the list.
- **JSON for structs.** The manifest has no structs, so the results that are structs or lists of structs in DuckDB are
  JSON, with the same fields in the same order: the edit operations, `rapidfuzz_partial_ratio_alignment`,
  `rapidfuzz_extract` and `rapidfuzz_extract_one`. DuckDB's `rapidfuzz_extract_one(q, c).choice` is
  `rapidfuzz_extract_one(q, c)->>'choice'` or what the host has for JSON. `choices` is an array, DuckDB's list.
- **No telemetry.** DuckDB's extension sends the version of DuckDB to Query.Farm when it loads; this one sends nothing.
- **Long strings in the edit operations.** For strings whose matrix of edits is large rapidfuzz-cpp uses Hirschberg's
  algorithm, which can choose other edits of the same distance. The extension always has the full matrix, two bits a
  cell, and refuses strings whose parts between their common prefix and suffix have more than 64 Mi cells, e.g. 8192
  characters each.
- **Costs of Levenshtein.** The module is 32 bits: a weighted distance must fit into 32 bits, else the call is an
  error.
- **No cached scorers.** DuckDB prepares a constant string once for the scorers. The extension scores every pair; the
  results are the same, which DuckDB's tests check too.

The categories and examples of `duckdb_functions()` are the descriptions and examples of the manifest, `dbdcx.yaml`.

## Build and test

```
bazel build -c opt //:rapidfuzz   # bazel-bin/rapidfuzz.wasm
bazel test //...
```

- `scores_test` runs the compiled extension with `dbdcx-driver`. It has the cases of DuckDB's tests, `test/sql`, with
  their results, and compares every function with the results of Python's rapidfuzz 3.14.6, which has rapidfuzz-cpp
  3.3.4 like DuckDB's extension, for 60 pairs of random strings, with options and cutoffs, in `tests/expected.json`.
  `tests/expected.py` writes it: `uv run --with rapidfuzz==3.14.6 python3 tests/expected.py > tests/expected.json`.
  It also checks that a constant string scores like a column.
- `unit_test` tests the translations on their own.
- `browser_test_chromium`, `browser_test_firefox` and `browser_test_webkit` run the extension in browsers: ratios,
  metrics, edit operations and best matches with known results, options and cutoffs as constants, NULLs, and arguments
  of other types, which the host rejects.
- `hyper_test_chromium` runs SQL on the extension in Hyper ([tests/hyper.mjs](../tests/hyper.mjs)), with the hyperdb-wasm
  of the SDK.

`bazel run @dbdcx//bazel:rustfmt` formats the code.

Keep the SDK commit in `MODULE.bazel`, `.github/workflows/build.yml` and `.github/workflows/release.yml` in sync.
To build against a local checkout, add this to `.bazelrc.user`, which git ignores:

```
common --override_module=dbdcx=/absolute/path/to/dbdc-extension-sdk
```
