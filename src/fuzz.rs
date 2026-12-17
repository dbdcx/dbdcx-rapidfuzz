//! The ratios of rapidfuzz.fuzz, from 0 to 100, which the crate rapidfuzz does not have. They take the score cutoff
//! all the way down, like rapidfuzz-cpp, which returns 0 below it: the scorers that combine others raise it as they go.
//!
//! Translated from rapidfuzz-cpp 3.3.4 (rapidfuzz/fuzz_impl.hpp, details/common_impl.hpp and
//! details/SplittedSentenceView.hpp). Copyright © 2020-present Max Bachmann, Copyright © 2011 Adam Cohen, under the MIT
//! license in LICENSES/rapidfuzz-cpp.txt.

use std::collections::HashSet;

use rapidfuzz::distance::indel;

use crate::metrics::{distance_cutoff, norm_sim_to_norm_dist, similarity_cutoff};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(clippy::enum_variant_names, reason = "the names of rapidfuzz")]
pub enum Ratio {
    Ratio,
    PartialRatio,
    TokenSortRatio,
    PartialTokenSortRatio,
    TokenSetRatio,
    PartialTokenSetRatio,
    TokenRatio,
    PartialTokenRatio,
    WRatio,
    QRatio,
}

impl Ratio {
    pub const ALL: [Self; 10] = [
        Self::Ratio,
        Self::PartialRatio,
        Self::TokenSortRatio,
        Self::PartialTokenSortRatio,
        Self::TokenSetRatio,
        Self::PartialTokenSetRatio,
        Self::TokenRatio,
        Self::PartialTokenRatio,
        Self::WRatio,
        Self::QRatio,
    ];

    /// As in the names of the functions, e.g. `rapidfuzz_token_sort_ratio`
    pub fn name(self) -> &'static str {
        match self {
            Self::Ratio => "ratio",
            Self::PartialRatio => "partial_ratio",
            Self::TokenSortRatio => "token_sort_ratio",
            Self::PartialTokenSortRatio => "partial_token_sort_ratio",
            Self::TokenSetRatio => "token_set_ratio",
            Self::PartialTokenSetRatio => "partial_token_set_ratio",
            Self::TokenRatio => "token_ratio",
            Self::PartialTokenRatio => "partial_token_ratio",
            Self::WRatio => "wratio",
            Self::QRatio => "qratio",
        }
    }

    pub fn score(self, s1: &[char], s2: &[char], cutoff: f64) -> f64 {
        match self {
            Self::Ratio => ratio(s1, s2, cutoff),
            Self::PartialRatio => partial_ratio(s1, s2, cutoff),
            Self::TokenSortRatio => token_sort_ratio(s1, s2, cutoff),
            Self::PartialTokenSortRatio => partial_token_sort_ratio(s1, s2, cutoff),
            Self::TokenSetRatio => token_set_ratio(s1, s2, cutoff),
            Self::PartialTokenSetRatio => partial_token_set_ratio(s1, s2, cutoff),
            Self::TokenRatio => token_ratio(s1, s2, cutoff),
            Self::PartialTokenRatio => partial_token_ratio(s1, s2, cutoff),
            Self::WRatio => wratio(s1, s2, cutoff),
            Self::QRatio => qratio(s1, s2, cutoff),
        }
    }
}

/// The best partial ratio and where it is: `s1[src_start..src_end]` against `s2[dest_start..dest_end]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Alignment {
    pub score: f64,
    pub src_start: usize,
    pub src_end: usize,
    pub dest_start: usize,
    pub dest_end: usize,
}

impl Alignment {
    fn swapped(self) -> Self {
        Self {
            src_start: self.dest_start,
            src_end: self.dest_end,
            dest_start: self.src_start,
            dest_end: self.src_end,
            ..self
        }
    }
}

/// The Indel distance, as rapidfuzz-cpp returns it with a cutoff.
fn indel_distance(s1: &[char], s2: &[char], cutoff: usize) -> usize {
    distance_cutoff(indel::distance(s1.iter().copied(), s2.iter().copied()), cutoff)
}

