//! The score of one candidate of a reference search: its terms, its reason,
//! and the one way a score is rounded. Nothing here reads a store, a model
//! or a clock. Protocol's `specs/src/librarian/score-cases.json` states each
//! term by a search that shows it.
//!
//! The terms are added in the order the contract states them, one at a
//! time: a sum of fractions added in another order can end one unit apart.

use std::collections::{BTreeMap, HashSet};

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::Offset;
use xynolog::resources::resource_entity_types;
use xynolog::types::{GraphConnection, ResourceDescriptor};

const NANOSECONDS_IN_A_MILLISECOND: i128 = 1_000_000;
const MILLISECONDS_IN_A_DAY: f64 = 86_400_000.0;

/// What a reference search was made with, as a candidate is scored by it.
#[derive(Debug, Clone, Copy)]
pub struct Sought<'a> {
    pub term: &'a str,
    /// The context's entity types.
    pub entity_types: &'a [String],
    /// How often each type is seen in the knowledge base. One it does not
    /// state counts as seen once.
    pub entity_type_frequencies: &'a BTreeMap<String, u64>,
    /// What the context's graph connects the request's resource to.
    pub connections: &'a [GraphConnection],
    /// When the search is made: recency is counted from it.
    pub now: Timestamp,
}

/// A candidate's score, and what it was made of.
#[derive(Debug, Clone, PartialEq)]
pub struct Score {
    /// The sum of the terms, rounded to two decimals.
    pub points: f64,
    reasons: Vec<String>,
}

/// `score` to two decimals, a half going up: the floor of a hundred times it
/// and a half more.
pub fn rounded(score: f64) -> f64 {
    (score * 100.0 + 0.5).floor() / 100.0
}

/// One over the base-2 logarithm of one more than a type's frequency: the
/// less often a type is seen, the more it weighs. A type shared with a
/// candidate has been seen.
fn rarity(frequency: u64) -> f64 {
    1.0 / (frequency.max(1) as f64 + 1.0).log2()
}

/// A moment as whole milliseconds since 1970.
fn milliseconds(moment: Timestamp) -> i128 {
    moment
        .as_nanosecond()
        .div_euclid(NANOSECONDS_IN_A_MILLISECOND)
}

/// The moment a date names. One that states no offset is read as UTC, and
/// `None` is one that cannot be read as a date.
fn moment_of(date: &str) -> Option<Timestamp> {
    match date.parse::<Timestamp>() {
        Ok(moment) => Some(moment),
        Err(_) => Offset::UTC
            .to_timestamp(date.parse::<DateTime>().ok()?)
            .ok(),
    }
}

/// 5 for a resource made at `now`, less by a thirtieth of that for each day
/// of its age. Nothing from thirty days on, for a date after `now`, and for
/// one that cannot be read.
fn recency(date_created: &str, now: Timestamp) -> f64 {
    let Some(made) = moment_of(date_created) else {
        return 0.0;
    };
    let age_in_days = (milliseconds(now) - milliseconds(made)) as f64 / MILLISECONDS_IN_A_DAY;
    if age_in_days < 0.0 {
        return 0.0;
    }
    (5.0 * (1.0 - age_in_days / 30.0)).max(0.0)
}

/// What a name gains by the term, and how the reason says it, without regard
/// to the case of letters. A blank term matches no name.
fn name_match(name: &str, term: &str) -> Option<(f64, &'static str)> {
    let (name, sought) = (name.to_lowercase(), term.to_lowercase());
    if sought.trim().is_empty() {
        None
    } else if name == sought {
        Some((25.0, "exact name match"))
    } else if name.starts_with(&sought) {
        Some((15.0, "prefix name match"))
    } else if name.contains(&sought) {
        Some((10.0, "contains name match"))
    } else {
        None
    }
}

impl Score {
    /// The score of `candidate` before any model is asked. `sources` is how
    /// many sources found it, and `vector_score` the best score of its hits
    /// in the vector index, where it has any.
    pub fn of(
        candidate: &ResourceDescriptor,
        sought: &Sought<'_>,
        sources: usize,
        vector_score: Option<f64>,
    ) -> Score {
        let mut points = 0.0;
        let mut reasons = Vec::new();

        let candidate_types = resource_entity_types(candidate);
        if !sought.entity_types.is_empty() && !candidate_types.is_empty() {
            let shared: Vec<&str> = sought
                .entity_types
                .iter()
                .filter(|stated| candidate_types.contains(stated))
                .map(String::as_str)
                .collect();
            let distinct: HashSet<&String> =
                sought.entity_types.iter().chain(candidate_types).collect();
            let overlap = shared.len() as f64 / distinct.len() as f64;
            let rarities = shared.iter().fold(0.0, |sum, stated| {
                let frequency = sought.entity_type_frequencies.get(*stated);
                sum + rarity(frequency.copied().unwrap_or(1))
            });
            points += overlap * 30.0 + rarities * 5.0;
            if !shared.is_empty() {
                reasons.push(format!("entity types: {}", shared.join(", ")));
            }
        }

        let mut connected = sought
            .connections
            .iter()
            .filter(|connection| connection.resource_id == candidate.id)
            .peekable();
        if connected.peek().is_some() {
            if connected.any(|connection| connection.bidirectional) {
                points += 20.0;
                reasons.push("bidirectional connection".to_owned());
            } else {
                points += 10.0;
                reasons.push("connected".to_owned());
            }
        }

        if let Some((gained, said)) = name_match(&candidate.name, sought.term) {
            points += gained;
            reasons.push(said.to_owned());
        }

        if let Some(date_created) = &candidate.date_created {
            points += recency(date_created, sought.now);
        }

        if let Some(vector_score) = vector_score {
            points += vector_score * 25.0;
            reasons.push("semantic similarity".to_owned());
        }

        if sources > 1 {
            points += sources as f64 * 3.0;
            reasons.push(format!("{sources} retrieval sources"));
        }

        Score {
            points: rounded(points),
            reasons,
        }
    }

    /// Add what a model gave its candidate, from 0 to 1: 25 times that more,
    /// rounded again. A model's score above 0.5 is said.
    pub fn add_model_score(&mut self, model_score: f64) {
        self.points = rounded(self.points + model_score * 25.0);
        if model_score > 0.5 {
            self.reasons.push("semantic match".to_owned());
        }
    }

    /// What the sum was made of, in the contract's order. `candidate` where
    /// it was made of nothing that is said.
    pub fn reason(&self) -> String {
        if self.reasons.is_empty() {
            "candidate".to_owned()
        } else {
            self.reasons.join("; ")
        }
    }
}
