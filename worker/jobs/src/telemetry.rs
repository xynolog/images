//! What a job tells OpenTelemetry of the calls it makes and of the spans it
//! anchors.

/// Which kind of `mark` job a call was made for, or a span anchored for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectionLabel {
    Highlight,
    Comment,
    Assessment,
    Tag,
    Reference,
}
