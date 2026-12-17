//! The metric families: each has a distance, a similarity and both normalized. The crate rapidfuzz computes the raw
//! scores; how the four variants and their score cutoffs follow from them is that of rapidfuzz-cpp, whose functions
//! take a cutoff all the way down.
//!
//! Translated from rapidfuzz-cpp 3.3.4 (rapidfuzz/details/distance.hpp, common.hpp, distance/JaroWinkler_impl.hpp and
//! the `maximum` of the metrics).
//! Copyright © 2020-present Max Bachmann, under the MIT license in LICENSES/rapidfuzz-cpp.txt.

use rapidfuzz::distance::{damerau_levenshtein, hamming, indel, jaro, lcs_seq, levenshtein, osa, postfix, prefix};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Levenshtein,
    DamerauLevenshtein,
    Osa,
    Indel,
    LcsSeq,
    Hamming,
    Jaro,
    JaroWinkler,
    Prefix,
    Postfix,
}

impl Family {
    pub const ALL: [Self; 10] = [
        Self::Levenshtein,
        Self::DamerauLevenshtein,
        Self::Osa,
        Self::Indel,
        Self::LcsSeq,
        Self::Hamming,
        Self::Jaro,
        Self::JaroWinkler,
        Self::Prefix,
        Self::Postfix,
    ];

    /// As in the names of the functions, e.g. `rapidfuzz_lcs_seq_distance`
    pub fn name(self) -> &'static str {
        match self {
            Self::Levenshtein => "levenshtein",
            Self::DamerauLevenshtein => "damerau_levenshtein",
            Self::Osa => "osa",
            Self::Indel => "indel",
            Self::LcsSeq => "lcs_seq",
            Self::Hamming => "hamming",
            Self::Jaro => "jaro",
            Self::JaroWinkler => "jaro_winkler",
            Self::Prefix => "prefix",
            Self::Postfix => "postfix",
        }
    }

    /// Whether the raw scores count characters, or are fractions
    pub fn counts(self) -> bool {
        !matches!(self, Self::Jaro | Self::JaroWinkler)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Distance,
    Similarity,
    NormalizedDistance,
    NormalizedSimilarity,
}

impl Variant {
    pub const ALL: [Self; 4] = [
        Self::Distance,
        Self::Similarity,
        Self::NormalizedDistance,
        Self::NormalizedSimilarity,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Distance => "distance",
            Self::Similarity => "similarity",
            Self::NormalizedDistance => "normalized_distance",
            Self::NormalizedSimilarity => "normalized_similarity",
        }
    }

    pub fn normalized(self) -> bool {
        matches!(self, Self::NormalizedDistance | Self::NormalizedSimilarity)
    }

    pub fn is_distance(self) -> bool {
        matches!(self, Self::Distance | Self::NormalizedDistance)
    }
}

/// The options of the families that have some.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Of Levenshtein
    pub insert_cost: usize,
    pub delete_cost: usize,
    pub replace_cost: usize,
    /// Of Hamming: whether strings of different lengths are compared as if the shorter one were padded
    pub pad: bool,
    /// Of Jaro-Winkler
    pub prefix_weight: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            insert_cost: 1,
            delete_cost: 1,
            replace_cost: 1,
            pad: true,
            prefix_weight: 0.1,
        }
    }
}

/// A score with a cutoff of the same type: counts of characters, or fractions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Score {
    Count(usize),
    Fraction(f64),
}

/// A score of a variant, with a cutoff of its type. A distance above the cutoff is the cutoff + 1, or 1 when it is a
/// fraction; a similarity below it is 0.
pub fn score(family: Family, variant: Variant, s1: &[char], s2: &[char], options: &Options, cutoff: Score) -> Score {
    if !family.counts() {
        let similarity = |cutoff| match family {
            Family::JaroWinkler => jaro_winkler(s1, s2, options.prefix_weight, cutoff),
            _ => similarity_cutoff(jaro(s1, s2), cutoff),
        };
        let Score::Fraction(cutoff) = cutoff else {
            unreachable!("the cutoff of {family:?} is a fraction");
        };
        return Score::Fraction(match variant {
            Variant::Similarity => similarity(cutoff),
            Variant::Distance => fraction_distance(&similarity, cutoff),
            Variant::NormalizedDistance => normalized_fraction_distance(&similarity, cutoff),
            Variant::NormalizedSimilarity => {
                let distance = normalized_fraction_distance(&similarity, norm_sim_to_norm_dist(cutoff));
                similarity_cutoff(1.0 - distance, cutoff)
            }
        });
    }
    let (distance, maximum) = count(family, s1, s2, options);
    match (variant, cutoff) {
        (Variant::Distance, Score::Count(cutoff)) => Score::Count(distance_cutoff(distance, cutoff)),
        (Variant::Similarity, Score::Count(cutoff)) => {
            let similarity = maximum - distance;
            Score::Count(if similarity >= cutoff { similarity } else { 0 })
        }
        (Variant::NormalizedDistance, Score::Fraction(cutoff)) => {
            Score::Fraction(normalized_distance(distance, maximum, cutoff))
        }
        (Variant::NormalizedSimilarity, Score::Fraction(cutoff)) => {
            let distance = normalized_distance(distance, maximum, norm_sim_to_norm_dist(cutoff));
            Score::Fraction(similarity_cutoff(1.0 - distance, cutoff))
        }
        _ => unreachable!("the cutoff of {family:?} {variant:?} has the type of its scores"),
    }
}

