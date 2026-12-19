//! An annotation's summary: what a model says of a passage where it stands.

use xynolog::annotations::entity_types;
use xynolog::types::{
    ContextualSummaryResponse, ContextualSummaryResponseContext,
    ContextualSummaryResponseRelevantFields, GatherSummaryRequest,
};
use xynolog_inference::client::InferenceClient;
use xynolog_service::content::ContentReads;

use crate::gathering::{Ungathered, refuse_on_another_resource};
use crate::prompts::{AnnotationSummary, NEAR};
use crate::reads::{AnchoredText, Record};
use crate::replies::ask_for_text;
use crate::resource_text::text_of;
use crate::window::annotation_context;

/// The summary of the annotation a `gather:summary-requested` names, with
/// the passage it is of. Nothing here is gone without: what is not there,
/// and what fails, each fail the request.
pub async fn summarize(
    request: &GatherSummaryRequest,
    record: &impl Record,
    content: &impl ContentReads,
    anchored: &impl AnchoredText,
    model: &impl InferenceClient,
) -> Result<ContextualSummaryResponse, Ungathered> {
    let resource_id = &request.resource_id;
    let Some(held) = record.described(resource_id).await? else {
        return Err(Ungathered::Absent(format!(
            "Resource {resource_id} not found in view storage"
        )));
    };
    let Some(annotation) = record
        .annotation(resource_id, &request.annotation_id)
        .await?
    else {
        return Err(Ungathered::Absent("Annotation not found".to_owned()));
    };
    refuse_on_another_resource(&annotation, resource_id)?;

    let resource = held.resource;
    let Some(text) = text_of(&resource, content, anchored).await? else {
        return Err(Ungathered::Absent(
            "Resource content not found: no text for this media (not decoded, and no derived text yet)"
                .to_owned(),
        ));
    };
    let around = annotation_context(&annotation, &text, NEAR as u64, NEAR as u64)?;
    let types: Vec<String> = entity_types(&annotation)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let asking = AnnotationSummary {
        resource: &resource.name,
        before: &around.before,
        selected: &around.selected,
        after: &around.after,
        entity_types: &types,
    };
    let summary = ask_for_text(model, &asking.prompt()).await?;

    Ok(ContextualSummaryResponse {
        summary,
        relevant_fields: ContextualSummaryResponseRelevantFields {
            resource_id: resource.id,
            resource_name: resource.name,
            entity_types: types,
        },
        context: ContextualSummaryResponseContext {
            before: Some(around.before),
            after: Some(around.after),
            ..ContextualSummaryResponseContext::new(around.selected)
        },
    })
}
