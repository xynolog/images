//! The citations of a generated text.
//!
//! Under `cite` a model is asked to wrap the words of each claim in a token
//! that names the source it rests on: `[[<resourceId>: <claim>]]`, or
//! `[[<resourceId>/<annotationId>: <claim>]]` where the passage it read came
//! from an annotation, with several sources' ids separated by commas. Such a
//! token is marked: it is taken out of the text and its claim left where it
//! stood, and its citations are of exactly that claim. A bare token, one with
//! no claim, `[[<resourceId>]]`, is replaced by the name the context gave its
//! source, and its citation is of exactly that name. So nothing is guessed. A
//! token is transport and never content. What a model invents is never
//! linked: an id the context did not show cites nothing, and a warning says
//! so. Nor is a source named that the context named only by its id.
//!
//! Protocol's `specs/src/worker/citation-cases.json` holds the rule.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use xynolog::text_offsets::Offsets;
use xynolog::types::{
    AnnotationId, GatheredContext, GatheredContextFocus, KnowledgeGraphNodesItem, ResourceId,
    SupportedMediaType,
};

use crate::said;

/// One claim of a generated text, and the source it cites.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationCitation {
    /// The resource cited: one the context showed.
    pub resource_id: ResourceId,
    /// The annotation the cited passage came from, where the token named
    /// one: one the context showed.
    pub annotation_id: Option<AnnotationId>,
    /// Where the cited words start in the text without its tokens: the claim
    /// a marked token wrapped, or the name a bare one became.
    pub start: u64,
    /// Where they end.
    pub end: u64,
    /// The text between the two.
    pub exact: String,
}

/// The ids a gathered context makes citable, and the names it gives them:
/// what a token is held to, and what a bare one becomes.
///
/// They are text and no ids yet. A context's related content is keyed by
/// text, and a key that is no resource id is never cited.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CitableIds {
    pub resource_ids: BTreeSet<String>,
    pub annotation_ids: BTreeSet<String>,
    /// The name of each citable resource the context names by more than its
    /// id.
    pub names: BTreeMap<String, String>,
}

/// A citation a token asked for that cites nothing, and why: by the ids as
/// the model wrote them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DroppedCitation {
    /// The context showed no such resource.
    ResourceNotShown { resource: String },
    /// The context showed no such annotation. A citation half invented cites
    /// nothing.
    AnnotationNotShown {
        resource: String,
        annotation: String,
    },
    /// A bare token's source, which the context named only by its id.
    NotNamed { resource: String },
}

/// A generated text without its tokens, the citations they made, and those
/// they asked for that cite nothing, in the order the text asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCitations {
    pub content: String,
    pub citations: Vec<GenerationCitation>,
    pub dropped: Vec<DroppedCitation>,
}

/// A format no rule here writes a name in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoNameWritten {
    pub format: SupportedMediaType,
}

impl fmt::Display for NoNameWritten {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "No rule writes a cited name in {}", self.format.as_str())
    }
}

impl std::error::Error for NoNameWritten {}

/// The ids the context put before the model, each of which the prompt labels
/// a passage with, and the names it gave them.
///
/// Of resources: the focus (for a focus that is an annotation, the resource
/// the annotation is in), every node of the graph that is a resource, the
/// resource of every semantically similar passage, and every key of a
/// resource focus's related content. Of annotations: the one a similar
/// passage came from, which is the only annotation id a label carries. Not
/// the annotation a focus is, and not an annotation among the graph's nodes.
/// There is none of either where there is no context.
///
/// A resource's name is the first the context gives it, read in that order
/// (the focus's name, a graph node's label, a similar passage's resource
/// name), that is more than white space and more than the resource's id,
/// without the white space at its ends. A key of the related content brings
/// none. So a resource the context names only by its id, as the Librarian
/// labels a citer whose view it could not read, has no name.
pub fn collect_citable_ids(context: Option<&GatheredContext>) -> CitableIds {
    let mut citable = CitableIds::default();
    let Some(context) = context else {
        return citable;
    };
    match &context.focus {
        GatheredContextFocus::Annotation(focus) => {
            citable.named(&focus.source_resource.id, &focus.source_resource.name);
        }
        GatheredContextFocus::Resource(focus) => {
            citable.named(&focus.resource.id, &focus.resource.name);
            let related = focus
                .content
                .iter()
                .filter_map(|content| content.related.as_ref());
            citable
                .resource_ids
                .extend(related.flat_map(BTreeMap::keys).cloned());
        }
    }
    for node in &context.graph.nodes {
        match node {
            KnowledgeGraphNodesItem::GraphResourceNode(node) => {
                citable.named(&node.id, &node.label);
            }
            KnowledgeGraphNodesItem::GraphAnnotationNode(_) => {}
        }
    }
    for passage in context
        .semantic_context
        .iter()
        .flat_map(|found| &found.similar)
    {
        citable.named(&passage.resource_id, &passage.resource_name);
        citable
            .annotation_ids
            .extend(passage.annotation_id.iter().map(ToString::to_string));
    }
    citable
}

