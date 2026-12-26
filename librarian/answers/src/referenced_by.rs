//! What refers to a resource: a page of the annotations elsewhere that link
//! to it, each with the name of the resource it is on, and of the
//! conversations it is a message of or a text given in, each with what it is
//! called (protocol/contract/LIBRARIAN.md § What refers to a resource).
//!
//! Only the graph can say what refers to a resource. It is asked as it is:
//! nothing here waits for it.

use std::collections::{BTreeMap, HashMap, HashSet};

use futures::future::{join, join_all};
use xynolog::annotations::{exact_text, target_selector, target_source};
use xynolog::types::{
    Annotation, AnnotationReference, AnnotationReferenceTarget, AnnotationReferenceTargetSelector,
    ConversationId, ConversationReference, GatherReferencedByRequest, GetReferencedByResponse,
    IncomingReference, ResourceDescriptor, ResourceId,
};
use xynolog_graph::store::{GraphReader, Reference};

use crate::gathering::Ungathered;
use crate::grace::{Graced, resource_with_view_grace};
use crate::reads::Record;
use crate::said;

/// Where the page of a request that states no offset begins.
const FIRST_OFFSET: u64 = 0;

/// How many entries a page has at most, for a request that states no limit.
pub(crate) const PAGE_LIMIT: u16 = 50;

/// What is known of a resource the page's annotations are on. `None` where
/// nobody holds a description of it.
async fn citing(
    source: &ResourceId,
    graph: &impl GraphReader,
    record: &impl Record,
) -> Option<ResourceDescriptor> {
    match resource_with_view_grace(graph, record, source).await {
        Graced::Graph(resource) => Some(resource),
        Graced::Record(resource) => {
            said::citing_from_view(source).write();
            Some(resource)
        }
        Graced::Neither => {
            said::citing_undescribed(source).write();
            None
        }
    }
}

/// What each of a page's conversations is called. Nothing is asked where it
/// has none, and none is answered where they cannot be read.
async fn titles(
    of: &[ConversationId],
    referred_to: &ResourceId,
    record: &impl Record,
) -> BTreeMap<ConversationId, String> {
    if of.is_empty() {
        return BTreeMap::new();
    }
    record.titles(of).await.unwrap_or_else(|unread| {
        said::conversations_untitled(referred_to, &unread).write();
        BTreeMap::new()
    })
}

/// The entry of one annotation. It states no name where its resource has
/// none to state: none is made up.
fn by_annotation(annotation: &Annotation, on: Option<&ResourceDescriptor>) -> AnnotationReference {
    let target = AnnotationReferenceTarget {
        source: target_source(&annotation.target).clone(),
        selector: AnnotationReferenceTargetSelector {
            exact: exact_text(target_selector(&annotation.target)).to_owned(),
        },
    };
    AnnotationReference {
        resource_name: on
            .map(|resource| resource.name.clone())
            .filter(|name| !name.is_empty()),
        ..AnnotationReference::new(annotation.id.clone(), target)
    }
}

/// The page a `gather:referenced-by-requested` asks for, in the graph's
/// order, and how many annotations and conversations the graph answered in
/// all. Each resource the page's annotations are on is read once, and no
/// other is; what the page's conversations are called is asked once.
pub async fn answer(
    request: &GatherReferencedByRequest,
    graph: &impl GraphReader,
    record: &impl Record,
) -> Result<GetReferencedByResponse, Ungathered> {
    let resource_id = &request.resource_id;
    said::citations_sought(resource_id, request.motivation).write();
    // A resource nobody made is no resource nothing refers to.
    if record.described(resource_id).await?.is_none() {
        return Err(Ungathered::Absent("Resource not found".to_owned()));
    }
    let referring = graph
        .get_resource_referenced_by(resource_id, request.motivation)
        .await
        .map_err(Ungathered::GraphUnread)?;

    let offset = request.offset.unwrap_or(FIRST_OFFSET);
    let limit = request.limit.unwrap_or(PAGE_LIMIT);
    // An offset too great to count to is past the last of them.
    let passed_over = usize::try_from(offset).unwrap_or(usize::MAX);
    let page: Vec<&Reference> = referring
        .iter()
        .skip(passed_over)
        .take(limit.into())
        .collect();

    let mut seen = HashSet::new();
    let mut sources: Vec<&ResourceId> = Vec::new();
    let mut conversations: Vec<ConversationId> = Vec::new();
    for reference in &page {
        match reference {
            Reference::Annotation(annotation) => {
                let source = target_source(&annotation.target);
                if seen.insert(source) {
                    sources.push(source);
                }
            }
            Reference::Conversation(conversation_id) => {
                conversations.push(conversation_id.clone());
            }
        }
    }
    let (described, mut titled) = join(
        join_all(sources.iter().map(|source| citing(source, graph, record))),
        titles(&conversations, resource_id, record),
    )
    .await;
    let on: HashMap<&ResourceId, ResourceDescriptor> = sources
        .into_iter()
        .zip(described)
        .filter_map(|(source, resource)| Some((source, resource?)))
        .collect();

    Ok(GetReferencedByResponse {
        referenced_by: page
            .into_iter()
            .map(|reference| match reference {
                Reference::Annotation(annotation) => {
                    let on = on.get(target_source(&annotation.target));
                    IncomingReference::AnnotationReference(by_annotation(annotation, on))
                }
                Reference::Conversation(conversation_id) => {
                    IncomingReference::ConversationReference(ConversationReference {
                        title: titled.remove(conversation_id),
                        ..ConversationReference::new(conversation_id.clone())
                    })
                }
            })
            .collect(),
        total: referring.len() as u64,
        offset,
        limit: limit.into(),
    })
}
