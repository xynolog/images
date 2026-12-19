//! How each span was anchored: counted, and warned of where the place may be
//! the wrong one.

use xynolog::types::{KbDid, ReconciledSpan};

use crate::telemetry::DetectionLabel;

pub fn note_anchor(_kb: &KbDid, _label: DetectionLabel, _exact: &str, _found: &ReconciledSpan) {}