impl CitableIds {
    /// A resource the context showed, by the name it gave it there.
    fn named(&mut self, resource_id: &ResourceId, name: &str) {
        let id = resource_id.as_str();
        self.resource_ids.insert(id.to_owned());
        let words = name.trim();
        if !words.is_empty() && words != id {
            self.names
                .entry(id.to_owned())
                .or_insert_with(|| words.to_owned());
        }
    }

    /// The ids a citation names, where the context showed them. Each is an id
    /// by the spec's rule, and one the context showed.
    fn shown(
        &self,
        cited: &Cited<'_>,
    ) -> Result<(ResourceId, Option<AnnotationId>), DroppedCitation> {
        let resource = cited.resource.to_owned();
        let Some(resource_id) = ResourceId::new(cited.resource)
            .ok()
            .filter(|id| self.resource_ids.contains(id.as_str()))
        else {
            return Err(DroppedCitation::ResourceNotShown { resource });
        };
        let Some(annotation) = cited.annotation else {
            return Ok((resource_id, None));
        };
        let Some(annotation_id) = AnnotationId::new(annotation)
            .ok()
            .filter(|id| self.annotation_ids.contains(id.as_str()))
        else {
            return Err(DroppedCitation::AnnotationNotShown {
                resource,
                annotation: annotation.to_owned(),
            });
        };
        Ok((resource_id, Some(annotation_id)))
    }
}

/// One citation of a token, by its ids as they are written.
struct Cited<'t> {
    resource: &'t str,
    annotation: Option<&'t str>,
}

/// A token: its citations, in the order it names them, and the claim of a
/// marked one.
struct Token<'t> {
    cited: Vec<Cited<'t>>,
    claim: Option<&'t str>,
}

/// Anything of a token but an id: what ends one.
fn ends_an_id(character: char) -> bool {
    character.is_whitespace() || matches!(character, '[' | ']' | '/')
}

/// The id `text` begins with, and what is after it: one or more characters
/// of which `ends` is true of none.
fn id_at(text: &str, ends: fn(char) -> bool) -> Option<(&str, &str)> {
    let end = text.find(ends).unwrap_or(text.len());
    (end > 0).then(|| text.split_at(end))
}

/// The citation `text` begins with, and what is after it: an id, or two
/// parted by `/`.
fn citation_at(text: &str, ends: fn(char) -> bool) -> Option<(Cited<'_>, &str)> {
    let (resource, after) = id_at(text, ends)?;
    let Some(second) = after.strip_prefix('/') else {
        let cited = Cited {
            resource,
            annotation: None,
        };
        return Some((cited, after));
    };
    let (annotation, after) = id_at(second, ends)?;
    let cited = Cited {
        resource,
        annotation: Some(annotation),
    };
    Some((cited, after))
}

/// The marked token whose inside `text` begins with, and what is after the
/// token: one or more citations parted by commas, white space around a comma
/// passed over, then `:` and the claim, which ends at the first `]]`. An id of
/// it has no `,` and no `:`, which part its citations and end them.
fn marked_at(text: &str) -> Option<(Token<'_>, &str)> {
    let ends = |character| ends_an_id(character) || matches!(character, ',' | ':');
    let mut cited = Vec::new();
    let mut rest = text;
    loop {
        let (citation, after) = citation_at(rest, ends)?;
        cited.push(citation);
        if let Some(claimed) = after.strip_prefix(':') {
            let (claim, after) = claimed.split_once("]]")?;
            let claim = Some(claim);
            return Some((Token { cited, claim }, after));
        }
        rest = after.trim_start().strip_prefix(',')?.trim_start();
    }
}

/// The bare token whose inside `text` begins with, and what is after the
/// token.
fn bare_at(text: &str) -> Option<(Token<'_>, &str)> {
    let (citation, after) = citation_at(text, ends_an_id)?;
    let token = Token {
        cited: vec![citation],
        claim: None,
    };
    Some((token, after.strip_prefix("]]")?))
}

/// The first token of `text`: what is before it, the token, and what is after
/// it. What can be read as marked is. Anything else in double brackets is no
/// token, and stays in the text.
fn first_token(text: &str) -> Option<(&str, Token<'_>, &str)> {
    text.match_indices('[').find_map(|(index, _)| {
        let inside = text[index..].strip_prefix("[[")?;
        let (token, after) = marked_at(inside).or_else(|| bare_at(inside))?;
        Some((&text[..index], token, after))
    })
}

