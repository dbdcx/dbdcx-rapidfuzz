//! The scorers of the functions and of `rapidfuzz_extract`: which one a name means, its options and its score cutoff,
//! as DuckDB's extension binds them.
//!
//! The checks and their messages follow those of query-farm/rapidfuzz (src/include/rapidfuzz_scorer.hpp and
//! src/rapidfuzz_distance_functions.cpp), Copyright 2018-2025 Stichting DuckDB Foundation, under the MIT license in
//! LICENSES/duckdb-rapidfuzz.txt.

use dbdcx::Error;

use crate::arguments::Arguments;
use crate::fuzz::Ratio;
use crate::metrics::{self, Family, Options, Score, Variant};

/// What a scorer computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ratio(Ratio),
    Metric(Family, Variant),
}

impl Kind {
    pub fn all() -> impl Iterator<Item = Self> {
        let ratios = Ratio::ALL.into_iter().map(Self::Ratio);
        let metrics = Family::ALL
            .into_iter()
            .flat_map(|family| Variant::ALL.map(|variant| Self::Metric(family, variant)));
        ratios.chain(metrics)
    }

    /// The name without the prefix `rapidfuzz_`, e.g. `levenshtein_distance`
    pub fn name(self) -> String {
        match self {
            Self::Ratio(ratio) => ratio.name().to_owned(),
            Self::Metric(family, variant) => format!("{}_{}", family.name(), variant.name()),
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::all().find(|kind| kind.name() == name)
    }

    /// Whether the scores count characters, as BigInt, or are Double
    pub fn counts(self) -> bool {
        matches!(self, Self::Metric(family, variant) if metrics::counts(family, variant))
    }

    fn is_distance(self) -> bool {
        matches!(self, Self::Metric(_, variant) if variant.is_distance())
    }

    /// The highest score of a Double: 100 for the ratios, else 1
    pub fn max_score(self) -> f64 {
        match self {
            Self::Ratio(_) => 100.0,
            Self::Metric(..) => 1.0,
        }
    }

    /// The cutoff that never stops scoring early
    fn no_cutoff(self) -> Score {
        match (self.counts(), self.is_distance()) {
            (true, true) => Score::Count(usize::MAX),
            (true, false) => Score::Count(0),
            (false, true) => Score::Fraction(self.max_score()),
            (false, false) => Score::Fraction(0.0),
        }
    }

    /// The options between the strings and the score cutoff
    pub fn options(self) -> &'static [&'static str] {
        match self {
            Self::Metric(Family::Levenshtein, _) => &["insert_cost", "delete_cost", "replace_cost"],
            Self::Metric(Family::Hamming, _) => &["pad"],
            Self::Metric(Family::JaroWinkler, _) => &["prefix_weight"],
            _ => &[],
        }
    }
}

/// A scorer with its options and score cutoff.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scorer {
    pub kind: Kind,
    pub options: Options,
    pub cutoff: Score,
}

impl Scorer {
    /// The scorer of a function `rapidfuzz_<scorer>(s1, s2, <options>, score_cutoff)` and its arguments.
    pub fn new(arguments: &Arguments) -> Result<Self, Error> {
        let name = arguments.function().strip_prefix("rapidfuzz_").unwrap_or_default();
        let kind = Kind::parse(name).ok_or_else(|| arguments.error("is no scorer"))?;
        let mut options = Options::default();
        for (position, &option) in (2..).zip(kind.options()) {
            match option {
                "insert_cost" | "delete_cost" | "replace_cost" => {
                    let Some(cost) = arguments.integer(position, option)? else {
                        continue;
                    };
                    let cost = usize::try_from(cost)
                        .map_err(|_| arguments.error(format!("{option} must not be negative, got {cost}")))?;
                    match option {
                        "insert_cost" => options.insert_cost = cost,
                        "delete_cost" => options.delete_cost = cost,
                        _ => options.replace_cost = cost,
                    }
                }
                "pad" => options.pad = arguments.boolean(position, option)?.unwrap_or(true),
                _ => {
                    let weight = arguments.double(position, option)?.unwrap_or(0.1);
                    // Larger weights can make the similarity larger than 1
                    if !(0.0..=0.25).contains(&weight) {
                        return Err(arguments.error(format!("prefix_weight must be between 0 and 0.25, got {weight}")));
                    }
                    options.prefix_weight = weight;
                }
            }
        }
        let position = 2 + kind.options().len();
        let cutoff = if kind.counts() {
            match arguments.integer(position, "score_cutoff")? {
                None => kind.no_cutoff(),
                Some(cutoff) if cutoff < 0 => {
                    return Err(arguments.error(format!("score_cutoff must not be negative, got {cutoff}")));
                }
                // Any cutoff above the most characters is no cutoff
                Some(cutoff) => Score::Count(usize::try_from(cutoff).unwrap_or(usize::MAX)),
            }
        } else {
            match arguments.double(position, "score_cutoff")? {
                None => kind.no_cutoff(),
                Some(cutoff) => {
                    Score::Fraction(fraction_cutoff(kind, cutoff, "score_cutoff").map_err(|e| arguments.error(e))?)
                }
            }
        };
        Ok(Self { kind, options, cutoff })
    }

