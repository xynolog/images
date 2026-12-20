//! The five prompts a Librarian sends a model, each made from plain values,
//! with the token limit and the temperature it is sent with. Protocol's
//! `specs/src/librarian/prompt-cases.json` states each to its last
//! character.
//!
//! What a prompt may be given is bounded where the prompt is made, so
//! whoever makes one hands over all it has: every candidate, every connected
//! resource, the whole of a text.

use xynolog::types::Motivation;

use crate::cut::{first, last};

/// The most candidates a score prompt lists.
pub(crate) const CANDIDATES: usize = 20;

/// The most connected resources a score prompt names.
const CONNECTED_FOR_A_SCORE: usize = 5;

/// The most connected resources a relationship prompt names.
const CONNECTED: usize = 10;

/// The most citing resources a relationship prompt names.
const CITING: usize = 5;

/// The most sibling entity types a relationship prompt names.
const SIBLINGS: usize = 10;

/// The most of a resource's text a resource-summary prompt has.
const CONTENT: usize = 2000;

/// The most of a stub a reference-suggestions prompt has.
const STUB: usize = 500;

/// The most text on each side of a passage an annotation-summary prompt has,
/// and what a summary states of it.
pub(crate) const NEAR: usize = 200;

/// A prompt, and the token limit and the temperature it is sent with.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub text: String,
    pub max_tokens: u64,
    pub temperature: f64,
}

/// A candidate, as a score prompt lists one.
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub entity_types: &'a [String],
}

/// What a score prompt is made from.
#[derive(Debug, Clone, Copy)]
pub struct Score<'a> {
    /// The text the annotation selects.
    pub selected: Option<&'a str>,
    /// What the annotation's author typed to say what is meant.
    pub hint: Option<&'a str>,
    pub motivation: Motivation,
    /// The name of the annotation's resource.
    pub source: &'a str,
    /// What the annotation's body says: a line only for a comment or an
    /// assessment.
    pub body: Option<&'a str>,
    pub entity_types: &'a [String],
    /// The names of the resources the annotation's resource is connected to.
    pub connected: &'a [&'a str],
    /// The relationship sentence gathered for the annotation.
    pub relationship: Option<&'a str>,
    /// Numbered from 1 in the order given.
    pub candidates: &'a [Candidate<'a>],
}

/// What a relationship prompt is made from.
#[derive(Debug, Clone, Copy)]
pub struct Relationship<'a> {
    /// The text the annotation selects.
    pub passage: &'a str,
    /// The names of the resources the annotation's resource is connected to.
    pub connected: &'a [&'a str],
    /// The names of the resources that cite the annotation's resource.
    pub cited_by: &'a [&'a str],
    /// The entity types of the other annotations on the resource.
    pub sibling_entity_types: &'a [String],
    pub entity_types: &'a [String],
}

/// What a resource-summary prompt is made from.
#[derive(Debug, Clone, Copy)]
pub struct ResourceSummary<'a> {
    pub name: &'a str,
    pub content: &'a str,
    pub entity_types: &'a [String],
}

/// What a reference-suggestions prompt is made from.
#[derive(Debug, Clone, Copy)]
pub struct ReferenceSuggestions<'a> {
    pub title: &'a str,
    pub entity_type: Option<&'a str>,
    /// A short text already written for the reference.
    pub stub: Option<&'a str>,
}

/// What an annotation-summary prompt is made from.
#[derive(Debug, Clone, Copy)]
pub struct AnnotationSummary<'a> {
    /// The resource's name.
    pub resource: &'a str,
    pub before: &'a str,
    pub selected: &'a str,
    pub after: &'a str,
    pub entity_types: &'a [String],
}

/// What is stated, where it has anything in it.
fn said(stated: Option<&str>) -> Option<&str> {
    stated.filter(|text| !text.is_empty())
}

/// The first `most` of a list, as every prompt writes one.
fn listed(names: &[impl AsRef<str>], most: usize) -> String {
    let named: Vec<&str> = names.iter().take(most).map(AsRef::as_ref).collect();
    named.join(", ")
}

/// The passage or the search term a reference makes of its selected text and
/// its hint: each left out where it is absent or empty, joined by `between`.
pub(crate) fn passage(selected: Option<&str>, hint: Option<&str>, between: &str) -> String {
    let parts: Vec<&str> = [said(selected), said(hint)].into_iter().flatten().collect();
    parts.join(between)
}