/// A text so far, and its length. A position in it is final: what is added
/// later moves nothing before it.
#[derive(Default)]
struct Written {
    text: String,
    length: u64,
}

impl Written {
    /// Add `text`, and answer where it starts and ends.
    fn add(&mut self, text: &str) -> (u64, u64) {
        let start = self.length;
        self.text.push_str(text);
        self.length += Offsets::of(text).len() as u64;
        (start, self.length)
    }
}

/// `name` as a text in `format` writes it to be read as itself.
///
/// Plain text is read as it is. Markdown, and Typst, which is what a PDF is
/// written in, read a punctuation character as markup in some places and not
/// in others, and each reads any ASCII punctuation character after a
/// backslash as itself: so each of a name's is written after one, wherever the
/// name stands.
fn written_in(format: SupportedMediaType, name: &str) -> Result<String, NoNameWritten> {
    match format {
        SupportedMediaType::TextPlain => Ok(name.to_owned()),
        SupportedMediaType::TextMarkdown | SupportedMediaType::ApplicationPdf => {
            let mut written = String::with_capacity(name.len());
            for character in name.chars() {
                if character.is_ascii_punctuation() {
                    written.push('\\');
                }
                written.push(character);
            }
            Ok(written)
        }
        format => Err(NoNameWritten { format }),
    }
}

/// `content` without its citation tokens, and a citation for each of their
/// citations that names what `citable` holds.
///
/// Tokens are taken left to right. A marked token whose claim is not empty is
/// replaced by its claim, and each of its citations cites exactly that claim.
/// A bare token is replaced by the name `citable` holds for its source, as
/// `written_as` writes it, and cites exactly that. A marked token whose claim
/// is empty is taken as bare tokens are, one for each of its citations, in
/// order, each after where the one before it ended. Where a token puts
/// something in its place, the text since the token before it is kept as it
/// is. Where it puts nothing, the spaces and tabs at the very end of that text
/// are left out with it. The text after the last token is kept as it is.
///
/// A citation cites nothing, and a warning names its first id, when that id is
/// no `ResourceId` or is not among `citable`'s; when it has a second id that
/// is no `AnnotationId` or is not among `citable`'s; and, of a bare token,
/// when `citable` holds no name for its source. A marked token's claim stays
/// in the text whatever its citations make.
///
/// Fails where a name is to be written and no rule writes one in `written_as`:
/// a yield job is refused such a format before anything is asked.
pub fn resolve_citation_tokens(
    content: &str,
    citable: &CitableIds,
    written_as: SupportedMediaType,
) -> Result<ResolvedCitations, NoNameWritten> {
    let mut clean = Written::default();
    let mut citations = Vec::new();
    let mut dropped = Vec::new();
    let mut drop_it = |citation: DroppedCitation| {
        said::citation_dropped(&citation).write();
        dropped.push(citation);
    };

    let mut rest = content;
    while let Some((mut before, token, after)) = first_token(rest) {
        rest = after;
        let claim = token.claim.map(str::trim).filter(|claim| !claim.is_empty());

        if let Some(claim) = claim {
            // The claim takes the token's place, so the space before the token is the claim's to keep.
            clean.add(before);
            let (start, end) = clean.add(claim);
            for cited in &token.cited {
                match citable.shown(cited) {
                    Ok((resource_id, annotation_id)) => citations.push(GenerationCitation {
                        resource_id,
                        annotation_id,
                        start,
                        end,
                        exact: claim.to_owned(),
                    }),
                    Err(not_shown) => drop_it(not_shown),
                }
            }
            continue;
        }

        for cited in &token.cited {
            let named = citable
                .shown(cited)
                .and_then(|(resource_id, annotation_id)| {
                    match citable.names.get(resource_id.as_str()) {
                        Some(name) => Ok((resource_id, annotation_id, name)),
                        None => Err(DroppedCitation::NotNamed {
                            resource: resource_id.into(),
                        }),
                    }
                });
            match named {
                Ok((resource_id, annotation_id, name)) => {
                    // The name takes the token's place, so the space before the token is the name's to keep.
                    clean.add(before);
                    let exact = written_in(written_as, name)?;
                    let (start, end) = clean.add(&exact);
                    citations.push(GenerationCitation {
                        resource_id,
                        annotation_id,
                        start,
                        end,
                        exact,
                    });
                }
                Err(not_cited) => {
                    // A line end is neither a space nor a tab: spaces that stand before one are not at the end, and
                    // stay.
                    clean.add(before.trim_end_matches([' ', '\t']));
                    drop_it(not_cited);
                }
            }
            before = "";
        }
    }
    clean.add(rest);

    Ok(ResolvedCitations {
        content: clean.text,
        citations,
        dropped,
    })
}
