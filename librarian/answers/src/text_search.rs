//! A search of the knowledge base's resources by text: the graph's page, the
//! vector index's where the graph found nothing, the previews
//! (Protocol's `specs/src/librarian/search-cases.json`), and the reply.
//!
//! The graph is asked first, and applies every filter before it cuts the
//! page. Only a first page that found nothing is answered by meaning.

use std::fmt;

use futures::future::join_all;
use serde_json::{Value, json};
use xynolog::types::{
    MatchResourcesRequest, MatchResourcesResponse, MatchResourcesResponseMatchKind,
    MatchResourcesResult, ResourceDescriptor,
};
use xynolog_graph::store::{GraphError, GraphReader, ResourceQuery};
use xynolog_service::content::ContentReads;
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::merge::merge_by_resource;
use xynolog_vectors::store::{
    SearchFilter, SearchOptions, StoreError, VectorReader, VectorSearchResult,
};

use crate::grace::{Graced, resource_with_view_grace};
use crate::limit::{LimitRefused, refuse_limit_below_least};
use crate::naming::named;
use crate::reads::{Profiles, Record};
use crate::resource_text::preview_of;
use crate::searching::Sources;

/// Where a search that states no offset begins.
const FIRST_OFFSET: u64 = 0;

/// How many resources a page has at most, for a search that states no limit.
const PAGE_LIMIT: u16 = 50;

/// How many chunks the index is asked for, for each resource of a page. It
/// answers chunks, and a resource of many could otherwise crowd the others
/// off the page.
const CHUNKS_FOR_EACH_RESOURCE: usize = 4;

/// One page of the resources a text search found.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// A resource of a semantic page carries the passage that matched as its
    /// `content`.
    pub resources: Vec<ResourceDescriptor>,
    /// How many matched in all.
    pub total: usize,
    pub match_kind: MatchResourcesResponseMatchKind,
}

impl Page {
    /// The page of a search that found nothing.
    fn nothing() -> Page {
        Page {
            resources: Vec::new(),
            total: 0,
            match_kind: MatchResourcesResponseMatchKind::Lexical,
        }
    }
}

/// Why a text search has no answer.
#[derive(Debug)]
pub enum Unsearched {
    Limit(LimitRefused),
    /// The graph could not be listed.
    Graph(GraphError),
    /// The vector index has no such collection, which no store has made yet.
    /// Any other failure of the index is a page that found nothing.
    Index(StoreError),
    /// The reply, its principals named, is no longer a reply.
    Reply(serde_json::Error),
}

impl fmt::Display for Unsearched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unsearched::Limit(refused) => refused.fmt(f),
            Unsearched::Graph(failed) => failed.fmt(f),
            Unsearched::Index(absent) => absent.fmt(f),
            Unsearched::Reply(unread) => unread.fmt(f),
        }
    }
}

impl std::error::Error for Unsearched {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Unsearched::Limit(_) => None,
            Unsearched::Graph(failed) => failed.source(),
            Unsearched::Index(absent) => absent.source(),
            Unsearched::Reply(unread) => unread.source(),
        }
    }
}

/// Where a search's page begins.
fn offset_of(filters: &MatchResourcesRequest) -> u64 {
    filters.offset.unwrap_or(FIRST_OFFSET)
}

/// How many resources a search's page has at most.
fn limit_of(filters: &MatchResourcesRequest) -> u16 {
    filters.limit.unwrap_or(PAGE_LIMIT)
}

/// A resource with `content` as its content.
fn with_content(mut resource: ResourceDescriptor, content: String) -> ResourceDescriptor {
    resource
        .rest
        .insert("content".to_owned(), Value::String(content));
    resource
}

/// The page a text search answers.
///
/// The text is searched without the white space at its two ends, and one
/// that is then empty finds nothing and asks no store. `semantic_floor` is
/// the least score a resource needs to be found by meaning.
pub async fn search_resources(
    filters: &MatchResourcesRequest,
    graph: &impl GraphReader,
    record: &impl Record,
    vectors: &impl VectorReader,
    embedding: &impl EmbeddingProvider,
    semantic_floor: f64,
) -> Result<Page, Unsearched> {
    refuse_limit_below_least(filters.limit).map_err(Unsearched::Limit)?;
    let offset = offset_of(filters) as usize;
    let limit = usize::from(limit_of(filters));
    let search = filters.search.trim();
    if search.is_empty() {
        return Ok(Page::nothing());
    }
    let entity_types: Vec<String> = filters
        .entity_type
        .iter()
        .filter(|entity_type| !entity_type.is_empty())
        .cloned()
        .collect();
    let listing = graph
        .list_resources(&ResourceQuery {
            entity_types: entity_types.clone(),
            search: Some(search.to_owned()),
            archived: filters.archived,
            offset,
            limit,
        })
        .await
        .map_err(Unsearched::Graph)?;
    // The index costs an embedding, so it is asked only for a first page that would otherwise be empty. It holds no
    // chunk of an archived resource: the Smelter takes them out.
    if listing.total > 0 || offset > 0 || filters.archived == Some(true) {
        return Ok(Page {
            resources: listing.resources,
            total: listing.total,
            match_kind: MatchResourcesResponseMatchKind::Lexical,
        });
    }

    let hits = match chunks_like(search, limit, entity_types, vectors, embedding).await {
        Ok(hits) => hits,
        Err(Unlike::Absent(absent)) => return Err(Unsearched::Index(absent)),
        Err(Unlike::Failed(reason)) => {
            xynolog_logging::warn(
                "A text search could not be answered by meaning, and is answered as finding nothing",
                json!({ "reason": reason }),
            );
            return Ok(Page::nothing());
        }
    };
    Ok(page_of(hits, limit, semantic_floor, graph, record).await)
}