/// `Indel::normalized_similarity` of rapidfuzz-cpp, with a cutoff from 0 to 1.
fn indel_normalized_similarity(s1: &[char], s2: &[char], cutoff: f64) -> f64 {
    let distance_cutoff = norm_sim_to_norm_dist(cutoff);
    let maximum = s1.len() + s2.len();
    let distance = indel_distance(s1, s2, (maximum as f64 * distance_cutoff).ceil() as usize);
    let distance = if maximum != 0 {
        distance as f64 / maximum as f64
    } else {
        0.0
    };
    let distance = if distance <= distance_cutoff { distance } else { 1.0 };
    similarity_cutoff(1.0 - distance, cutoff)
}

/// The normalized Indel similarity, from 0 to 100.
pub fn ratio(s1: &[char], s2: &[char], cutoff: f64) -> f64 {
    indel_normalized_similarity(s1, s2, cutoff / 100.0) * 100.0
}

/// A ratio from 0 to 100 for an Indel distance.
fn norm_distance(distance: usize, lensum: usize, cutoff: f64) -> f64 {
    let score = if lensum > 0 {
        100.0 - 100.0 * distance as f64 / lensum as f64
    } else {
        100.0
    };
    similarity_cutoff(score, cutoff)
}

fn score_cutoff_to_distance(cutoff: f64, lensum: usize) -> usize {
    (lensum as f64 * (1.0 - cutoff / 100.0)).ceil() as usize
}

/// The best ratio of s1 against the substrings of s2 of its length, or of the prefixes and suffixes of s2 that are
/// shorter, for s1 not longer than s2. The windows of the full length are searched by halving the ranges between them
/// whose scores could still improve.
fn partial_ratio_impl(s1: &[char], s2: &[char], s1_chars: &HashSet<char>, mut cutoff: f64) -> Alignment {
    let (len1, len2) = (s1.len(), s2.len());
    let mut result = Alignment {
        score: 0.0,
        src_start: 0,
        src_end: len1,
        dest_start: 0,
        dest_end: len1,
    };
    if len2 > len1 {
        let maximum = len1 * 2;
        let norm_cutoff_sim = norm_sim_to_norm_dist(cutoff / 100.0);
        let mut cutoff_distance = (maximum as f64 * norm_cutoff_sim).ceil() as usize;
        let mut best_distance = usize::MAX;
        let mut scores = vec![usize::MAX; len2 - len1];
        let mut windows = vec![(0, len2 - len1 - 1)];
        let mut new_windows = vec![];
        while !windows.is_empty() {
            for &(first, second) in &windows {
                for start in [first, second] {
                    if scores[start] != usize::MAX {
                        continue;
                    }
                    scores[start] = indel_distance(s1, &s2[start..start + len1], usize::MAX);
                    if scores[start] < cutoff_distance {
                        cutoff_distance = scores[start];
                        best_distance = scores[start];
                        result.dest_start = start;
                        result.dest_end = start + len1;
                        if best_distance == 0 {
                            result.score = 100.0;
                            return result;
                        }
                    }
                }
                let cell_diff = second - first;
                if cell_diff == 1 {
                    continue;
                }
                // The lowest score of the range: half of the cells that the known edits do not need can improve it
                let known_edits = scores[first].abs_diff(scores[second]);
                let max_score_improvement = (cell_diff - known_edits / 2) / 2 * 2;
                let min_score = scores[first].min(scores[second]) as isize - max_score_improvement as isize;
                if min_score < cutoff_distance as isize {
                    let center = cell_diff / 2;
                    new_windows.push((first, first + center));
                    new_windows.push((first + center, second));
                }
            }
            std::mem::swap(&mut windows, &mut new_windows);
            new_windows.clear();
        }
        let mut score = 1.0 - best_distance as f64 / maximum as f64;
        score *= 100.0;
        if score >= cutoff {
            cutoff = score;
            result.score = score;
        }
    }
    for i in 1..len1 {
        let window = &s2[..i];
        if !s1_chars.contains(&window[i - 1]) {
            continue;
        }
        let score = ratio(s1, window, cutoff);
        if score > result.score {
            cutoff = score;
            result.score = score;
            result.dest_start = 0;
            result.dest_end = i;
            if result.score == 100.0 {
                return result;
            }
        }
    }
    for i in len2 - len1..len2 {
        let window = &s2[i..];
        if !s1_chars.contains(&window[0]) {
            continue;
        }
        let score = ratio(s1, window, cutoff);
        if score > result.score {
            cutoff = score;
            result.score = score;
            result.dest_start = i;
            result.dest_end = len2;
            if result.score == 100.0 {
                return result;
            }
        }
    }
    result
}

