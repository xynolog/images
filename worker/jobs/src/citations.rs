//! The citations of a generated text.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use xynolog::types::{AnnotationId, GatheredContext, ResourceId, SupportedMediaType};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationCitation {
    pub resource_id: ResourceId,
    pub annotation_id: Option<AnnotationId>,
    pub start: u64,
    pub end: u64,
    pub exact: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CitableIds {
    pub resource_ids: BTreeSet<String>,
    pub annotation_ids: BTreeSet<String>,
    pub names: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DroppedCitation {
    ResourceNotShown {
        resource: String,
    },
    AnnotationNotShown {
        resource: String,
        annotation: String,
    },
    NotNamed {
        resource: String,
    },
}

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

pub fn collect_citable_ids(_context: Option<&GatheredContext>) -> CitableIds {
    CitableIds::default()
}

pub fn resolve_citation_tokens(
    content: &str,
    _citable: &CitableIds,
    _written_as: SupportedMediaType,
) -> Result<ResolvedCitations, NoNameWritten> {
    Ok(ResolvedCitations {
        content: content.to_owned(),
        citations: Vec::new(),
        dropped: Vec::new(),
    })
}
