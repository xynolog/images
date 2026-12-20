//! How each span was anchored: counted, and warned of where the place may be
//! the wrong one.
//!
//! That a span is the text's own words is checked where its annotation is
//! built, and cannot fail here. What can be wrong is which place was meant,
//! and two ways of finding a span choose a likely place and not a sure one:
//! first of many, where the text has the words in several places and nothing
//! the model said chose among them, and a fuzzy match, where the text does
//! not have them as quoted and a looser search found them. Neither is a
//! failure. Both are where a span may be the wrong one.
//!
//! Every kind of detection notes its anchors here, so that one rule says
//! which are doubtful.

use xynolog::types::{AnchorMethod, KbDid, ReconciledSpan};

use crate::said;
use crate::telemetry::{DetectionLabel, record_anchor};

/// Count one anchor by what was anchored and how it was `found`, and warn of
/// one that may be the wrong place.
///
/// Every anchor is counted, the sure ones too: a warning says one anchor was
/// doubtful, and only the share of all of them says how far a job's spans are
/// to be trusted. `exact` is the words as the model quoted them.
pub fn note_anchor(kb: &KbDid, label: DetectionLabel, exact: &str, found: &ReconciledSpan) {
    let (method, doubtful) = match found {
        ReconciledSpan::UniqueMatch(_) => (AnchorMethod::UniqueMatch, false),
        ReconciledSpan::ContextRecovered(_) => (AnchorMethod::ContextRecovered, false),
        ReconciledSpan::FirstOfMany(_) => (AnchorMethod::FirstOfMany, true),
        ReconciledSpan::FuzzyMatch(_) => (AnchorMethod::FuzzyMatch, true),
    };
    record_anchor(kb, label, method);
    if doubtful {
        said::anchored_in_doubt(label, exact, method).write();
    }
}