/// The best ratio of the shorter string against the substrings of the longer one, and where it is.
pub fn partial_ratio_alignment(s1: &[char], s2: &[char], cutoff: f64) -> Alignment {
    let (len1, len2) = (s1.len(), s2.len());
    if len1 > len2 {
        return partial_ratio_alignment(s2, s1, cutoff).swapped();
    }
    let empty = |score| Alignment {
        score,
        src_start: 0,
        src_end: len1,
        dest_start: 0,
        dest_end: len1,
    };
    if cutoff > 100.0 {
        return empty(0.0);
    }
    if len1 == 0 || len2 == 0 {
        return empty(if len1 == len2 { 100.0 } else { 0.0 });
    }
    let alignment = partial_ratio_impl(s1, s2, &s1.iter().copied().collect(), cutoff);
    if alignment.score != 100.0 && len1 == len2 {
        let cutoff = cutoff.max(alignment.score);
        let alignment2 = partial_ratio_impl(s2, s1, &s2.iter().copied().collect(), cutoff);
        if alignment2.score > alignment.score {
            return alignment2.swapped();
        }
    }
    alignment
}

pub fn partial_ratio(s1: &[char], s2: &[char], cutoff: f64) -> f64 {
    partial_ratio_alignment(s1, s2, cutoff).score
}

/// The words of a string, sorted: what is between whitespace.
#[derive(Clone, Debug)]
struct Words<'a>(Vec<&'a [char]>);

impl<'a> Words<'a> {
    fn sorted_split(text: &'a [char]) -> Self {
        let mut words: Vec<_> = text.split(|&c| is_space(c)).filter(|word| !word.is_empty()).collect();
        words.sort_unstable();
        Self(words)
    }

    /// The words with single spaces between them
    fn join(&self) -> Vec<char> {
        self.0.join(&' ')
    }

    /// The length of `join`
    fn length(&self) -> usize {
        let spaces = self.0.len().saturating_sub(1);
        spaces + self.0.iter().map(|word| word.len()).sum::<usize>()
    }
}

/// The words that two sorted sentences have in common, and those that only one of them has, once each.
struct Decomposition<'a> {
    intersection: Words<'a>,
    difference_ab: Words<'a>,
    difference_ba: Words<'a>,
}

fn set_decomposition<'a>(a: &Words<'a>, b: &Words<'a>) -> Decomposition<'a> {
    let mut a = a.0.clone();
    a.dedup();
    let mut difference_ba = b.0.clone();
    difference_ba.dedup();
    let mut intersection = vec![];
    let mut difference_ab = vec![];
    for word in a {
        match difference_ba.iter().position(|other| *other == word) {
            Some(position) => {
                difference_ba.remove(position);
                intersection.push(word);
            }
            None => difference_ab.push(word),
        }
    }
    Decomposition {
        intersection: Words(intersection),
        difference_ab: Words(difference_ab),
        difference_ba: Words(difference_ba),
    }
}