/// Why the index answered no chunks.
enum Unlike {
    Absent(StoreError),
    Failed(String),
}

/// The index's chunks nearest a text, of resources of `entity_types` alone
/// where there are any.
async fn chunks_like(
    search: &str,
    limit: usize,
    entity_types: Vec<String>,
    vectors: &impl VectorReader,
    embedding: &impl EmbeddingProvider,
) -> Result<Vec<VectorSearchResult>, Unlike> {
    let vector = embedding
        .embed_query(search)
        .await
        .map_err(|failed| Unlike::Failed(failed.to_string()))?;
    let options = SearchOptions {
        limit: limit * CHUNKS_FOR_EACH_RESOURCE,
        // The floor is not the index's to apply: what is below it is counted in the line logged of each search, which
        // the floor is set by.
        score_threshold: None,
        filter: (!entity_types.is_empty()).then(|| SearchFilter {
            entity_types,
            ..SearchFilter::default()
        }),
    };
    vectors
        .search_resources(&vector, &options)
        .await
        .map_err(|failed| match failed {
            StoreError::CollectionAbsent(_) => Unlike::Absent(failed),
            _ => Unlike::Failed(failed.to_string()),
        })
}

/// The semantic page of the index's chunks: the resources at the floor or
/// above, best first. A hit whose resource cannot be read back is left out.
async fn page_of(
    hits: Vec<VectorSearchResult>,
    limit: usize,
    semantic_floor: f64,
    graph: &impl GraphReader,
    record: &impl Record,
) -> Page {
    let chunks = hits.len();
    let folded = merge_by_resource(hits);
    let found = folded.len();
    let top = folded.first().map(|hit| hit.score);
    let bottom = folded.last().map(|hit| hit.score);
    let kept: Vec<VectorSearchResult> = folded
        .into_iter()
        .filter(|hit| hit.score >= semantic_floor)
        .collect();
    let total = kept.len();
    xynolog_logging::debug(
        "Semantic score distribution of a text search",
        json!({
            "chunkHits": chunks,
            "resources": found,
            "aboveFloor": total,
            "belowFloor": found - total,
            "topScore": top,
            "bottomScore": bottom,
            "floor": semantic_floor,
        }),
    );
    let mut resources = Vec::new();
    let mut lagged = 0;
    for hit in kept.into_iter().take(limit) {
        let resource = match resource_with_view_grace(graph, record, &hit.resource_id).await {
            Graced::Graph(resource) => resource,
            Graced::Record(resource) => {
                lagged += 1;
                resource
            }
            Graced::Neither => continue,
        };
        resources.push(with_content(resource, hit.text));
    }
    if lagged > 0 {
        xynolog_logging::info(
            "[graph lag] text search hits hydrated from view",
            json!({ "count": lagged }),
        );
    }
    Page {
        resources,
        total,
        match_kind: MatchResourcesResponseMatchKind::Semantic,
    }
}

/// Each resource with a preview of its text as its `content`, in the order
/// given. The resources are read together, and one whose read fails does not
/// cost the others theirs.
pub async fn with_previews(
    resources: Vec<ResourceDescriptor>,
    content: &impl ContentReads,
) -> Vec<ResourceDescriptor> {
    join_all(resources.into_iter().map(async |resource| {
        let preview = preview_of(&resource, content).await;
        with_content(resource, preview)
    }))
    .await
}

/// The reply to a text search: its page, with the offset and the limit the
/// search was made with, and its principals named.
///
/// A resource of a lexical page is given a preview. One of a semantic page
/// keeps the passage that matched.
pub async fn answer(
    request: &MatchResourcesRequest,
    sources: &Sources<
        '_,
        impl GraphReader,
        impl Record,
        impl VectorReader,
        impl EmbeddingProvider,
        impl Profiles,
    >,
    content: &impl ContentReads,
    semantic_floor: f64,
) -> Result<MatchResourcesResult, Unsearched> {
    let page = search_resources(
        request,
        sources.graph,
        sources.record,
        sources.vectors,
        sources.embedding,
        semantic_floor,
    )
    .await?;
    let resources = match page.match_kind {
        MatchResourcesResponseMatchKind::Lexical => with_previews(page.resources, content).await,
        MatchResourcesResponseMatchKind::Semantic => page.resources,
    };
    let reply = MatchResourcesResult {
        response: MatchResourcesResponse {
            resources,
            total: page.total as u64,
            offset: offset_of(request),
            limit: u64::from(limit_of(request)),
            match_kind: page.match_kind,
        },
    };
    named(reply, sources.profiles)
        .await
        .map_err(Unsearched::Reply)
}
