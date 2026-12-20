//! What a model's reply to a detection is read as: the passages of the text
//! its elements propose.
//!
//! A reply arrives as the elements of a JSON array, already parsed: a reply
//! that could not be read as one was a failure before this. Each element is
//! judged alone. One that is not as its kind requires is no proposal, and is
//! passed over. One that is proposes a passage, which is then looked for in
//! the whole text (`xynolog::annotations::reconcile`): the model states no
//! offset, and what is kept of a passage is the text's own words and the
//! text's own surroundings, never the model's. A proposal the text does not
//! hold is counted, because a job reports it.
//!
//! Protocol's `specs/src/worker/parser-cases.json` holds the reading.

use serde_json::Value;
use xynolog::annotations::reconcile;
use xynolog::types::{KbDid, Motivation, QuotedText, TextSpan};

use crate::anchor_audit::note_anchor;
use crate::said;
use crate::telemetry::DetectionLabel;

/// A passage of the text, and what the model says of it, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentMatch {
    pub span: TextSpan,
    pub comment: String,
}

/// A passage of the text, and the model's judgement of it, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssessmentMatch {
    pub span: TextSpan,
    pub assessment: String,
}

/// A passage of the text, and the category the call that found it was for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagMatch {
    pub span: TextSpan,
    pub category: String,
}

/// What became of a reply's proposals: the passages found in the text, and
/// how many proposals were found nowhere.
///
/// The second is counted because a job reports it as its errors. Dropped
/// without a count, the job would report what survived as what the model
/// proposed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchored<Match> {
    pub matches: Vec<Match>,
    pub dropped: u64,
}

/// The words an element quotes from the text, and what it says stands beside
/// them.
///
/// Nothing for an element that is no JSON object, and for one whose `exact`
/// is not text. Its `prefix` and its `suffix` are read only where they are
/// text, and nothing else it carries is read at all.
pub(crate) fn quoted_of(element: &Value) -> Option<QuotedText> {
    let text = |member: &str| element.get(member).and_then(Value::as_str);
    Some(QuotedText {
        prefix: text("prefix").map(str::to_owned),
        suffix: text("suffix").map(str::to_owned),
        ..QuotedText::new(text("exact")?)
    })
}

/// The words an element quotes, and what it says of them under `member`.
/// Nothing unless that is text that is not blank.
fn said_of(element: &Value, member: &str) -> Option<(QuotedText, String)> {
    let said = element.get(member)?.as_str()?;
    if said.trim().is_empty() {
        return None;
    }
    Some((quoted_of(element)?, said.to_owned()))
}

/// What a kind of detection's anchors are counted under, and what is said
/// with a proposal of it that is found nowhere: whose it was.
struct Kind<'a> {
    label: DetectionLabel,
    motivation: Motivation,
    category: Option<&'a str>,
}

/// Look for each proposal's words in `text`, and make of each one found what
/// `as_match` makes of its span and of what was said of it.
fn anchored<Said, Match>(
    kb: &KbDid,
    text: &str,
    proposals: Vec<(QuotedText, Said)>,
    kind: &Kind<'_>,
    as_match: impl Fn(TextSpan, Said) -> Match,
) -> Anchored<Match> {
    let mut matches = Vec::new();
    let mut dropped = 0;
    for (quoted, said_of_it) in proposals {
        let Some(found) = reconcile(text, &quoted) else {
            let unfound = match kind.category {
                Some(category) => said::tag_not_found(category, &quoted.exact),
                None => said::proposal_not_found(kind.motivation, &quoted.exact),
            };
            unfound.write();
            dropped += 1;
            continue;
        };
        note_anchor(kb, kind.label, &quoted.exact, &found);
        matches.push(as_match(TextSpan::from(found), said_of_it));
    }
    Anchored { matches, dropped }
}

/// The passages of `text` a highlighting reply proposes. A highlight is the
/// passage alone.
pub fn read_highlights(kb: &KbDid, elements: &[Value], text: &str) -> Anchored<TextSpan> {
    let proposals = elements
        .iter()
        .filter_map(|element| Some((quoted_of(element)?, ())))
        .collect();
    let kind = Kind {
        label: DetectionLabel::Highlight,
        motivation: Motivation::Highlighting,
        category: None,
    };
    anchored(kb, text, proposals, &kind, |span, ()| span)
}

/// The passages of `text` a commenting reply proposes, each with its comment.
/// An element with a blank one proposes nothing.
pub fn read_comments(kb: &KbDid, elements: &[Value], text: &str) -> Anchored<CommentMatch> {
    let proposals: Vec<_> = elements
        .iter()
        .filter_map(|element| said_of(element, "comment"))
        .collect();
    said::proposals_read(Motivation::Commenting, proposals.len(), elements.len()).write();
    let kind = Kind {
        label: DetectionLabel::Comment,
        motivation: Motivation::Commenting,
        category: None,
    };
    anchored(kb, text, proposals, &kind, |span, comment| CommentMatch {
        span,
        comment,
    })
}

/// The passages of `text` an assessing reply proposes, each with its
/// assessment. An element with a blank one proposes nothing.
pub fn read_assessments(kb: &KbDid, elements: &[Value], text: &str) -> Anchored<AssessmentMatch> {
    let proposals = elements
        .iter()
        .filter_map(|element| said_of(element, "assessment"))
        .collect();
    let kind = Kind {
        label: DetectionLabel::Assessment,
        motivation: Motivation::Assessing,
        category: None,
    };
    anchored(kb, text, proposals, &kind, |span, assessment| {
        AssessmentMatch { span, assessment }
    })
}

/// The passages of `text` a tagging reply proposes, each given `category`,
/// which the call was for: one the model names is not read.
pub fn read_tags(kb: &KbDid, elements: &[Value], text: &str, category: &str) -> Anchored<TagMatch> {
    let proposals: Vec<_> = elements
        .iter()
        .filter_map(|element| Some((quoted_of(element)?, ())))
        .collect();
    said::proposals_read(Motivation::Tagging, proposals.len(), elements.len()).write();
    let kind = Kind {
        label: DetectionLabel::Tag,
        motivation: Motivation::Tagging,
        category: Some(category),
    };
    anchored(kb, text, proposals, &kind, |span, ()| TagMatch {
        span,
        category: category.to_owned(),
    })
}
