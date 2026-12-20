//! Gathering around a resource: the context a generation is given for one
//! resource as a whole (protocol/contract/LIBRARIAN.md § Gathering around a
//! resource). The reads are made in the order of its rules.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::json;
use xynolog::media_types::{TextSource, text_source_of};
use xynolog::resources::{primary_representation, resource_entity_types};
use xynolog::types::{
    GatherResourceRequest, GatheredContext, GatheredContextFocus, GatheredContextFocusResource,
    GatheredContextFocusResourceContent, GatheredContextSemanticContext, KnowledgeGraph,
    KnowledgeGraphNodesItem, ResourceDescriptor, ResourceId, SmeltSettledOutcome,
};
use xynolog_graph::store::GraphReader;
use xynolog_inference::client::InferenceClient;
use xynolog_service::content::ContentReads;
use xynolog_vectors::store::{
    SearchFilter, SearchOptions, StoreError, VectorReader, VectorSearchResult,
};

use crate::gathering::{LIKE_ENOUGH, Sources, Ungathered, metadata_of, similar_of};
use crate::grace::described_if_readable;
use crate::knowledge_graph::{build_knowledge_graph, refuse_depth_out_of_bounds};
use crate::prompts::{ReferenceSuggestions, ResourceSummary};
use crate::reads::{
    AnchoredText, Degraded, Projection, Record, SmeltWaits, Unsignalled, WeaveWaits,
};
use crate::replies::{
    SUGGESTION_ELEMENT, Unanswered, ask_for_elements, ask_for_text, read_suggestions,
};
use crate::resource_text::text_of;

/// The related resources: the first `most` of a graph's resource nodes but
/// for the resource itself, nearest first, that the record holds and can be
/// read of.
async fn related_to(
    resource_id: &ResourceId,
    graph: &KnowledgeGraph,
    most: usize,
    record: &impl Record,
) -> Vec<ResourceDescriptor> {
    let peers = graph.nodes.iter().filter_map(|node| match node {
        KnowledgeGraphNodesItem::GraphResourceNode(node) if node.id != *resource_id => {
            Some(&node.id)
        }
        _ => None,
    });
    let mut related = Vec::new();
    for peer in peers.take(most) {
        if let Some(held) = described_if_readable(record, peer).await {
            related.push(held.resource);
        }
    }
    related
}

/// A model's summary of a resource's text, and what it suggests to look at
/// next, where it suggests anything.
async fn summarized(
    resource: &ResourceDescriptor,
    text: &str,
    model: &impl InferenceClient,
) -> Result<(String, Option<Vec<String>>), Unanswered> {
    let types = resource_entity_types(resource);
    let summarizing = ResourceSummary {
        name: &resource.name,
        content: text,
        entity_types: types,
    };
    let summary = ask_for_text(model, &summarizing.prompt())
        .await
        .map_err(Unanswered::Inference)?;
    let suggesting = ReferenceSuggestions {
        title: &resource.name,
        entity_type: types.first().map(String::as_str),
        stub: None,
    };
    let elements = ask_for_elements(model, &suggesting.prompt(), &SUGGESTION_ELEMENT).await?;
    Ok((summary, read_suggestions(&elements)))
}

/// The checksum of a resource's bytes, where the Smelter indexes them: its
/// description states one, and a media type that has text, and does not say
/// that it is archived.
fn indexed_checksum(resource: &ResourceDescriptor) -> Option<&str> {
    if resource.archived == Some(true) {
        return None;
    }
    let primary = primary_representation(resource)?;
    let has_text = match text_source_of(&primary.media_type) {
        TextSource::Decode | TextSource::PdfTextLayer => true,
        TextSource::None => false,
    };
    primary
        .checksum
        .as_deref()
        .filter(|checksum| has_text && !checksum.is_empty())
}

/// Why nothing is stated to be like a resource, where that is not the
/// index's answer.
enum Unfound {
    Index(StoreError),
    Wait(Unsignalled),
}

impl From<StoreError> for Unfound {
    fn from(failed: StoreError) -> Self {
        Unfound::Index(failed)
    }
}

/// What the index finds like a resource by the resource's own vectors. Where
/// it finds nothing, and neither holds the resource's bytes nor remembers
/// that they were skipped, the Smelter's decision of exactly those bytes is
/// waited for, and the index asked again where they are indexed.
async fn alike(
    resource: &ResourceDescriptor,
    asking: &SearchOptions,
    vectors: &impl VectorReader,
    smelt: &impl SmeltWaits,
    settle_within: Duration,
) -> Result<Vec<VectorSearchResult>, Unfound> {
    let found = vectors.search_by_resource(&resource.id, asking).await?;
    let Some(checksum) = indexed_checksum(resource).filter(|_| found.is_empty()) else {
        return Ok(found);
    };
    let decided = match vectors.get_resource_stamp(&resource.id).await? {
        Some(stamp) => stamp.content_checksum.as_deref() == Some(checksum),
        None => vectors
            .get_declined(&resource.id)
            .await?
            .is_some_and(|skipped| skipped.content_checksum == checksum),
    };
    if decided {
        return Ok(found);
    }
    match smelt
        .when_settled(&resource.id, checksum, settle_within)
        .await
        .map_err(Unfound::Wait)?
    {
        Some(SmeltSettledOutcome::Indexed) => {
            Ok(vectors.search_by_resource(&resource.id, asking).await?)
        }
        Some(SmeltSettledOutcome::Skipped) | None => Ok(found),
    }
}