/// The type of the scores and cutoffs of a variant.
pub fn counts(family: Family, variant: Variant) -> bool {
    family.counts() && !variant.normalized()
}

/// The distance in characters of a family that counts them, without a cutoff, and its maximum.
fn count(family: Family, s1: &[char], s2: &[char], options: &Options) -> (usize, usize) {
    let (a, b) = (s1.iter().copied(), s2.iter().copied());
    let longest = s1.len().max(s2.len());
    match family {
        Family::Levenshtein => {
            let weights = levenshtein::WeightTable {
                insertion_cost: options.insert_cost,
                deletion_cost: options.delete_cost,
                substitution_cost: options.replace_cost,
            };
            let args = levenshtein::Args::default().weights(&weights);
            let maximum = levenshtein_maximum(s1.len(), s2.len(), options);
            (levenshtein::distance_with_args(a, b, &args), maximum)
        }
        Family::DamerauLevenshtein => (damerau_levenshtein::distance(a, b), longest),
        Family::Osa => (osa::distance(a, b), longest),
        Family::Indel => (indel::distance(a, b), s1.len() + s2.len()),
        Family::LcsSeq => (longest - lcs_seq::similarity(a, b), longest),
        Family::Hamming => (
            hamming::distance_with_args(a, b, &hamming::Args::default().pad(true)),
            longest,
        ),
        Family::Prefix => (longest - prefix::similarity(a, b), longest),
        Family::Postfix => (longest - postfix::similarity(a, b), longest),
        Family::Jaro | Family::JaroWinkler => unreachable!("{family:?} does not count characters"),
    }
}

/// The similarity of Jaro, without a cutoff.
fn jaro(s1: &[char], s2: &[char]) -> f64 {
    jaro::similarity(s1.iter().copied(), s2.iter().copied())
}

/// The similarity of Jaro-Winkler: that of Jaro with a bonus for a common prefix of up to 4 characters, if it is above
/// 0.7. The cutoff of Jaro follows from that of the result.
fn jaro_winkler(s1: &[char], s2: &[char], prefix_weight: f64, cutoff: f64) -> f64 {
    let max_prefix = s1.len().min(s2.len()).min(4);
    let prefix = (0..max_prefix).take_while(|&i| s1[i] == s2[i]).count();
    let mut jaro_cutoff = cutoff;
    if jaro_cutoff > 0.7 {
        let prefix_similarity = prefix as f64 * prefix_weight;
        jaro_cutoff = if prefix_similarity >= 1.0 {
            0.7
        } else {
            0.7f64.max((prefix_similarity - jaro_cutoff) / (prefix_similarity - 1.0))
        };
    }
    let mut similarity = similarity_cutoff(jaro(s1, s2), jaro_cutoff);
    if similarity > 0.7 {
        similarity += prefix as f64 * prefix_weight * (1.0 - similarity);
        similarity = similarity.min(1.0);
    }
    similarity_cutoff(similarity, cutoff)
}

/// The largest weighted Levenshtein distance of strings of these lengths. The costs are checked to keep it in usize.
pub fn levenshtein_maximum(len1: usize, len2: usize, options: &Options) -> usize {
    let maximum = len1 * options.delete_cost + len2 * options.insert_cost;
    if len1 >= len2 {
        maximum.min(len2 * options.replace_cost + (len1 - len2) * options.delete_cost)
    } else {
        maximum.min(len1 * options.replace_cost + (len2 - len1) * options.insert_cost)
    }
}

/// A distance of characters, as rapidfuzz-cpp returns it with a cutoff.
pub fn distance_cutoff(distance: usize, cutoff: usize) -> usize {
    if distance <= cutoff {
        distance
    } else {
        cutoff.saturating_add(1)
    }
}

pub fn similarity_cutoff(similarity: f64, cutoff: f64) -> f64 {
    if similarity >= cutoff { similarity } else { 0.0 }
}

