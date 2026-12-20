//! Gathering around an annotation: the context a reference search and a
//! generation are given for one annotation
//! (protocol/contract/LIBRARIAN.md § Gathering around an annotation). The
//! reads are made in the order of its rules.

use serde_json::json;
use xynolog::annotations::{body_source, entity_types, target_source};
use xynolog::knowledge_graph_views::derive_views;
use xynolog::resources::resource_entity_types;
use xynolog::types::{
    Annotation, GatherAnnotationRequest, GatheredContext, GatheredContextFocus,
    GatheredContextFocusAnnotation, GatheredContextFocusAnnotationSelected,
    GatheredContextFocusAnnotationTargetContext, GatheredContextMetadata,
    GatheredContextSemanticContext, KnowledgeGraphViews, ResourceDescriptor, ResourceId,
    SemanticMatch,
};
use xynolog_graph::store::GraphReader;
use xynolog_inference::client::InferenceClient;
use xynolog_service::content::ContentReads;
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::store::{SearchFilter, SearchOptions, StoreError, VectorReader};

use crate::bounds::most_items;
use crate::cut::first;
use crate::gathering::{
    LIKE_ENOUGH, Sources, Ungathered, metadata_of, refuse_on_another_resource, similar_of,
};
use crate::grace::described_if_readable;
use crate::knowledge_graph::{LEAST_DEPTH, build_knowledge_graph};
use crate::prompts::{Relationship, ResourceSummary};
use crate::reads::{AnchoredText, Degraded, Projection, Record, WeaveWaits};
use crate::replies::ask_for_text;
use crate::resource_text::{has_stored_bytes, text_of};
use crate::window::{refuse_window_out_of_bounds, selection_of};

/// How much text is taken on each side of the selection, where the request
/// does not state it.
pub(crate) const WINDOW: u16 = 1000;

/// The most annotations asked of the index.
pub(crate) const SIMILAR: usize = 10;

/// The start of a linked resource's text, `most` code points of it, with a
/// model's summary of the whole. A model that fails leaves the text.
async fn target_context(
    annotation: &Annotation,
    linked: &ResourceDescriptor,
    text: &str,
    most: usize,
    model: &impl InferenceClient,
    degraded: &impl Degraded,
) -> GatheredContextFocusAnnotationTargetContext {
    let summarizing = ResourceSummary {
        name: &linked.name,
        content: text,
        entity_types: resource_entity_types(linked),
    };
    let summary = match ask_for_text(model, &summarizing.prompt()).await {
        Ok(summary) => Some(summary),
        Err(failure) => {
            degraded.note(Projection::Summary);
            xynolog_logging::warn(
                "Gather degraded: no summary of the linked resource, the model failed",
                json!({
                    "resourceId": target_source(&annotation.target),
                    "annotationId": annotation.id,
                    "linkedResourceId": linked.id,
                    "error": failure.to_string(),
                }),
            );
            None
        }
    };
    GatheredContextFocusAnnotationTargetContext {
        summary,
        ..GatheredContextFocusAnnotationTargetContext::new(first(text, most))
    }
}

/// A model's sentence on how a passage relates to what is around it. `None`
/// where the model fails or says nothing.
async fn relationship(
    annotation: &Annotation,
    passage: &str,
    types: &[String],
    resource_id: &ResourceId,
    lists: &KnowledgeGraphViews,
    model: &impl InferenceClient,
    degraded: &impl Degraded,
) -> Option<String> {
    let connected: Vec<&str> = lists
        .connections
        .iter()
        .map(|connection| connection.resource_name.as_str())
        .collect();
    let cited_by: Vec<&str> = lists
        .cited_by
        .iter()
        .map(|citer| citer.resource_name.as_str())
        .collect();
    let relating = Relationship {
        passage,
        connected: &connected,
        cited_by: &cited_by,
        sibling_entity_types: &lists.sibling_entity_types,
        entity_types: types,
    };
    match ask_for_text(model, &relating.prompt()).await {
        Ok(sentence) => Some(sentence).filter(|sentence| !sentence.is_empty()),
        Err(failure) => {
            degraded.note(Projection::Relationship);
            xynolog_logging::warn(
                "Gather degraded: no relationship sentence, the model failed",
                json!({
                    "resourceId": resource_id,
                    "annotationId": annotation.id,
                    "error": failure.to_string(),
                }),
            );
            None
        }
    }
}

/// The annotations on other resources whose quoted text is like a passage:
/// none where the embedding or the index fails, which is counted. An index
/// with no such collection is one nobody has started, and fails the gather.
async fn similar_to(
    annotation: &Annotation,
    passage: &str,
    resource_id: &ResourceId,
    record: &impl Record,
    vectors: &impl VectorReader,
    embedding: &impl EmbeddingProvider,
    degraded: &impl Degraded,
) -> Result<Vec<SemanticMatch>, Ungathered> {
    let asking = SearchOptions {
        limit: SIMILAR,
        score_threshold: Some(LIKE_ENOUGH),
        filter: Some(SearchFilter {
            exclude_resource_id: Some(resource_id.clone()),
            ..SearchFilter::default()
        }),
    };
    let failure = match embedding.embed_query(passage).await {
        Ok(vector) => match vectors.search_annotations(&vector, &asking).await {
            Ok(found) => return Ok(similar_of(found, record).await),
            Err(absent @ StoreError::CollectionAbsent(_)) => {
                return Err(Ungathered::Index(absent));
            }
            Err(failed) => failed.to_string(),
        },
        Err(failed) => failed.to_string(),
    };
    degraded.note(Projection::Vectors);
    xynolog_logging::warn(
        "Gather degraded: no similar annotations, the search of the vector index failed",
        json!({"resourceId": resource_id, "annotationId": annotation.id, "error": failure}),
    );
    Ok(Vec::new())
}