/// Whitespace: the characters with the bidirectional type WS, B or S, or of the category Zs.
fn is_space(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{001C}'..='\u{0020}'
            | '\u{0085}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

pub fn token_sort_ratio(s1: &[char], s2: &[char], cutoff: f64) -> f64 {
    if cutoff > 100.0 {
        return 0.0;
    }
    let (a, b) = (Words::sorted_split(s1), Words::sorted_split(s2));
    ratio(&a.join(), &b.join(), cutoff)
}

pub fn partial_token_sort_ratio(s1: &[char], s2: &[char], cutoff: f64) -> f64 {
    if cutoff > 100.0 {
        return 0.0;
    }
    let (a, b) = (Words::sorted_split(s1), Words::sorted_split(s2));
    partial_ratio(&a.join(), &b.join(), cutoff)
}

/// The ratios of the words that only one sentence has against each other and against those in common, which
/// `token_set_ratio` and `token_ratio` share.
fn set_ratios(decomposition: &Decomposition, cutoff: f64, mut result: f64) -> f64 {
    let diff_ab_joined = decomposition.difference_ab.join();
    let diff_ba_joined = decomposition.difference_ba.join();
    let (ab_len, ba_len) = (diff_ab_joined.len(), diff_ba_joined.len());
    let sect_len = decomposition.intersection.length();
    // The lengths of sect+ab and sect+ba, with the space between them
    let sect_ab_len = sect_len + usize::from(sect_len != 0) + ab_len;
    let sect_ba_len = sect_len + usize::from(sect_len != 0) + ba_len;
    let cutoff_distance = score_cutoff_to_distance(cutoff, sect_ab_len + sect_ba_len);
    let distance = indel_distance(&diff_ab_joined, &diff_ba_joined, cutoff_distance);
    if distance <= cutoff_distance {
        result = result.max(norm_distance(distance, sect_ab_len + sect_ba_len, cutoff));
    }
    // The other ratios are 0
    if sect_len == 0 {
        return result;
    }
    // Only the words in common are alike in sect+ab and sect, so the distance follows from the lengths
    let sect_ab_distance = usize::from(sect_len != 0) + ab_len;
    let sect_ab_ratio = norm_distance(sect_ab_distance, sect_len + sect_ab_len, cutoff);
    let sect_ba_distance = usize::from(sect_len != 0) + ba_len;
    let sect_ba_ratio = norm_distance(sect_ba_distance, sect_len + sect_ba_len, cutoff);
    result.max(sect_ab_ratio).max(sect_ba_ratio)
}

/// One sentence has all words of the other one
fn is_subset(decomposition: &Decomposition) -> bool {
    !decomposition.intersection.0.is_empty()
        && (decomposition.difference_ab.0.is_empty() || decomposition.difference_ba.0.is_empty())
}

pub fn token_set_ratio(s1: &[char], s2: &[char], cutoff: f64) -> f64 {
    if cutoff > 100.0 {
        return 0.0;
    }
    let (a, b) = (Words::sorted_split(s1), Words::sorted_split(s2));
    // 0 like FuzzyWuzzy, https://github.com/rapidfuzz/RapidFuzz/issues/110
    if a.0.is_empty() || b.0.is_empty() {
        return 0.0;
    }
    let decomposition = set_decomposition(&a, &b);
    if is_subset(&decomposition) {
        return 100.0;
    }
    set_ratios(&decomposition, cutoff, 0.0)
}

pub fn partial_token_set_ratio(s1: &[char], s2: &[char], cutoff: f64) -> f64 {
    if cutoff > 100.0 {
        return 0.0;
    }
    let (a, b) = (Words::sorted_split(s1), Words::sorted_split(s2));
    if a.0.is_empty() || b.0.is_empty() {
        return 0.0;
    }
    let decomposition = set_decomposition(&a, &b);
    // A word in common
    if !decomposition.intersection.0.is_empty() {
        return 100.0;
    }
    partial_ratio(
        &decomposition.difference_ab.join(),
        &decomposition.difference_ba.join(),
        cutoff,
    )
}

pub fn token_ratio(s1: &[char], s2: &[char], cutoff: f64) -> f64 {
    if cutoff > 100.0 {
        return 0.0;
    }
    let (a, b) = (Words::sorted_split(s1), Words::sorted_split(s2));
    let decomposition = set_decomposition(&a, &b);
    if is_subset(&decomposition) {
        return 100.0;
    }
    let result = ratio(&a.join(), &b.join(), cutoff);
    set_ratios(&decomposition, cutoff, result)
}

pub fn partial_token_ratio(s1: &[char], s2: &[char], cutoff: f64) -> f64 {
    if cutoff > 100.0 {
        return 0.0;
    }
    let (a, b) = (Words::sorted_split(s1), Words::sorted_split(s2));
    let decomposition = set_decomposition(&a, &b);
    if !decomposition.intersection.0.is_empty() {
        return 100.0;
    }
    let result = partial_ratio(&a.join(), &b.join(), cutoff);
    // The same partial ratio again
    if a.0.len() == decomposition.difference_ab.0.len() && b.0.len() == decomposition.difference_ba.0.len() {
        return result;
    }
    let cutoff = cutoff.max(result);
    let (ab, ba) = (decomposition.difference_ab.join(), decomposition.difference_ba.join());
    result.max(partial_ratio(&ab, &ba, cutoff))
}

/// A weighted combination of the other ratios, chosen by the ratio of the lengths.
pub fn wratio(s1: &[char], s2: &[char], mut cutoff: f64) -> f64 {
    const UNBASE_SCALE: f64 = 0.95;
    if cutoff > 100.0 {
        return 0.0;
    }
    let (len1, len2) = (s1.len(), s2.len());
    if len1 == 0 || len2 == 0 {
        return 0.0;
    }
    let len_ratio = if len1 > len2 {
        len1 as f64 / len2 as f64
    } else {
        len2 as f64 / len1 as f64
    };
    let mut end_ratio = ratio(s1, s2, cutoff);
    if len_ratio < 1.5 {
        cutoff = cutoff.max(end_ratio) / UNBASE_SCALE;
        return end_ratio.max(token_ratio(s1, s2, cutoff) * UNBASE_SCALE);
    }
    let partial_scale = if len_ratio <= 8.0 { 0.9 } else { 0.6 };
    cutoff = cutoff.max(end_ratio) / partial_scale;
    end_ratio = end_ratio.max(partial_ratio(s1, s2, cutoff) * partial_scale);
    cutoff = cutoff.max(end_ratio) / UNBASE_SCALE;
    end_ratio.max(partial_token_ratio(s1, s2, cutoff) * UNBASE_SCALE * partial_scale)
}

/// The ratio, but 0 if a string is empty.
pub fn qratio(s1: &[char], s2: &[char], cutoff: f64) -> f64 {
    if s1.is_empty() || s2.is_empty() {
        return 0.0;
    }
    ratio(s1, s2, cutoff)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(ratio: Ratio, s1: &str, s2: &str) -> f64 {
        let (s1, s2): (Vec<_>, Vec<_>) = (s1.chars().collect(), s2.chars().collect());
        ratio.score(&s1, &s2, 0.0)
    }

    #[test]
    fn scores_the_examples_of_rapidfuzz() {
        assert_eq!(
            score(Ratio::Ratio, "this is a test", "this is a test!"),
            96.55172413793103
        );
        assert_eq!(score(Ratio::PartialRatio, "this is a test", "this is a test!"), 100.0);
        assert_eq!(
            score(
                Ratio::TokenSortRatio,
                "fuzzy wuzzy was a bear",
                "wuzzy fuzzy was a bear"
            ),
            100.0
        );
        assert_eq!(
            score(Ratio::TokenSetRatio, "fuzzy was a bear", "fuzzy fuzzy was a bear"),
            100.0
        );
        assert_eq!(score(Ratio::WRatio, "this is a test", "this is a new test!!!"), 85.5);
        assert_eq!(score(Ratio::QRatio, "this is a test", "this is a new test!!!"), 80.0);
        assert_eq!(score(Ratio::QRatio, "", ""), 0.0);
        assert_eq!(score(Ratio::Ratio, "", ""), 100.0);
    }

    #[test]
    fn aligns_the_partial_ratio() {
        let (s1, s2): (Vec<_>, Vec<_>) = ("a certain string".chars().collect(), "cetain".chars().collect());
        let alignment = partial_ratio_alignment(&s1, &s2, 0.0);
        let expected = Alignment {
            score: 83.33333333333334,
            src_start: 2,
            src_end: 8,
            dest_start: 0,
            dest_end: 6,
        };
        assert_eq!(alignment, expected);
    }

    #[test]
    fn splits_at_unicode_whitespace() {
        let text: Vec<_> = "b\u{3000}a\u{00A0}c  a".chars().collect();
        let words = Words::sorted_split(&text);
        assert_eq!(words.join().into_iter().collect::<String>(), "a a b c");
        assert_eq!(words.length(), 7);
    }
}