    /// The scorer of `rapidfuzz_extract`, with the default options: a ratio or a normalized similarity, in any case.
    pub fn similarity(name: &str, cutoff: Option<f64>) -> Result<Self, String> {
        let kind = Kind::parse(&name.to_lowercase())
            .filter(|kind| matches!(kind, Kind::Ratio(_) | Kind::Metric(_, Variant::NormalizedSimilarity)));
        let kind = kind.ok_or_else(|| {
            let mut names: Vec<_> = Kind::all()
                .filter(|kind| matches!(kind, Kind::Ratio(_) | Kind::Metric(_, Variant::NormalizedSimilarity)))
                .map(Kind::name)
                .collect();
            names.sort();
            format!("unknown scorer '{name}', expected one of: {}", names.join(", "))
        })?;
        let cutoff = match cutoff {
            None => 0.0,
            Some(cutoff) => fraction_cutoff(kind, cutoff, &format!("score_cutoff for scorer '{name}'"))?,
        };
        Ok(Self {
            kind,
            options: Options::default(),
            cutoff: Score::Fraction(cutoff),
        })
    }

    /// The score of two strings. Errors are those of the options for the strings, without the name of the function.
    pub fn score(&self, s1: &[char], s2: &[char]) -> Result<Score, String> {
        match (self.kind, self.cutoff) {
            (Kind::Ratio(ratio), Score::Fraction(cutoff)) => Ok(Score::Fraction(ratio.score(s1, s2, cutoff))),
            (Kind::Ratio(_), Score::Count(_)) => unreachable!("the cutoff of a ratio is a fraction"),
            (Kind::Metric(family, variant), cutoff) => {
                if family == Family::Hamming && !self.options.pad && s1.len() != s2.len() {
                    return Err(format!(
                        "with pad := false both strings must have the same length, got {} and {} characters",
                        s1.len(),
                        s2.len()
                    ));
                }
                if family == Family::Levenshtein && !fits(s1.len() + s2.len(), &self.options) {
                    return Err("the costs are too large for strings of this length".to_owned());
                }
                Ok(metrics::score(family, variant, s1, s2, &self.options, cutoff))
            }
        }
    }
}

fn fraction_cutoff(kind: Kind, cutoff: f64, what: &str) -> Result<f64, String> {
    let max = kind.max_score();
    if !(0.0..=max).contains(&cutoff) {
        return Err(format!("{what} must be between 0 and {max}, got {cutoff}"));
    }
    Ok(cutoff)
}

/// Whether the weighted Levenshtein distances of strings of these lengths fit into usize.
fn fits(lengths: usize, options: &Options) -> bool {
    let costs = options.insert_cost as u128 + options.delete_cost as u128 + options.replace_cost as u128;
    lengths as u128 * costs <= usize::MAX as u128
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_every_function() {
        let names: Vec<_> = Kind::all().map(Kind::name).collect();
        assert_eq!(names.len(), 50);
        assert_eq!(
            Kind::parse("jaro_winkler_distance"),
            Some(Kind::Metric(Family::JaroWinkler, Variant::Distance))
        );
        assert_eq!(Kind::parse("wratio"), Some(Kind::Ratio(Ratio::WRatio)));
        assert!(Kind::parse("levenshtein").is_none());
    }

    #[test]
    fn extracts_with_similarities() {
        assert_eq!(
            Scorer::similarity("WRatio", None).unwrap().kind,
            Kind::Ratio(Ratio::WRatio)
        );
        let error = Scorer::similarity("levenshtein_distance", None).unwrap_err();
        assert!(error.starts_with("unknown scorer 'levenshtein_distance', expected one of: damerau_levenshtein_"));
        let error = Scorer::similarity("levenshtein_normalized_similarity", Some(2.0)).unwrap_err();
        assert_eq!(
            error,
            "score_cutoff for scorer 'levenshtein_normalized_similarity' must be between 0 and 1, got 2"
        );
    }
}