/// The same, where a gather goes without what an index that fails, or does
/// not settle in time, would have found: it is counted. An index with no
/// such collection, and a wait that fails in any other way, fail the gather.
async fn alike_if_answered(
    resource: &ResourceDescriptor,
    asking: &SearchOptions,
    vectors: &impl VectorReader,
    smelt: &impl SmeltWaits,
    degraded: &impl Degraded,
    settle_within: Duration,
) -> Result<Vec<VectorSearchResult>, Ungathered> {
    let (message, error) = match alike(resource, asking, vectors, smelt, settle_within).await {
        Ok(found) => return Ok(found),
        Err(Unfound::Index(absent @ StoreError::CollectionAbsent(_))) => {
            return Err(Ungathered::Index(absent));
        }
        Err(Unfound::Wait(Unsignalled::Failed(said))) => return Err(Ungathered::Wait(said)),
        Err(Unfound::Index(failed)) => (
            "Gather degraded: no similar passages, the vector index failed",
            failed.to_string(),
        ),
        Err(Unfound::Wait(ran_out @ Unsignalled::TimedOut)) => (
            "Gather degraded: no similar passages, the vector index did not settle within the bound",
            ran_out.to_string(),
        ),
    };
    degraded.note(Projection::Vectors);
    xynolog_logging::warn(
        message,
        json!({
            "resourceId": resource.id,
            "contentChecksum": indexed_checksum(resource),
            "settleSeconds": settle_within.as_secs_f64(),
            "error": error,
        }),
    );
    Ok(Vec::new())
}

/// The context gathered around the resource a `gather:resource-requested`
/// names. `settle_within` is how long it waits for the index, at most.
///
/// What it only adds to, the summary with the suggestions and what is like
/// the resource, is left out where its model or its index fails, and
/// counted. Anything else that is not there or cannot be read fails the
/// gather.
pub async fn gather(
    request: &GatherResourceRequest,
    sources: &Sources<
        '_,
        impl Record,
        impl ContentReads,
        impl AnchoredText,
        impl GraphReader,
        impl WeaveWaits,
        impl VectorReader,
        impl InferenceClient,
        impl Degraded,
    >,
    smelt: &impl SmeltWaits,
    settle_within: Duration,
) -> Result<GatheredContext, Ungathered> {
    let resource_id = &request.resource_id;
    let options = &request.options;
    let depth = options.depth.into();
    refuse_depth_out_of_bounds(depth)?;
    let Some(held) = sources.record.described(resource_id).await? else {
        return Err(Ungathered::Absent("Resource not found".to_owned()));
    };
    let main = held.resource;
    // A text with nothing in it is no content, and nothing a model can summarize.
    let text = if options.include_content || options.include_summary {
        text_of(&main, sources.content, sources.anchored)
            .await?
            .filter(|text| !text.is_empty())
    } else {
        None
    };

    let graph = build_knowledge_graph(
        resource_id,
        depth,
        sources.graph,
        sources.record,
        sources.weave,
        sources.degraded,
    )
    .await?;

    let most = usize::from(options.max_resources);
    let related = related_to(resource_id, &graph, most.saturating_sub(1), sources.record).await;
    let mut related_texts = BTreeMap::new();
    if options.include_content {
        for resource in related {
            let text = text_of(&resource, sources.content, sources.anchored).await?;
            if let Some(text) = text.filter(|text| !text.is_empty()) {
                related_texts.insert(resource.id.to_string(), text);
            }
        }
    }

    let (mut summary, mut suggestions) = (None, None);
    if let Some(text) = text.as_ref().filter(|_| options.include_summary) {
        match summarized(&main, text, sources.model).await {
            Ok((said, suggested)) => {
                summary = Some(said).filter(|said| !said.is_empty());
                suggestions = suggested;
            }
            Err(failure) => {
                sources.degraded.note(Projection::Suggestions);
                xynolog_logging::warn(
                    "Gather degraded: no summary and no suggestions, the model failed",
                    json!({"resourceId": resource_id, "error": failure.to_string()}),
                );
            }
        }
    }

    let excluded = options
        .exclude_entity_types
        .clone()
        .filter(|excluded| !excluded.is_empty());
    let asking = SearchOptions {
        limit: most,
        score_threshold: Some(LIKE_ENOUGH),
        filter: excluded.clone().map(|excluded| SearchFilter {
            exclude_entity_types: excluded,
            ..SearchFilter::default()
        }),
    };
    let found = alike_if_answered(
        &main,
        &asking,
        sources.vectors,
        smelt,
        sources.degraded,
        settle_within,
    )
    .await?;
    let similar = similar_of(found, sources.record).await;

    let metadata = metadata_of(&main);
    let focus = GatheredContextFocusResource {
        summary,
        suggested_references: suggestions,
        content: options
            .include_content
            .then_some(GatheredContextFocusResourceContent {
                main: text,
                related: Some(related_texts),
            }),
        ..GatheredContextFocusResource::new(main)
    };
    Ok(GatheredContext {
        semantic_context: (!similar.is_empty()).then(|| GatheredContextSemanticContext {
            excluded_entity_types: excluded,
            ..GatheredContextSemanticContext::new(similar)
        }),
        ..GatheredContext::new(GatheredContextFocus::Resource(focus), graph, metadata)
    })
}
