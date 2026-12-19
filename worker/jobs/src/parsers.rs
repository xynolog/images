//! What a model's reply to a detection is read as: the passages of the text
//! its elements propose.

use serde_json::Value;
use xynolog::types::{KbDid, TextSpan};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentMatch {
    pub span: TextSpan,
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssessmentMatch {
    pub span: TextSpan,
    pub assessment: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagMatch {
    pub span: TextSpan,
    pub category: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchored<Match> {
    pub matches: Vec<Match>,
    pub dropped: u64,
}

fn nothing<Match>() -> Anchored<Match> {
    Anchored {
        matches: Vec::new(),
        dropped: 0,
    }
}

pub fn read_highlights(_kb: &KbDid, _elements: &[Value], _text: &str) -> Anchored<TextSpan> {
    nothing()
}

pub fn read_comments(_kb: &KbDid, _elements: &[Value], _text: &str) -> Anchored<CommentMatch> {
    nothing()
}

pub fn read_assessments(
    _kb: &KbDid,
    _elements: &[Value],
    _text: &str,
) -> Anchored<AssessmentMatch> {
    nothing()
}

pub fn read_tags(
    _kb: &KbDid,
    _elements: &[Value],
    _text: &str,
    _category: &str,
) -> Anchored<TagMatch> {
    nothing()
}