impl Score<'_> {
    /// The prompt that asks how well each candidate answers a reference.
    pub fn prompt(&self) -> Prompt {
        let passage_text = passage(self.selected, self.hint, " \u{2014} ");
        let term = passage(self.selected, self.hint, " ");
        let mut context = vec![
            format!("Annotation motivation: {}", self.motivation.as_str()),
            format!("Source resource: {}", self.source),
        ];
        let label = match self.motivation {
            Motivation::Commenting => Some("Comment"),
            Motivation::Assessing => Some("Assessment"),
            Motivation::Highlighting | Motivation::Linking | Motivation::Tagging => None,
        };
        if let (Some(label), Some(body)) = (label, said(self.body)) {
            context.push(format!("{label}: {body}"));
        }
        if !self.entity_types.is_empty() {
            let types = listed(self.entity_types, self.entity_types.len());
            context.push(format!("Annotation entity types: {types}"));
        }
        if !self.connected.is_empty() {
            let names = listed(self.connected, CONNECTED_FOR_A_SCORE);
            context.push(format!("Connected resources: {names}"));
        }
        if let Some(relationship) = said(self.relationship) {
            context.push(format!("Relationship context: {relationship}"));
        }
        let candidates: Vec<String> = self
            .candidates
            .iter()
            .take(CANDIDATES)
            .enumerate()
            .map(|(before, candidate)| {
                let types = if candidate.entity_types.is_empty() {
                    "none".to_owned()
                } else {
                    listed(candidate.entity_types, candidate.entity_types.len())
                };
                format!(
                    "{}. \"{}\" (id: {}, types: {types})",
                    before + 1,
                    candidate.name,
                    candidate.id
                )
            })
            .collect();
        Prompt {
            text: format!(
                "Given this passage and context, score each candidate resource's semantic relevance on a scale of 0.0 to 1.0.\n\
                 \n\
                 Passage: \"{passage_text}\"\n\
                 Search term: \"{term}\"\n\
                 {}\n\
                 \n\
                 Candidates:\n\
                 {}\n\
                 \n\
                 Answer with one element for each candidate: its number as `candidate` and its score as `score`.",
                context.join("\n"),
                candidates.join("\n"),
            ),
            max_tokens: 400,
            temperature: 0.1,
        }
    }
}

impl Relationship<'_> {
    /// The prompt that asks for the sentence that says how a passage relates
    /// to what is around it. A list with nothing in it has no line.
    pub fn prompt(&self) -> Prompt {
        let mut parts = vec![format!("Passage: \"{}\"", self.passage)];
        if !self.connected.is_empty() {
            let names = listed(self.connected, CONNECTED);
            parts.push(format!("Connected resources: {names}"));
        }
        if !self.cited_by.is_empty() {
            parts.push(format!("Cited by: {}", listed(self.cited_by, CITING)));
        }
        if !self.sibling_entity_types.is_empty() {
            let types = listed(self.sibling_entity_types, SIBLINGS);
            parts.push(format!("Sibling entity types: {types}"));
        }
        if !self.entity_types.is_empty() {
            let types = listed(self.entity_types, self.entity_types.len());
            parts.push(format!("Annotation entity types: {types}"));
        }
        Prompt {
            text: format!(
                "Given this annotation passage and its knowledge graph neighborhood, write a 1-2 sentence summary of how this passage \
                 relates to its surrounding resources and what kind of resource would best resolve this reference.\n\
                 \n\
                 {}\n\
                 \n\
                 Summary:",
                parts.join("\n"),
            ),
            max_tokens: 150,
            temperature: 0.3,
        }
    }
}

impl ResourceSummary<'_> {
    /// The prompt that asks for a summary of a resource. With no entity
    /// types their line is empty and is still there. A content that is cut is
    /// followed by three full stops.
    pub fn prompt(&self) -> Prompt {
        let types = if self.entity_types.is_empty() {
            String::new()
        } else {
            format!(
                "Key entity types: {}",
                listed(self.entity_types, self.entity_types.len())
            )
        };
        let shown = first(self.content, CONTENT);
        let cut = if shown.len() < self.content.len() {
            "..."
        } else {
            ""
        };
        Prompt {
            text: format!(
                "Create a brief, intelligent summary of this resource titled \"{}\".\n\
                 {types}\n\
                 \n\
                 Resource content:\n\
                 {shown}{cut}\n\
                 \n\
                 Write a 2-3 sentence summary that captures the key points and would help someone understand what this resource contains.",
                self.name,
            ),
            max_tokens: 150,
            temperature: 0.5,
        }
    }
}

impl ReferenceSuggestions<'_> {
    /// The prompt that asks what to look at next for a reference. An entity
    /// type or a stub that is absent or empty is left out.
    pub fn prompt(&self) -> Prompt {
        let kind = said(self.entity_type)
            .map_or_else(String::new, |entity_type| format!(" (type: {entity_type})"));
        let stub = said(self.stub).map_or_else(String::new, |stub| {
            format!(" with current stub: \"{}\"", first(stub, STUB))
        });
        Prompt {
            text: format!(
                "For a reference titled \"{}\"{kind}{stub}, suggest 3 specific, actionable next steps or related topics to explore.\n\
                 \n\
                 Answer with at most three elements, each one suggestion.",
                self.title,
            ),
            max_tokens: 200,
            temperature: 0.8,
        }
    }
}

impl AnnotationSummary<'_> {
    /// The prompt that asks for a summary of a passage where it stands: with
    /// the nearest of the text before it and after it. With no entity types
    /// the last line ends with the space after its colon.
    pub fn prompt(&self) -> Prompt {
        Prompt {
            text: format!(
                "Summarize this text in context:\n\
                 \n\
                 Context before: \"{}\"\n\
                 Selected exact: \"{}\"\n\
                 Context after: \"{}\"\n\
                 \n\
                 Resource: {}\n\
                 Entity types: {}",
                last(self.before, NEAR),
                self.selected,
                first(self.after, NEAR),
                self.resource,
                listed(self.entity_types, self.entity_types.len()),
            ),
            max_tokens: 500,
            temperature: 0.5,
        }
    }
}
