//! What refers to a resource: a page of the annotations elsewhere that link
//! to it, each with the name of the resource it is on
//! (protocol/contract/LIBRARIAN.md § What refers to a resource).
//!
//! Only the graph can say which links arrive at a resource. It is asked as
//! it is: nothing here waits for it.

use std::collections::{HashMap, HashSet};

use futures::future::join_all;
use serde_json::json;
use xynolog::annotations::{exact_text, target_selector, target_source};
use xynolog::types::{
    Annotation, GatherReferencedByRequest, GetReferencedByResponse,
    GetReferencedByResponseReferencedByItem, GetReferencedByResponseReferencedByItemTarget,
    GetReferencedByResponseReferencedByItemTargetSelector, ResourceDescriptor, ResourceId,
};
use xynolog_graph::store::GraphReader;

use crate::gathering::Ungathered;
use crate::grace::{Graced, resource_with_view_grace};
use crate::reads::Record;

/// Where the page of a request that states no offset begins.
const FIRST_OFFSET: u64 = 0;

/// How many annotations a page has at most, for a request that states no
/// limit.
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
            xynolog_logging::info(
                "A citing resource was read from its view: the graph does not hold it",
                json!({"resourceId": source}),
            );
            Some(resource)
        }
        Graced::Neither => {
            xynolog_logging::warn(
                "Referenced resource not found in graph or view",
                json!({"resourceId": source}),
            );
            None
        }
    }
}

/// The entry of one annotation. It states no name where its resource has
/// none to state: none is made up.
fn entry(
    annotation: &Annotation,
    on: Option<&ResourceDescriptor>,
) -> GetReferencedByResponseReferencedByItem {
    let target = GetReferencedByResponseReferencedByItemTarget {
        source: target_source(&annotation.target).clone(),
        selector: GetReferencedByResponseReferencedByItemTargetSelector {
            exact: exact_text(target_selector(&annotation.target)).to_owned(),
        },
    };
    GetReferencedByResponseReferencedByItem {
        resource_name: on
            .map(|resource| resource.name.clone())
            .filter(|name| !name.is_empty()),
        ..GetReferencedByResponseReferencedByItem::new(annotation.id.clone(), target)
    }
}

/// The page a `gather:referenced-by-requested` asks for, in the graph's
/// order, and how many annotations the graph answered in all. Each resource
/// the page's annotations are on is read once, and no other is.
pub async fn answer(
    request: &GatherReferencedByRequest,
    graph: &impl GraphReader,
    record: &impl Record,
) -> Result<GetReferencedByResponse, Ungathered> {
    let resource_id = &request.resource_id;
    xynolog_logging::debug(
        "Looking for annotations referencing resource",
        json!({
            "resourceId": resource_id,
            "motivation": request.motivation.map_or("all", |motivation| motivation.as_str()),
        }),
    );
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
    let page: Vec<&Annotation> = referring
        .iter()
        .skip(passed_over)
        .take(limit.into())
        .collect();

    let mut seen = HashSet::new();
    let sources: Vec<&ResourceId> = page
        .iter()
        .map(|annotation| target_source(&annotation.target))
        .filter(|source| seen.insert(*source))
        .collect();
    let described = join_all(sources.iter().map(|source| citing(source, graph, record))).await;
    let on: HashMap<&ResourceId, ResourceDescriptor> = sources
        .into_iter()
        .zip(described)
        .filter_map(|(source, resource)| Some((source, resource?)))
        .collect();

    Ok(GetReferencedByResponse {
        referenced_by: page
            .into_iter()
            .map(|annotation| entry(annotation, on.get(target_source(&annotation.target))))
            .collect(),
        total: referring.len() as u64,
        offset,
        limit: limit.into(),
    })
}