/// The context gathered around the annotation a `gather:requested` names.
///
/// What it only adds to, a linked resource's summary, the relationship
/// sentence and what is like the selection, is left out where its model or
/// its index fails, and counted. Anything else that is not there or cannot
/// be read fails the gather.
pub async fn gather(
    request: &GatherAnnotationRequest,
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
    embedding: &impl EmbeddingProvider,
) -> Result<GatheredContext, Ungathered> {
    let options = request.options.as_ref();
    let include_source = options
        .and_then(|options| options.include_source_context)
        .unwrap_or(true);
    let include_target = options
        .and_then(|options| options.include_target_context)
        .unwrap_or(true);
    let window = options
        .and_then(|options| options.context_window)
        .unwrap_or(WINDOW);
    refuse_window_out_of_bounds(window.into())?;

    let resource_id = &request.resource_id;
    let Some(held) = sources.record.described(resource_id).await? else {
        return Err(Ungathered::Absent("Source resource not found".to_owned()));
    };
    let Some(annotation) = sources
        .record
        .annotation(resource_id, &request.annotation_id)
        .await?
    else {
        return Err(Ungathered::Absent(
            "Annotation not found in view".to_owned(),
        ));
    };
    refuse_on_another_resource(&annotation, resource_id)?;
    let source = held.resource;

    let linked = match body_source(annotation.body.as_ref()) {
        Some(linked) => described_if_readable(sources.record, linked)
            .await
            .map(|held| held.resource),
        None => None,
    };

    let mut selection = None;
    if include_source {
        if !has_stored_bytes(&source) {
            return Err(Ungathered::Absent(
                "Source content not found: no storageUri".to_owned(),
            ));
        }
        match text_of(&source, sources.content, sources.anchored).await? {
            Some(text) => selection = selection_of(&annotation, &text, window.into())?,
            None => xynolog_logging::warn(
                "Source context skipped: this resource has no text, or none yet",
                json!({"resourceId": resource_id}),
            ),
        }
    }

    let mut target = None;
    if include_target && let Some(linked) = &linked {
        let text = text_of(linked, sources.content, sources.anchored).await?;
        // A text with nothing in it is no context, and nothing a model can summarize.
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            let most = usize::from(window) * 2;
            let context = target_context(
                &annotation,
                linked,
                &text,
                most,
                sources.model,
                sources.degraded,
            );
            target = Some(context.await);
        }
    }

    let graph = build_knowledge_graph(
        resource_id,
        LEAST_DEPTH,
        sources.graph,
        sources.record,
        sources.weave,
        sources.degraded,
    )
    .await?;
    let lists = derive_views(&graph, resource_id, Some(&annotation.id))?;
    let counted = sources
        .graph
        .get_entity_type_stats()
        .await
        .map_err(Ungathered::GraphUnread)?;
    let types: Vec<String> = entity_types(&annotation)
        .into_iter()
        .map(str::to_owned)
        .collect();
    // The prompt names every type the annotation has, and the context as many as its schema allows.
    let most = most_items::<GatheredContext>("metadata.entityTypes");
    let stated: Vec<String> = types.iter().take(most).cloned().collect();
    let frequencies = counted
        .into_iter()
        .filter(|counted| stated.contains(&counted.entity_type))
        .map(|counted| (counted.entity_type, counted.count))
        .collect();

    let mut sentence = None;
    let mut similar = Vec::new();
    if let Some(selection) = &selection {
        let passage = selection.selected.as_str();
        sentence = relationship(
            &annotation,
            passage,
            &types,
            resource_id,
            &lists,
            sources.model,
            sources.degraded,
        )
        .await;
        if !passage.is_empty() {
            similar = similar_to(
                &annotation,
                passage,
                resource_id,
                sources.record,
                sources.vectors,
                embedding,
                sources.degraded,
            )
            .await?;
        }
    }

    let metadata = GatheredContextMetadata {
        entity_types: Some(stated),
        entity_type_frequencies: Some(frequencies),
        ..metadata_of(&source)
    };
    let focus = GatheredContextFocusAnnotation {
        selected: selection.map(|cut| GatheredContextFocusAnnotationSelected {
            before: Some(cut.before),
            after: Some(cut.after),
            ..GatheredContextFocusAnnotationSelected::new(cut.selected)
        }),
        target_resource: linked,
        target_context: target,
        ..GatheredContextFocusAnnotation::new(annotation, source)
    };
    Ok(GatheredContext {
        semantic_context: (!similar.is_empty())
            .then(|| GatheredContextSemanticContext::new(similar)),
        inferred_relationship_summary: sentence,
        ..GatheredContext::new(GatheredContextFocus::Annotation(focus), graph, metadata)
    })
}