/// `NormalizedMetricBase::_normalized_distance` of a metric that counts characters.
fn normalized_distance(distance: usize, maximum: usize, cutoff: f64) -> f64 {
    let cutoff_distance = (maximum as f64 * cutoff).ceil() as usize;
    let distance = distance_cutoff(distance, cutoff_distance);
    let normalized = if maximum != 0 {
        distance as f64 / maximum as f64
    } else {
        0.0
    };
    if normalized <= cutoff { normalized } else { 1.0 }
}

/// `SimilarityBase::_distance` of a similarity from 0 to 1, a function of its cutoff.
fn fraction_distance(similarity: &impl Fn(f64) -> f64, cutoff: f64) -> f64 {
    let cutoff_similarity = if 1.0 >= cutoff { 1.0 - cutoff } else { 0.0 };
    let distance = 1.0 - similarity(cutoff_similarity);
    if distance <= cutoff { distance } else { 1.0 }
}

/// `NormalizedMetricBase::_normalized_distance` of a similarity from 0 to 1, whose maximum is 1.
fn normalized_fraction_distance(similarity: &impl Fn(f64) -> f64, cutoff: f64) -> f64 {
    let normalized = fraction_distance(similarity, cutoff.ceil());
    if normalized <= cutoff { normalized } else { 1.0 }
}

/// The cutoff of a normalized distance for that of a normalized similarity, with room for imprecision.
pub fn norm_sim_to_norm_dist(cutoff: f64) -> f64 {
    (1.0 - cutoff + 0.00001).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    fn all(family: Family, s1: &str, s2: &str, options: &Options) -> [Score; 4] {
        Variant::ALL.map(|variant| {
            let cutoff = match (counts(family, variant), variant.is_distance()) {
                (true, true) => Score::Count(usize::MAX),
                (true, false) => Score::Count(0),
                (false, true) => Score::Fraction(1.0),
                (false, false) => Score::Fraction(0.0),
            };
            score(family, variant, &chars(s1), &chars(s2), options, cutoff)
        })
    }

    #[test]
    fn scores_the_examples_of_rapidfuzz() {
        use Score::{Count, Fraction};
        let options = Options::default();
        assert_eq!(
            all(Family::Levenshtein, "kitten", "sitting", &options),
            [
                Count(3),
                Count(4),
                Fraction(0.42857142857142855),
                Fraction(0.5714285714285714)
            ]
        );
        // 1 - 4/7, not 3/7
        assert_eq!(
            all(Family::LcsSeq, "postfix", "pretext", &options),
            [
                Count(4),
                Count(3),
                Fraction(0.5714285714285714),
                Fraction(0.4285714285714286)
            ]
        );
        assert_eq!(
            all(Family::Jaro, "duck", "duke", &options),
            [
                Fraction(0.16666666666666663),
                Fraction(0.8333333333333334),
                Fraction(0.16666666666666663),
                Fraction(0.8333333333333334)
            ]
        );
        assert_eq!(all(Family::Hamming, "abc", "abcde", &options)[2], Fraction(0.4));
    }

    #[test]
    fn cuts_off() {
        let kitten = (chars("kitten"), chars("sitting"));
        let score = |variant, cutoff| {
            score(
                Family::Levenshtein,
                variant,
                &kitten.0,
                &kitten.1,
                &Options::default(),
                cutoff,
            )
        };
        assert_eq!(score(Variant::Distance, Score::Count(1)), Score::Count(2));
        assert_eq!(score(Variant::Distance, Score::Count(3)), Score::Count(3));
        assert_eq!(score(Variant::Similarity, Score::Count(5)), Score::Count(0));
        assert_eq!(
            score(Variant::NormalizedDistance, Score::Fraction(0.4)),
            Score::Fraction(1.0)
        );
        assert_eq!(
            score(Variant::NormalizedSimilarity, Score::Fraction(0.6)),
            Score::Fraction(0.0)
        );
        assert_eq!(
            score(Variant::NormalizedSimilarity, Score::Fraction(0.5)),
            Score::Fraction(0.5714285714285714)
        );
    }

    #[test]
    fn weighs_the_edits() {
        let options = Options {
            replace_cost: 2,
            ..Options::default()
        };
        let [distance, similarity, ..] = all(Family::Levenshtein, "kitten", "sitting", &options);
        assert_eq!((distance, similarity), (Score::Count(5), Score::Count(8)));
        let options = Options {
            delete_cost: 3,
            ..Options::default()
        };
        assert_eq!(all(Family::Levenshtein, "abc", "abcdef", &options)[0], Score::Count(3));
        assert_eq!(all(Family::Levenshtein, "abcdef", "abc", &options)[0], Score::Count(9));
    }
}
