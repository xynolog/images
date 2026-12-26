//! The commands the Archivist records: each checks what it is told, appends
//! what it stands for, and answers what its reply carries.

use std::collections::HashSet;

use crate::archivist::{
    Archivist, CloneToken, Refusal, display, event, event_payload, locked, read_as, recorded, text,
};
use crate::conversations::made_as;
use crate::representations::is_held;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use xynolog::Held;
use xynolog::channels::{
    BindUpdateBody, Channel, Empty, FrameAddEntityType, FrameAddTagSchema, FrameEntityTypeAdded,
    FrameTagSchemaAdded, JobAssign, JobAssigned, JobCancelled, JobComplete, JobCompleted,
    JobConclude, JobFailed, JobStart, JobStarted, MarkAdded, MarkArchive, MarkArchived,
    MarkBodyUpdated, MarkCommit, MarkCreateRequest, MarkDelete, MarkEntityTagAdded,
    MarkEntityTagRemoved, MarkRemoved, MarkUnarchive, MarkUnarchived, MarkUpdateBody,
    MarkUpdateEntityTypes, PrincipalProfile, PrincipalProfiled, Response, YieldCloneCreate,
    YieldClonePersist, YieldCloneResourceRequested, YieldCloneTokenRequested, YieldCloned,
    YieldCreate, YieldCreated, YieldUpdate, YieldUpdated,
};
use xynolog::media_types::{AnchoringModel, capabilities_of};
use xynolog::roles::XYNOLOG_WORKER_ROLE;
use xynolog::service_texts::{
    archivist_messages_refusals_annotation_with_provenance,
    archivist_messages_refusals_clone_content_not_found,
    archivist_messages_refusals_clone_source_not_found, archivist_messages_refusals_content_fixed,
    archivist_messages_refusals_entity_type_not_registered,
    archivist_messages_refusals_invalid_token, archivist_messages_refusals_not_annotatable,
    archivist_messages_refusals_not_the_holder, archivist_messages_refusals_sourceless_create,
    archivist_messages_refusals_storage_uri_taken, archivist_messages_refusals_token_expired,
    archivist_messages_refusals_token_source_not_found, archivist_messages_refusals_unassigned_job,
    archivist_messages_refusals_uncited_worker, archivist_messages_refusals_update_not_the_display,
};
use xynolog::types::{
    Annotation, AnnotationContext, AnnotationId, AnnotationTargetValue, AnnotationType,
    BindBodyUpdated, CloneResourceWithTokenResponse, CreateAnnotationRequest, FrameAddOk,
    FrameAddOkResponse, GetResourceByTokenResponse, Instrument, JobCancelledPayload, JobConclusion,
    JobFailedPayload, JobId, MarkCommitOk, MarkCommitOkResponse, MarkCreateOk,
    MarkCreateOkResponse, MarkDeleteOk, MarkDeleteOkResponse, OneOrMoreAgents,
    ResourceClonedPayload, ResourceCreatedPayload, ResourceCreatedPayloadGeneratedFrom, ResourceId,
    ResourceUpdatedPayload, UserId, YieldCloneCreated, YieldClonePersistOk, YieldCreateOk,
    YieldUpdateOk, YieldedResource,
};
use xynolog_archivist_record::agents::{Attribution, attribution};
use xynolog_archivist_record::{Object, ids, log};

/// Who sent a command: the DID the gateway stamped it with.
pub fn sender<'a>(channel: &str, command: &'a Object) -> Result<&'a str, Refusal> {
    text(command, "_userId")
        .ok_or_else(|| Refusal::from(format!("{channel} missing _userId (gateway injection)")))
}

fn holds_worker_role(command: &Object) -> bool {
    command
        .get("_roles")
        .and_then(Value::as_array)
        .is_some_and(|roles| roles.iter().any(|role| role == XYNOLOG_WORKER_ROLE))
}

fn required<'a>(channel: &str, command: &'a Object, key: &str) -> Result<&'a str, Refusal> {
    text(command, key).ok_or_else(|| Refusal::from(format!("{channel} missing {key}")))
}

/// The member `key` of what was sent on `channel`, read as the type Protocol
/// states it is, or none where it is absent or null.
fn member<T: Held + DeserializeOwned>(
    channel: &str,
    sent: &Object,
    key: &str,
) -> Result<Option<T>, Refusal> {
    sent.get(key)
        .filter(|value| !value.is_null())
        .map(|value| {
            xynolog::read_as(value.clone())
                .map_err(|fault| Refusal::from(format!("{channel} {key} is refused: {fault}")))
        })
        .transpose()
}

/// The member `key` of what was sent on `channel`, which Protocol requires.
fn member_required<T: Held + DeserializeOwned>(
    channel: &str,
    sent: &Object,
    key: &str,
) -> Result<T, Refusal> {
    member(channel, sent, key)?.ok_or_else(|| Refusal::from(format!("{channel} missing {key}")))
}

/// What the sender of `command` says they did it with, when they say. It is
/// their own word, and each event the command appends has it.
fn instrument_of(channel: &str, command: &Object) -> Result<Option<Vec<Instrument>>, Refusal> {
    member(channel, command, "instrument")
}

/// Copy a field a command may leave out.
fn carry(into: &mut Object, key: &str, from: Option<&Value>) {
    if let Some(value) = from.filter(|v| !v.is_null()) {
        into.insert(key.into(), value.clone());
    }
}

/// Whether `event` is the assignment of the job `job_id`. A job is assigned
/// again for each attempt.
fn assigns(event: &Object, job_id: &str) -> bool {
    event.get("type") == Some(&json!(JobAssigned::NAME)) && event["payload"]["jobId"] == job_id
}

/// Who a job was done for, read from `events`, the record of the resource
/// written on: either it holds the job's assignment, whose holder must be the
/// writer, or the job made it, and the writer is the one who made it.
fn requester_of(
    events: &[Object],
    channel: &str,
    resource_id: &str,
    job_id: &str,
    writer: &str,
) -> Result<String, Refusal> {
    if let Some(assigned) = events.iter().find(|event| assigns(event, job_id)) {
        // These two alone are read: a job of an earlier release has a type that none has now.
        let named = |member: &str| {
            assigned["payload"][member]
                .as_str()
                .and_then(|did| UserId::new(did).ok())
                .ok_or_else(|| {
                    format!(
                        "refused: the job:assigned of {job_id} on {resource_id} names no {member}"
                    )
                })
        };
        let holder = named("holder")?;
        if holder.as_str() != writer {
            return Err(archivist_messages_refusals_not_the_holder(
                channel,
                job_id,
                holder.as_str(),
                writer,
            )
            .into());
        }
        return Ok(named("requester")?.to_string());
    }
    let made = events.first().filter(|e| {
        e.get("type") == Some(&json!(YieldCreated::NAME)) && e["payload"]["jobId"] == job_id
    });
    let Some(made) = made else {
        return Err(
            archivist_messages_refusals_unassigned_job(channel, job_id, resource_id).into(),
        );
    };
    let Some(maker) = made["userId"].as_str() else {
        return Err(format!("refused: the yield:created of {resource_id} names no sender").into());
    };
    if maker != writer {
        return Err(
            archivist_messages_refusals_not_the_holder(channel, job_id, maker, writer).into(),
        );
    }
    made["payload"]["creator"]["@id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| {
            format!("refused: the yield:created of {resource_id} names no creator").into()
        })
}

/// The ids of the annotations somebody removed while the job `job_id` ran, by
/// `events`, the record of the resource it writes on: since the job was first
/// assigned there, or at any time where it made the resource, whose record
/// holds no assignment of it. A removal of what the resource does not hold
/// removes nothing.
fn removed_during(events: &[Object], job_id: &str) -> HashSet<String> {
    let begun = events
        .iter()
        .position(|event| assigns(event, job_id))
        .unwrap_or_default();
    let mut held = HashSet::new();
    let mut removed = HashSet::new();
    for (at, event) in events.iter().enumerate() {
        let payload = event.get("payload").unwrap_or(&Value::Null);
        match event.get("type").and_then(Value::as_str) {
            Some(MarkAdded::NAME) => {
                held.extend(payload["annotation"]["id"].as_str());
            }
            Some(MarkRemoved::NAME) => {
                if let Some(id) = payload["annotationId"].as_str()
                    && held.remove(id)
                    && at >= begun
                {
                    removed.insert(id.to_owned());
                }
            }
            _ => {}
        }
    }
    removed
}

/// What a `yield:create` must pass before anything is recorded for it, and
/// who the resource it records is for.
struct Creating<'a> {
    user: &'a str,
    uri: &'a str,
    job_id: Option<&'a str>,
    source_resource: Option<&'a str>,
    source_annotation: Option<&'a str>,
    derived: Attribution,
}

fn creating<'a>(archivist: &Archivist, command: &'a Object) -> Result<Creating<'a>, Refusal> {
    const CHANNEL: &str = YieldCreate::NAME;
    let user = sender(CHANNEL, command)?;
    let job_id = text(command, "jobId");
    if holds_worker_role(command) && job_id.is_none() {
        return Err(archivist_messages_refusals_uncited_worker(CHANNEL).into());
    }
    let source = command.get("generatedFrom").and_then(Value::as_object);
    let source_resource = source.and_then(|s| text(s, "resourceId"));
    let source_annotation = source.and_then(|s| text(s, "annotationId"));
    let requester = match job_id {
        Some(job_id) => {
            let Some(source_resource) = source_resource else {
                return Err(archivist_messages_refusals_sourceless_create().into());
            };
            let events = archivist.events(source_resource)?;
            requester_of(&events, CHANNEL, source_resource, job_id, user)?
        }
        None => user.to_owned(),
    };
    let derived = attribution(&requester, user);
    let uri = required(CHANNEL, command, "storageUri")?;
    archivist.content.resolve_sent(uri)?;
    Ok(Creating {
        user,
        uri,
        job_id,
        source_resource,
        source_annotation,
        derived,
    })
}

/// What `yield:created` records of `command`, whose content's checksum is
/// `checksum`.
fn created(
    command: &Object,
    creating: Creating,
    checksum: &str,
) -> Result<ResourceCreatedPayload, Refusal> {
    const CHANNEL: &str = YieldCreate::NAME;
    let Creating {
        uri,
        job_id,
        source_resource,
        source_annotation,
        derived,
        ..
    } = creating;
    let generated_from = match source_resource {
        Some(resource) => Some(ResourceCreatedPayloadGeneratedFrom {
            resource_id: ResourceId::new(resource)?,
            annotation_id: source_annotation.map(AnnotationId::new).transpose()?,
        }),
        None => None,
    };
    Ok(ResourceCreatedPayload {
        name: member_required(CHANNEL, command, "name")?,
        format: member_required(CHANNEL, command, "format")?,
        content_checksum: checksum.to_owned(),
        content_byte_size: member(CHANNEL, command, "byteSize")?,
        entity_types: Some(member(CHANNEL, command, "entityTypes")?.unwrap_or_default()),
        storage_uri: Some(uri.to_owned()),
        language: text(command, "language").map(str::to_owned),
        is_draft: Some(member(CHANNEL, command, "isDraft")?.unwrap_or(false)),
        job_id: job_id.map(JobId::new).transpose()?,
        generated_from,
        generation_prompt: member(CHANNEL, command, "generationPrompt")?,
        originated_from: member(CHANNEL, command, "originatedFrom")?,
        made_as: None,
        generator: derived.generator,
        creator: derived.creator,
        was_attributed_to: OneOrMoreAgents::List(derived.was_attributed_to),
    })
}

/// Refuse an upload whose resource the record would refuse whatever its files
/// are: for its sender or the job it cites, or for its clone token.
pub fn refuse_unrecordable(
    archivist: &Archivist,
    command: &Object,
    is_clone: bool,
) -> Result<(), Refusal> {
    if is_clone {
        copying(archivist, command).map(drop)
    } else {
        creating(archivist, command).map(drop)
    }
}

/// Refuse a new resource the place `uri` names, when a resource holds it. The
/// caller holds the place, so that none is given it meanwhile.
fn refuse_if_held(archivist: &Archivist, uri: &str) -> Result<(), Refusal> {
    match is_held(archivist, uri)? {
        true => Err(archivist_messages_refusals_storage_uri_taken(uri).into()),
        false => Ok(()),
    }
}

/// `yield:create`: record, as `resource_id`, a resource whose content is in
/// the working tree.
pub async fn yield_create(
    archivist: &Archivist,
    command: &Object,
    resource_id: &str,
) -> Result<YieldCreateOk, Refusal> {
    let resource = ResourceId::new(resource_id)?;
    let instrument = instrument_of(YieldCreate::NAME, command)?;
    let creating = creating(archivist, command)?;
    refuse_if_held(archivist, creating.uri)?;
    let checksum = archivist
        .content
        .register(creating.uri, text(command, "contentChecksum"))
        .await?;
    let (user, source_resource, source_annotation) = (
        creating.user,
        creating.source_resource,
        creating.source_annotation,
    );
    let payload = created(command, creating, &checksum)?;
    archivist.append(vec![recorded::<YieldCreated>(
        Some(resource_id),
        user,
        instrument.as_deref(),
        &payload,
    )])?;

    // The new resource is linked from the annotation it was generated for.
    if let Some((resource, annotation)) = source_resource.zip(source_annotation) {
        let mut link = Object::new();
        link.insert("annotationId".into(), json!(annotation));
        link.insert(
            "operations".into(),
            json!([{ "op": "add", "item": { "type": "SpecificResource", "source": resource_id, "purpose": "linking" } }]),
        );
        if let Err(refusal) = archivist.append(vec![event(
            MarkBodyUpdated::NAME,
            Some(resource),
            user,
            instrument.as_deref(),
            link,
        )]) {
            xynolog_logging::warn(
                "A generated resource was not linked from its annotation",
                json!({ "component": "archivist", "resourceId": resource_id, "annotationId": annotation, "error": refusal.message }),
            );
        }
    }
    Ok(YieldCreateOk {
        response: YieldedResource {
            resource_id: resource,
        },
    })
}

/// What `yield:cloned` records of `command`, a copy of `parent` whose
/// content's checksum is `checksum`.
fn cloned(
    channel: &str,
    command: &Object,
    parent: &str,
    types: Vec<String>,
    checksum: &str,
) -> Result<ResourceClonedPayload, Refusal> {
    let user = sender(channel, command)?;
    let derived = attribution(user, user);
    Ok(ResourceClonedPayload {
        name: member_required(channel, command, "name")?,
        format: member_required(channel, command, "format")?,
        content_checksum: checksum.to_owned(),
        content_byte_size: member(channel, command, "byteSize")?,
        storage_uri: Some(required(channel, command, "storageUri")?.to_owned()),
        parent_resource_id: ResourceId::new(parent)?,
        entity_types: Some(types),
        language: text(command, "language").map(str::to_owned),
        generator: derived.generator,
        creator: derived.creator,
        was_attributed_to: OneOrMoreAgents::List(derived.was_attributed_to),
    })
}

/// Record, as `resource_id`, a copy of `parent` whose content is at the
/// command's URI.
async fn clone_persist_as(
    archivist: &Archivist,
    channel: &str,
    command: &Object,
    parent: &str,
    types: Vec<String>,
    resource_id: &str,
) -> Result<(), Refusal> {
    let user = sender(channel, command)?;
    let instrument = instrument_of(channel, command)?;
    let uri = required(channel, command, "storageUri")?;
    archivist.content.resolve_sent(uri)?;
    refuse_if_held(archivist, uri)?;
    let checksum = archivist
        .content
        .register(uri, text(command, "contentChecksum"))
        .await?;
    let payload = cloned(channel, command, parent, types, &checksum)?;
    archivist.append(vec![recorded::<YieldCloned>(
        Some(resource_id),
        user,
        instrument.as_deref(),
        &payload,
    )])?;
    Ok(())
}

/// `yield:clone-persist`.
pub async fn yield_clone_persist(
    archivist: &Archivist,
    command: &Object,
) -> Result<YieldClonePersistOk, Refusal> {
    const CHANNEL: &str = YieldClonePersist::NAME;
    let parent = required(CHANNEL, command, "parentResourceId")?.to_owned();
    let resource_id = ResourceId::new(ids::mint())?;
    clone_persist_as(
        archivist,
        CHANNEL,
        command,
        &parent,
        member(CHANNEL, command, "entityTypes")?.unwrap_or_default(),
        &resource_id,
    )
    .await?;
    Ok(YieldClonePersistOk {
        response: YieldedResource { resource_id },
    })
}

/// `yield:update`: record new content for a resource.
pub async fn yield_update(
    archivist: &Archivist,
    command: &Object,
) -> Result<YieldUpdateOk, Refusal> {
    const CHANNEL: &str = YieldUpdate::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = ResourceId::new(required(CHANNEL, command, "resourceId")?)?;
    let uri = required(CHANNEL, command, "storageUri")?;
    let view = archivist.held_view(&resource_id)?;
    if let Some(made_as) = view.as_ref().map(made_as).transpose()?.flatten() {
        return Err(
            archivist_messages_refusals_content_fixed(&resource_id, made_as.as_str()).into(),
        );
    }
    let place = archivist.content.resolve_sent(uri)?;
    let shown = view
        .as_ref()
        .and_then(display)
        .and_then(|display| text(display, "storageUri"))
        .and_then(|shown| archivist.content.resolve(shown).ok());
    if shown.as_ref() != Some(&place) {
        return Err(archivist_messages_refusals_update_not_the_display(uri).into());
    }
    let checksum = archivist
        .content
        .register(uri, text(command, "contentChecksum"))
        .await?;
    let payload = ResourceUpdatedPayload {
        content_checksum: checksum,
        content_byte_size: member(CHANNEL, command, "byteSize")?,
    };
    archivist.append(vec![recorded::<YieldUpdated>(
        Some(&resource_id),
        user,
        instrument.as_deref(),
        &payload,
    )])?;
    Ok(YieldUpdateOk {
        response: YieldedResource { resource_id },
    })
}

/// The members of an annotation that the knowledge base sets, in the order one
/// that is sent with any of them is asked for each.
const SET_BY_THE_KNOWLEDGE_BASE: [&str; 4] =
    ["creator", "generator", "wasAttributedTo", "instrument"];

/// The event that adds one annotation as sent, attributed to `requester` and
/// the sender, who says they made it with `instrument`: that is the event's to
/// say, and the view shows it on the annotation.
fn annotation_added(
    channel: &str,
    resource_id: &str,
    user: &str,
    requester: &str,
    annotation: &Object,
    instrument: Option<&[Instrument]>,
) -> Result<Object, Refusal> {
    let id = annotation
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if let Some(member) = SET_BY_THE_KNOWLEDGE_BASE
        .into_iter()
        .find(|member| annotation.contains_key(*member))
    {
        return Err(
            archivist_messages_refusals_annotation_with_provenance(channel, member, id).into(),
        );
    }
    let derived = attribution(requester, user);
    let mut annotation = annotation.clone();
    annotation.insert("creator".into(), json!(derived.creator));
    annotation.insert("generator".into(), json!(derived.generator));
    annotation.insert("wasAttributedTo".into(), json!(derived.was_attributed_to));
    let mut payload = Object::new();
    payload.insert("annotation".into(), Value::Object(annotation));
    Ok(event(
        MarkAdded::NAME,
        Some(resource_id),
        user,
        instrument,
        payload,
    ))
}

/// `mark:create-request`: assemble an annotation from its parts and record it.
pub async fn mark_create_request(
    archivist: &Archivist,
    command: &Object,
) -> Result<MarkCreateOk, Refusal> {
    const CHANNEL: &str = MarkCreateRequest::NAME;
    let Some(user) = text(command, "_userId") else {
        return Err("_userId is required (injected by bus gateway)".into());
    };
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = ids::safe(required(CHANNEL, command, "resourceId")?)?;

    let view = archivist.held_view(resource_id)?;
    let Some(media_type) = view
        .as_ref()
        .and_then(display)
        .and_then(|r| r.get("mediaType"))
        .and_then(Value::as_str)
    else {
        return Err(Refusal::resource_not_found());
    };
    let annotatable =
        capabilities_of(media_type).is_some_and(|caps| caps.anchoring != AnchoringModel::None);
    if !annotatable {
        return Err(archivist_messages_refusals_not_annotatable(media_type).into());
    }
    let request: CreateAnnotationRequest = member_required(CHANNEL, command, "request")?;

    let annotation_id = AnnotationId::new(ids::mint())?;
    let now = log::now();
    let annotation = Annotation {
        context: AnnotationContext::HttpWwwW3OrgNsAnnoJsonld,
        r#type: AnnotationType::Annotation,
        id: annotation_id.clone(),
        motivation: request.motivation,
        target: AnnotationTargetValue::AnnotationTarget(request.target),
        body: request.body,
        creator: None,
        created: now.clone(),
        modified: Some(now),
        generator: None,
        was_attributed_to: None,
        instrument: None,
    };
    let Value::Object(annotation) =
        serde_json::to_value(&annotation).expect("an annotation serializes")
    else {
        unreachable!("an annotation is an object")
    };
    archivist.append(vec![annotation_added(
        CHANNEL,
        resource_id,
        user,
        user,
        &annotation,
        instrument.as_deref(),
    )?])?;
    Ok(MarkCreateOk {
        response: MarkCreateOkResponse { annotation_id },
    })
}

/// `mark:commit`: record a batch, each annotation once. One the resource holds
/// is passed over, and so is one somebody removed while the cited job ran: a
/// worker sends a batch again when it hears nothing of it, and a retry may make
/// the same annotations, and neither brings back what was deleted meanwhile.
pub async fn mark_commit(archivist: &Archivist, command: &Object) -> Result<MarkCommitOk, Refusal> {
    const CHANNEL: &str = MarkCommit::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    let annotations: Vec<&Object> = command
        .get("annotations")
        .and_then(Value::as_array)
        .map(|sent| sent.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default();
    let annotation_ids: Vec<AnnotationId> = annotations
        .iter()
        .filter_map(|a| a.get("id"))
        .map(|id| read_as(id.clone(), "an annotation's id"))
        .collect::<Result<_, _>>()?;
    let job_id = text(command, "jobId");
    if holds_worker_role(command) && job_id.is_none() {
        return Err(archivist_messages_refusals_uncited_worker(CHANNEL).into());
    }
    let (view, requester, mut passed_over) = match job_id {
        Some(job_id) => {
            // Read together: between two reads, somebody could remove an annotation unseen.
            let (view, events) = archivist.held_to_append(resource_id)?;
            let requester = requester_of(&events, CHANNEL, resource_id, job_id, user)?;
            (view, requester, removed_during(&events, job_id))
        }
        None => (
            archivist.held_view(resource_id)?,
            user.to_owned(),
            HashSet::new(),
        ),
    };
    let held = view
        .as_ref()
        .and_then(|view| view["annotations"]["annotations"].as_array());
    passed_over.extend(
        held.into_iter()
            .flatten()
            .filter_map(|annotation| annotation["id"].as_str().map(str::to_owned)),
    );
    let mut added = Vec::new();
    let all_added = annotations.iter().try_for_each(|annotation| {
        if let Some(id) = text(annotation, "id")
            && passed_over.insert(id.to_owned())
        {
            added.push(annotation_added(
                CHANNEL,
                resource_id,
                user,
                &requester,
                annotation,
                instrument.as_deref(),
            )?);
        }
        Ok::<_, Refusal>(())
    });
    // The annotations before one that is refused are recorded all the same.
    archivist.append(added)?;
    all_added?;
    Ok(MarkCommitOk {
        response: MarkCommitOkResponse {
            persisted: annotations.len() as u64,
            annotation_ids,
        },
    })
}

/// `mark:delete`.
pub async fn mark_delete(archivist: &Archivist, command: &Object) -> Result<MarkDeleteOk, Refusal> {
    const CHANNEL: &str = MarkDelete::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    let annotation_id = AnnotationId::new(required(CHANNEL, command, "annotationId")?)?;
    let mut payload = Object::new();
    carry(&mut payload, "annotationId", command.get("annotationId"));
    archivist.append(vec![event(
        MarkRemoved::NAME,
        Some(resource_id),
        user,
        instrument.as_deref(),
        payload,
    )])?;
    Ok(MarkDeleteOk {
        response: MarkDeleteOkResponse { annotation_id },
    })
}

/// Record the body operations of a command on `channel`, whose sender says
/// they did it with `instrument`.
fn update_body(
    archivist: &Archivist,
    channel: &str,
    command: &Object,
    instrument: Option<&[Instrument]>,
) -> Result<(), Refusal> {
    let Some(user) = text(command, "_userId") else {
        return Err("_userId is required (injected by bus gateway)".into());
    };
    let resource_id = required(channel, command, "resourceId")?;
    let mut payload = Object::new();
    carry(&mut payload, "annotationId", command.get("annotationId"));
    carry(&mut payload, "operations", command.get("operations"));
    archivist.append(vec![event(
        MarkBodyUpdated::NAME,
        Some(resource_id),
        user,
        instrument,
        payload,
    )])?;
    Ok(())
}

/// `mark:update-body`, which takes no instrument.
pub async fn mark_update_body(archivist: &Archivist, command: &Object) -> Result<(), Refusal> {
    update_body(archivist, MarkUpdateBody::NAME, command, None)
}

/// `bind:update-body`.
pub async fn bind_update_body(
    archivist: &Archivist,
    command: &Object,
) -> Result<BindBodyUpdated, Refusal> {
    const CHANNEL: &str = BindUpdateBody::NAME;
    let instrument = instrument_of(CHANNEL, command)?;
    update_body(archivist, CHANNEL, command, instrument.as_deref())?;
    Ok(BindBodyUpdated {})
}

/// Record an addition to the vocabulary, and answer whether it changed it.
fn added_to_the_vocabulary(archivist: &Archivist, event: Object) -> Result<FrameAddOk, Refusal> {
    let changed = archivist.append_unless_repeated(event)?;
    Ok(FrameAddOk {
        response: FrameAddOkResponse { changed },
    })
}

/// `frame:add-entity-type`.
pub async fn frame_add_entity_type(
    archivist: &Archivist,
    command: &Object,
) -> Result<FrameAddOk, Refusal> {
    const CHANNEL: &str = FrameAddEntityType::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let mut payload = Object::new();
    carry(&mut payload, "entityType", command.get("tag"));
    let added = event(
        FrameEntityTypeAdded::NAME,
        None,
        user,
        instrument.as_deref(),
        payload,
    );
    added_to_the_vocabulary(archivist, added)
}

/// `frame:add-tag-schema`.
pub async fn frame_add_tag_schema(
    archivist: &Archivist,
    command: &Object,
) -> Result<FrameAddOk, Refusal> {
    const CHANNEL: &str = FrameAddTagSchema::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let mut payload = Object::new();
    carry(&mut payload, "schema", command.get("schema"));
    let added = event(
        FrameTagSchemaAdded::NAME,
        None,
        user,
        instrument.as_deref(),
        payload,
    );
    added_to_the_vocabulary(archivist, added)
}

/// `mark:archive`: the resource's files stay where they are.
pub async fn mark_archive(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    const CHANNEL: &str = MarkArchive::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    archivist.append(vec![event(
        MarkArchived::NAME,
        Some(resource_id),
        user,
        instrument.as_deref(),
        Object::new(),
    )])?;
    Ok(Empty {})
}

/// `mark:unarchive`.
pub async fn mark_unarchive(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    const CHANNEL: &str = MarkUnarchive::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    archivist.append(vec![event(
        MarkUnarchived::NAME,
        Some(resource_id),
        user,
        instrument.as_deref(),
        Object::new(),
    )])?;
    Ok(Empty {})
}

/// `mark:update-entity-types`: add and remove what the two lists differ by.
pub async fn mark_update_entity_types(
    archivist: &Archivist,
    command: &Object,
) -> Result<Empty, Refusal> {
    const CHANNEL: &str = MarkUpdateEntityTypes::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    let list = |key: &str| -> Vec<Value> {
        command
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let (current, updated) = (list("currentEntityTypes"), list("updatedEntityTypes"));
    let added: Vec<&Value> = updated.iter().filter(|t| !current.contains(t)).collect();
    let removed: Vec<&Value> = current.iter().filter(|t| !updated.contains(t)).collect();
    if !added.is_empty() {
        let known = tokio::task::block_in_place(|| archivist.record().projections.entity_types())?;
        let unknown: Vec<&str> = added
            .iter()
            .filter(|t| !known.contains(t))
            .filter_map(|t| t.as_str())
            .collect();
        if !unknown.is_empty() {
            return Err(archivist_messages_refusals_entity_type_not_registered(
                &unknown.join(", "),
            )
            .into());
        }
    }
    let tagged = |kind: &str, entity_type: &Value| {
        let mut payload = Object::new();
        payload.insert("entityType".into(), entity_type.clone());
        event(
            kind,
            Some(resource_id),
            user,
            instrument.as_deref(),
            payload,
        )
    };
    let added = added.iter().map(|t| tagged(MarkEntityTagAdded::NAME, t));
    let removed = removed
        .iter()
        .map(|t| tagged(MarkEntityTagRemoved::NAME, t));
    archivist.append(added.chain(removed).collect())?;
    Ok(Empty {})
}

/// `principal:profile`: record what its sender is called, unless it is the
/// name last recorded of them. The gateway publishes it for a principal, by
/// the name their token carries. From one who is no principal, the knowledge
/// base itself among them, it is refused.
pub async fn principal_profile(archivist: &Archivist, command: &Object) -> Result<(), Refusal> {
    let user = sender(PrincipalProfile::NAME, command)?;
    let mut payload = Object::new();
    carry(&mut payload, "name", command.get("name"));
    archivist.append_unless_repeated(event(PrincipalProfiled::NAME, None, user, None, payload))?;
    Ok(())
}

/// The verb a resource's stream records for a job: the `jobType` of the
/// first `job:assigned` or `job:started` that names it. None for a job the
/// stream records neither of.
fn recorded_verb(
    archivist: &Archivist,
    resource_id: &str,
    job_id: &Value,
) -> Result<Option<Value>, Refusal> {
    Ok(archivist
        .events(resource_id)?
        .into_iter()
        .find(|event| {
            matches!(
                event.get("type").and_then(Value::as_str),
                Some(JobAssigned::NAME | JobStarted::NAME)
            ) && event["payload"].get("jobId") == Some(job_id)
        })
        .and_then(|event| event["payload"].get("jobType").cloned()))
}

/// `job:start`, `job:assign`, `job:complete`, `job:fail`: the lifecycle of a
/// job, recorded in the stream of the resource it runs on. A completion is
/// its verb's: one that states another verb than the stream records for the
/// job is not that job's completion, and is not recorded. A completion of a
/// job the stream records nothing of is recorded, since nothing here says
/// which verb's it is. What a worker did its part with is recorded as it says;
/// the dispatcher, whose `job:assign` is, does none of the work.
pub async fn job(archivist: &Archivist, channel: &str, command: &Object) -> Result<(), Refusal> {
    let user = sender(channel, command)?;
    let resource_id = required(channel, command, "resourceId")?;
    if channel == JobComplete::NAME
        && let Some(job_id) = command.get("jobId")
        && let Some(recorded) = recorded_verb(archivist, resource_id, job_id)?
        && command.get("jobType") != Some(&recorded)
    {
        xynolog_logging::warn(
            "job:complete of another verb than the job's",
            json!({
                "component": "stower",
                "jobId": job_id,
                "jobType": recorded,
                "completedAs": command.get("jobType"),
            }),
        );
        return Ok(());
    }
    let (kind, takes_instrument, fields): (&str, bool, &[&str]) = match channel {
        JobStart::NAME => (
            JobStarted::NAME,
            true,
            &["jobId", "jobType", "annotationId"],
        ),
        JobAssign::NAME => (
            JobAssigned::NAME,
            false,
            &["jobId", "jobType", "resourceId", "holder", "requester"],
        ),
        JobComplete::NAME => (
            JobCompleted::NAME,
            true,
            &["jobId", "jobType", "annotationId", "result", "attempt"],
        ),
        _ => (
            JobFailed::NAME,
            true,
            &[
                "jobId",
                "jobType",
                "annotationId",
                "error",
                "attempt",
                "failureClass",
                "willRetry",
            ],
        ),
    };
    let instrument = if takes_instrument {
        instrument_of(channel, command)?
    } else {
        None
    };
    let mut payload = Object::new();
    for field in fields {
        carry(&mut payload, field, command.get(*field));
    }
    archivist.append(vec![event(
        kind,
        Some(resource_id),
        user,
        instrument.as_deref(),
        payload,
    )])?;
    Ok(())
}

/// What `user`'s `conclusion` of a job is recorded as, in the stream of the
/// resource the job ran on: a cancellation as `job:cancelled`, by whoever it
/// says asked for one, and the end of an attempt whose worker went silent as
/// `job:failed`.
fn concluded(user: &str, conclusion: JobConclusion) -> Object {
    match conclusion {
        JobConclusion::CancelledJobConclusion(job) => recorded::<JobCancelled>(
            Some(&job.resource_id),
            user,
            None,
            &JobCancelledPayload {
                cancelled_by: job.cancelled_by,
                ..JobCancelledPayload::new(job.job_id, job.job_type, job.requester)
            },
        ),
        JobConclusion::FailedJobConclusion(job) => recorded::<JobFailed>(
            Some(&job.resource_id),
            user,
            None,
            &JobFailedPayload {
                attempt: Some(job.attempt),
                failure_class: Some(job.failure_class),
                will_retry: Some(job.will_retry),
                ..JobFailedPayload::new(job.job_id, job.job_type, job.error)
            },
        ),
    }
}

/// `job:conclude`: record an end the dispatcher gave a job itself, which no
/// worker's `job:complete` or `job:fail` says.
pub async fn job_conclude(archivist: &Archivist, command: &Object) -> Result<(), Refusal> {
    const CHANNEL: &str = JobConclude::NAME;
    let user = sender(CHANNEL, command)?;
    let conclusion = xynolog::read_as(Value::Object(command.clone()))
        .map_err(|fault| Refusal::from(format!("{CHANNEL} is refused: {fault}")))?;
    archivist.append(vec![concluded(user, conclusion)])?;
    Ok(())
}

// ── Clone tokens ──────────────────────────────────────────────────────────

/// How long a clone token lets its holder copy.
const TOKEN_LIFETIME: jiff::SignedDuration = jiff::SignedDuration::from_mins(15);

fn instant(at: jiff::Timestamp) -> String {
    format!("{at:.3}")
}

/// The resource a token names and when it expires. An expired token is
/// forgotten as it is refused.
fn token_of(archivist: &Archivist, token: &str) -> Result<(String, String), Refusal> {
    let mut tokens = locked(&archivist.tokens);
    let Some(held) = tokens.get(token) else {
        return Err(archivist_messages_refusals_invalid_token().into());
    };
    if jiff::Timestamp::now() > held.expires_at {
        tokens.remove(token);
        return Err(archivist_messages_refusals_token_expired().into());
    }
    Ok((held.resource_id.clone(), instant(held.expires_at)))
}

/// `yield:clone-token-requested`.
pub async fn clone_token(
    archivist: &Archivist,
    command: &Object,
) -> Result<Response<CloneResourceWithTokenResponse>, Refusal> {
    let resource_id = required(YieldCloneTokenRequested::NAME, command, "resourceId")?;
    let Some(view) = archivist.held_view(resource_id)? else {
        return Err(archivist_messages_refusals_clone_source_not_found().into());
    };
    let uri = display(&view)
        .and_then(|r| r.get("storageUri"))
        .and_then(Value::as_str);
    let there = match uri {
        Some(uri) => archivist.content.exists(uri).await.unwrap_or(false),
        None => false,
    };
    if !there {
        return Err(archivist_messages_refusals_clone_content_not_found().into());
    }
    let random: [u8; 16] = *uuid::Uuid::new_v4().as_bytes();
    let token = format!(
        "clone_{}",
        random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let expires_at = jiff::Timestamp::now() + TOKEN_LIFETIME;
    locked(&archivist.tokens).insert(
        token.clone(),
        CloneToken {
            resource_id: resource_id.to_owned(),
            expires_at,
        },
    );
    Ok(Response {
        response: CloneResourceWithTokenResponse {
            token,
            expires_at: instant(expires_at),
            resource: read_as(view["resource"].clone(), "a resource")?,
        },
    })
}

/// `yield:clone-resource-requested`: the token stays valid.
pub async fn clone_resource(
    archivist: &Archivist,
    command: &Object,
) -> Result<Response<GetResourceByTokenResponse>, Refusal> {
    let token = required(YieldCloneResourceRequested::NAME, command, "token")?;
    let (resource_id, expires_at) = token_of(archivist, token)?;
    let Some(view) = archivist.held_view(&resource_id)? else {
        return Err(archivist_messages_refusals_token_source_not_found().into());
    };
    Ok(Response {
        response: GetResourceByTokenResponse {
            source_resource: read_as(view["resource"].clone(), "a resource")?,
            expires_at,
        },
    })
}

/// What a copy made by `yield:clone-create` is recorded from: its command,
/// less any language.
fn clone_persisting(command: &Object) -> Object {
    let mut persist = command.clone();
    persist.remove("language");
    persist
}

/// What a `yield:clone-create` must pass before anything is recorded for it: who
/// sends it and what with, its token, and the resource the token names with its
/// view.
struct Copying<'a> {
    user: &'a str,
    instrument: Option<Vec<Instrument>>,
    token: &'a str,
    source_id: String,
    source: Object,
}

fn copying<'a>(archivist: &Archivist, command: &'a Object) -> Result<Copying<'a>, Refusal> {
    const CHANNEL: &str = YieldCloneCreate::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let token = required(CHANNEL, command, "token")?;
    let (source_id, _) = token_of(archivist, token)?;
    let Some(source) = archivist.held_view(&source_id)? else {
        return Err(archivist_messages_refusals_token_source_not_found().into());
    };
    Ok(Copying {
        user,
        instrument,
        token,
        source_id,
        source,
    })
}

/// `yield:clone-create`: spend a token on a copy, recorded as `resource_id`.
pub async fn clone_create(
    archivist: &Archivist,
    command: &Object,
    resource_id: &str,
) -> Result<YieldCloneCreated, Refusal> {
    let resource = ResourceId::new(resource_id)?;
    let Copying {
        user,
        instrument,
        token,
        source_id,
        source,
    } = copying(archivist, command)?;
    let types = read_as(
        source["resource"]["entityTypes"].clone(),
        "a resource's entityTypes",
    )?;
    clone_persist_as(
        archivist,
        YieldCloneCreate::NAME,
        &clone_persisting(command),
        &source_id,
        types,
        resource_id,
    )
    .await?;
    let archive = command
        .get("archiveOriginal")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if archive && source["resource"]["archived"] != true {
        archivist.append(vec![event(
            MarkArchived::NAME,
            Some(&source_id),
            user,
            instrument.as_deref(),
            Object::new(),
        )])?;
    }
    locked(&archivist.tokens).remove(token);
    Ok(YieldCloneCreated {
        response: YieldedResource {
            resource_id: resource,
        },
    })
}

/// Whether `command`, an upload whose key names a resource already recorded,
/// is the upload that recorded it: whether it would record what `made`, the
/// event that made the resource, holds, and says it was made with the same
/// instrument. Two instruments are the same whatever order their settings are
/// in, and a number is its value: `0` is `0.0`. The content's checksum is the
/// command's `contentChecksum`. A clone token is spent once its copy is made,
/// so a copy sent again is held to the parent and entity types its copy was
/// recorded with, and its token is not compared.
pub fn repeats(
    archivist: &Archivist,
    command: &Object,
    is_clone: bool,
    made: &Object,
) -> Result<bool, Refusal> {
    let kind = if is_clone {
        YieldCloned::NAME
    } else {
        YieldCreated::NAME
    };
    if made.get("type") != Some(&json!(kind)) {
        return Ok(false);
    }
    let Some(recorded) = made.get("payload").and_then(Value::as_object) else {
        return Err(format!("the {kind} that made a resource holds no payload").into());
    };
    let checksum = required(kind, command, "contentChecksum")?;
    let would = if is_clone {
        let parent = required(kind, recorded, "parentResourceId")?;
        let Some(types) = recorded.get("entityTypes") else {
            return Err(format!("the {kind} that made a resource holds no entityTypes").into());
        };
        event_payload::<YieldCloned>(&cloned(
            YieldCloneCreate::NAME,
            &clone_persisting(command),
            parent,
            read_as(types.clone(), "a recorded entityTypes")?,
            checksum,
        )?)
    } else {
        event_payload::<YieldCreated>(&created(command, creating(archivist, command)?, checksum)?)
    };
    Ok(&would == recorded && instrument_of(kind, command)? == instrument_of(kind, made)?)
}

#[cfg(test)]
mod tests {
    use super::{
        Creating, SET_BY_THE_KNOWLEDGE_BASE, clone_create, clone_token, cloned, concluded, created,
        frame_add_entity_type, frame_add_tag_schema, job, mark_archive, mark_commit, mark_delete,
        mark_unarchive, principal_profile, removed_during, yield_clone_persist, yield_create,
        yield_update,
    };
    use crate::archivist::{Archivist, event_payload};
    use crate::bus;
    use crate::content::{Stored, checksum};
    use serde_json::{Value, json};
    use std::os::unix::fs::symlink;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
    use xynolog::bus::operation;
    use xynolog::channels::{
        Channel, ConversationCallTools, ConversationEndRun, ConversationReturnTool,
        ConversationStartRun, FrameAddEntityType, FrameEntityTypeAdded, FrameTagSchemaAdded,
        JobAssign, JobAssigned, MarkAdded, MarkArchived, MarkCommit, MarkDelete, MarkRemoved,
        MarkUnarchived, MarkUpdateEntityTypes, PrincipalProfiled, YieldAddTurn, YieldCloneCreate,
        YieldCloned, YieldCreate, YieldCreated, YieldUpdate,
    };
    use xynolog::protocol_data::bus_registry;
    use xynolog::service_tables::archivist_messages;
    use xynolog::service_texts::{
        archivist_layout_event_file_name, archivist_messages_refusals_annotation_with_provenance,
        archivist_messages_refusals_storage_uri_hidden,
        archivist_messages_refusals_storage_uri_taken,
    };
    use xynolog_archivist_record::agents::attribution;
    use xynolog_archivist_record::kb::Committed;
    use xynolog_archivist_record::log::Log;
    use xynolog_archivist_record::record::Record;
    use xynolog_archivist_record::traced::{self, Seen};
    use xynolog_archivist_record::{Object, ids};
    use xynolog_archivist_staging::{Bounds, staging_for};
    use xynolog_core::streams::StreamName;

    const PERSON: &str = "did:web:kb.example:users:alice%40kb.example";
    const SOFTWARE: &str = "did:web:kb.example:agents:xynolog-worker";

    fn object(value: Value) -> Object {
        let Value::Object(object) = value else {
            unreachable!("a command is an object")
        };
        object
    }

    /// What `yield:create` records, in full: an upload sent again repeats the
    /// one that was recorded only where all of it is the same.
    #[test]
    fn a_created_payload_holds_what_its_command_says_and_who_is_behind_it() {
        let command = object(json!({
            "_userId": SOFTWARE,
            "name": "Overview",
            "format": "text/markdown",
            "storageUri": "file://docs/overview.md",
            "byteSize": 12,
            "language": "en",
            "generatedFrom": { "resourceId": "res-1", "annotationId": "ann-1" },
            "generationPrompt": "Say it shorter",
        }));
        let creating = Creating {
            user: SOFTWARE,
            uri: "file://docs/overview.md",
            job_id: None,
            source_resource: Some("res-1"),
            source_annotation: Some("ann-1"),
            derived: attribution(SOFTWARE, SOFTWARE),
        };
        let payload = created(&command, creating, "ab12").expect("created");
        let worker = json!({ "@type": "Software", "@id": SOFTWARE });
        assert_eq!(
            Value::Object(event_payload::<YieldCreated>(&payload)),
            json!({
                "name": "Overview",
                "format": "text/markdown",
                "contentChecksum": "ab12",
                "contentByteSize": 12,
                "storageUri": "file://docs/overview.md",
                "entityTypes": [],
                "language": "en",
                "isDraft": false,
                "generatedFrom": { "resourceId": "res-1", "annotationId": "ann-1" },
                "generationPrompt": "Say it shorter",
                "generator": worker,
                "creator": worker,
                "wasAttributedTo": [worker],
            })
        );
    }

    #[test]
    fn a_cloned_payload_holds_what_its_command_says_and_who_is_behind_it() {
        let command = object(json!({
            "_userId": PERSON,
            "name": "Overview (copy)",
            "format": "text/markdown",
            "storageUri": "file://docs/overview-copy.md",
            "byteSize": 12,
        }));
        let payload = cloned(
            YieldCloneCreate::NAME,
            &command,
            "res-1",
            vec!["Person".to_owned()],
            "ab12",
        )
        .expect("cloned");
        let alice = json!({ "@type": "Person", "@id": PERSON });
        assert_eq!(
            Value::Object(event_payload::<YieldCloned>(&payload)),
            json!({
                "name": "Overview (copy)",
                "format": "text/markdown",
                "contentChecksum": "ab12",
                "contentByteSize": 12,
                "storageUri": "file://docs/overview-copy.md",
                "parentResourceId": "res-1",
                "entityTypes": ["Person"],
                "generator": alice,
                "creator": alice,
                "wasAttributedTo": [alice],
            })
        );
    }

    /// Where new content came from is recorded as it was said. A copy's is
    /// not said again: its parent's record says it.
    #[test]
    fn a_created_payload_says_where_its_content_came_from_and_a_cloned_one_does_not() {
        let origin = json!({ "address": "https://example.org/overview", "learned": "given" });
        let command = object(json!({
            "_userId": PERSON,
            "name": "Overview",
            "format": "text/markdown",
            "storageUri": "file://docs/overview.md",
            "byteSize": 12,
            "originatedFrom": origin,
        }));
        let creating = Creating {
            user: PERSON,
            uri: "file://docs/overview.md",
            job_id: None,
            source_resource: None,
            source_annotation: None,
            derived: attribution(PERSON, PERSON),
        };
        let payload = created(&command, creating, "ab12").expect("created");
        assert_eq!(
            event_payload::<YieldCreated>(&payload).get("originatedFrom"),
            Some(&origin)
        );
        let copy = cloned(YieldCloneCreate::NAME, &command, "res-1", vec![], "ab12");
        assert_eq!(
            event_payload::<YieldCloned>(&copy.expect("cloned")).get("originatedFrom"),
            None
        );
    }

    /// What the dispatcher says it concluded is recorded as an event of the
    /// resource the job ran on, with what the word states and nothing else.
    #[test]
    fn a_conclusion_is_recorded_as_the_cancellation_or_the_failure_it_is() {
        const DISPATCHER: &str = "did:web:kb.example:agents:xynolog-dispatcher";
        let recorded = |more: Value| {
            let mut conclusion = json!({
                "_userId": DISPATCHER,
                "jobId": "job-1",
                "jobType": "mark",
                "resourceId": "res-1",
                "requester": PERSON,
            });
            for (name, value) in more.as_object().expect("an object") {
                conclusion[name] = value.clone();
            }
            let conclusion = xynolog::read_as(conclusion).expect("a conclusion");
            Value::Object(concluded(DISPATCHER, conclusion))
        };
        let event = |kind: &str, payload: Value| json!({ "type": kind, "resourceId": "res-1", "userId": DISPATCHER, "version": 1, "payload": payload });
        assert_eq!(
            recorded(json!({ "outcome": "cancelled", "cancelledBy": PERSON })),
            event(
                "job:cancelled",
                json!({ "jobId": "job-1", "jobType": "mark", "requester": PERSON, "cancelledBy": PERSON })
            )
        );
        assert_eq!(
            recorded(json!({ "outcome": "cancelled" })),
            event(
                "job:cancelled",
                json!({ "jobId": "job-1", "jobType": "mark", "requester": PERSON })
            )
        );
        assert_eq!(
            recorded(json!({
                "outcome": "failed", "attempt": 2, "error": "its worker went silent",
                "failureClass": "transient", "willRetry": false,
            })),
            event(
                "job:failed",
                json!({
                    "jobId": "job-1", "jobType": "mark", "attempt": 2,
                    "error": "its worker went silent", "failureClass": "transient", "willRetry": false,
                })
            )
        );
    }

    /// A command that leaves out what Protocol requires of it is refused,
    /// never recorded without it.
    #[test]
    fn a_create_without_its_name_is_refused() {
        let command = object(json!({
            "_userId": PERSON,
            "format": "text/markdown",
            "storageUri": "file://docs/overview.md",
            "byteSize": 12,
        }));
        let creating = Creating {
            user: PERSON,
            uri: "file://docs/overview.md",
            job_id: None,
            source_resource: None,
            source_annotation: None,
            derived: attribution(PERSON, PERSON),
        };
        let refusal = created(&command, creating, "ab12").expect_err("refused");
        assert_eq!(refusal.message, "yield:create missing name");
    }

    /// What the knowledge base sets on an annotation, and the order one that
    /// arrives with any of it is asked for each, is what Protocol's row of that
    /// refusal says.
    #[test]
    fn what_the_knowledge_base_sets_on_an_annotation_is_what_protocol_names() {
        let refusals = archivist_messages().expect("the table reads").refusals;
        let row = refusals
            .iter()
            .find(|row| row.name == "annotation-with-provenance")
            .expect("the refusal's row");
        let (_, named) = row
            .situation
            .split_once("the first it has of ")
            .expect("the row lists the members");
        let (named, _) = named
            .split_once(", in that order")
            .expect("the row says that they are in order");
        let named: Vec<&str> = named
            .split(", ")
            .map(|member| member.trim_matches('`'))
            .collect();
        assert_eq!(named, SET_BY_THE_KNOWLEDGE_BASE);
    }

    const SHOWN: &str = "file://docs/page.md";
    const HIDDEN: &str = "file://.xynolog/config.yaml";
    const MADE: &str = "file://docs/summary.md";

    /// The Archivist of the knowledge base under `base`, and what it publishes.
    fn started(base: &Path) -> (Archivist, UnboundedReceiver<Object>) {
        let (root, state) = (base.join("kb"), base.join("state"));
        std::fs::create_dir_all(&state).expect("the directory is made");
        let config = serde_json::from_value(json!({
            "gatewayUrl": "http://gateway.test",
            "identity": { "issuer": "http://issuer.test" },
            "root": root,
            "stateHome": state,
            "anchoredTextDir": base.join("anchored-text"),
            "engines": { "jobs": {}, "actors": {} },
            "port": 1,
            "skipRebuild": false,
            "staging": { "flushMs": 1, "maxWaitMs": 1 },
            "logLevel": "error",
            "logFormat": "json",
        }))
        .expect("the document is an ArchivistConfig");
        let committed = Committed {
            name: "kb".to_owned(),
            domain: Some("kb.example".to_owned()),
            git_sync: false,
        };
        let bounds = Bounds {
            flush: Duration::ZERO,
            max_wait: Duration::ZERO,
        };
        let staging = staging_for(&root, false, bounds);
        let record = Record::new(&root, &state);
        let (facts, published) = unbounded_channel();
        let archivist = Archivist::new(config, root, committed, record, staging, facts, usize::MAX);
        (archivist, published)
    }

    /// One that holds a file at `SHOWN` and one at `HIDDEN`, where nothing was.
    async fn with_two_files(base: &Path) -> (Archivist, UnboundedReceiver<Object>) {
        let (archivist, published) = started(base);
        for uri in [SHOWN, HIDDEN] {
            store(&archivist, uri).await;
        }
        (archivist, published)
    }

    /// Store a file at `uri`, where nothing is.
    async fn store(archivist: &Archivist, uri: &str) {
        let bytes = b"what is there";
        let stored = archivist
            .content
            .store_new(uri, bytes, &checksum(bytes))
            .await;
        assert_eq!(stored, Ok(Stored::New));
    }

    /// A command of `PERSON`'s that names the file at `uri`, with the members `more` holds.
    fn naming(uri: &str, more: Value) -> Object {
        let mut command = object(json!({ "_userId": PERSON, "storageUri": uri }));
        command.extend(object(more));
        command
    }

    /// An annotation as a writer sends one.
    fn annotation(id: &str) -> Value {
        json!({
            "@context": "http://www.w3.org/ns/anno.jsonld",
            "type": "Annotation",
            "id": id,
            "motivation": "highlighting",
            "target": { "source": "res-1" },
            "created": "2026-01-01T00:00:00.000Z",
        })
    }

    /// An annotation that arrives with a member the knowledge base sets is
    /// refused by the first it has, and nothing of it is recorded.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_annotation_that_says_who_or_what_made_it_is_refused() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, published) = with_two_files(&base).await;
        for (at, first) in SET_BY_THE_KNOWLEDGE_BASE.into_iter().enumerate() {
            let mut sent = annotation("ann-1");
            for member in SET_BY_THE_KNOWLEDGE_BASE[at..].iter().rev() {
                sent[*member] = json!("whoever");
            }
            let command = object(json!({
                "_userId": PERSON,
                "resourceId": "res-1",
                "annotations": [sent],
            }));
            let refusal = mark_commit(&archivist, &command).await;
            assert_eq!(
                refusal.expect_err("a refusal").message,
                archivist_messages_refusals_annotation_with_provenance(
                    MarkCommit::NAME,
                    first,
                    "ann-1"
                )
            );
        }
        assert!(published.is_empty(), "something was recorded");
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// The facts queued to be published since they were last taken.
    fn facts(published: &mut UnboundedReceiver<Object>) -> Vec<Value> {
        std::iter::from_fn(|| published.try_recv().ok())
            .map(|fact| json!([fact["type"], fact.get("resourceId"), fact["payload"]]))
            .collect()
    }

    /// Of the same type sent twice, the second is answered that it changed
    /// nothing, and queues no fact. So is the same schema, and another under
    /// its id is a change.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_addition_the_vocabulary_holds_changes_nothing_and_is_not_published() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let tag = |tag: &str| object(json!({ "_userId": PERSON, "tag": tag }));
        for (sent, changed) in [("Person", true), ("Person", false), ("person", true)] {
            let answer = frame_add_entity_type(&archivist, &tag(sent)).await;
            assert_eq!(answer.expect("it is answered").response.changed, changed);
        }
        let schema = |name: &str| json!({ "id": "one", "name": name });
        for (name, changed) in [("A", true), ("A", false), ("B", true), ("A", true)] {
            let command = object(json!({ "_userId": SOFTWARE, "schema": schema(name) }));
            let answer = frame_add_tag_schema(&archivist, &command).await;
            assert_eq!(answer.expect("it is answered").response.changed, changed);
        }
        let added = |tag: &str| json!([FrameEntityTypeAdded::NAME, null, { "entityType": tag }]);
        let schema_added =
            |name: &str| json!([FrameTagSchemaAdded::NAME, null, { "schema": schema(name) }]);
        assert_eq!(
            facts(&mut published),
            [
                added("Person"),
                added("person"),
                schema_added("A"),
                schema_added("B"),
                schema_added("A"),
            ]
        );
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// Only a person or an agent has a name recorded, and only when it is not
    /// the one they have.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_name_is_recorded_when_it_is_new_and_a_principals() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let called = |who: &str, name: &str| object(json!({ "_userId": who, "name": name }));
        for (who, name) in [
            (PERSON, "Alice"),
            (PERSON, "Alice"),
            (SOFTWARE, "Alice"),
            (PERSON, "Alice A."),
            (PERSON, "Alice"),
        ] {
            let recorded = principal_profile(&archivist, &called(who, name)).await;
            assert!(recorded.is_ok(), "{who} is a principal");
        }
        for nobody in ["did:web:kb.example", "alice"] {
            let recorded = principal_profile(&archivist, &called(nobody, "Alice")).await;
            assert!(recorded.is_err(), "{nobody} is no principal");
        }
        let named = |name: &str| json!([PrincipalProfiled::NAME, null, { "name": name }]);
        assert_eq!(
            facts(&mut published),
            [
                named("Alice"),
                named("Alice"),
                named("Alice A."),
                named("Alice")
            ]
        );
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// What a worker makes for a person is the person's, made by the worker. So
    /// is what the job then writes on the resource it made: that resource's
    /// record says who it was for. A `generator` that a command holds is no
    /// member of it.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_job_makes_is_attributed_to_who_asked_for_it_and_who_did_it() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let alice = json!({ "@type": "Person", "@id": PERSON });
        let worker = json!({ "@type": "Software", "@id": SOFTWARE });
        let behind =
            |made: &Value| json!([made["creator"], made["generator"], made["wasAttributedTo"]]);
        let by_alice = json!([alice, alice, [alice]]);
        let by_the_worker_for_alice = json!([alice, worker, [alice, worker]]);

        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");
        let event = published.try_recv().expect("the source's creation");
        assert_eq!(behind(&event["payload"]), by_alice);

        let assigned = json!({
            "_userId": "did:web:kb.example:agents:xynolog-dispatcher",
            "resourceId": source,
            "jobId": "job-1",
            "jobType": "yield",
            "holder": SOFTWARE,
            "requester": PERSON,
        });
        let assigned = job(&archivist, JobAssign::NAME, &object(assigned)).await;
        assert!(assigned.is_ok(), "{assigned:?}");
        published.try_recv().expect("the job's assignment");

        store(&archivist, MADE).await;
        let made = ids::mint();
        let command = json!({
            "_userId": SOFTWARE,
            "storageUri": MADE,
            "name": "Summary",
            "format": "text/markdown",
            "jobId": "job-1",
            "generatedFrom": { "resourceId": source },
            "generator": { "@type": "Software", "@id": "did:web:kb.example:agents:another" },
        });
        let created = yield_create(&archivist, &object(command), &made).await;
        assert!(created.is_ok(), "{created:?}");
        let event = published.try_recv().expect("the made resource's creation");
        assert_eq!(behind(&event["payload"]), by_the_worker_for_alice);

        for (written_on, id) in [(&source, "ann-1"), (&made, "ann-2")] {
            let command = json!({
                "_userId": SOFTWARE,
                "resourceId": written_on,
                "jobId": "job-1",
                "annotations": [annotation(id)],
            });
            let written = mark_commit(&archivist, &object(command)).await;
            assert!(written.is_ok(), "{id}: {written:?}");
            let event = published.try_recv().expect("the annotation");
            let annotation = &event["payload"]["annotation"];
            assert_eq!(behind(annotation), by_the_worker_for_alice, "{id}");
        }
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// Assign `job_id`, a mark job of `SOFTWARE`'s that `PERSON` asked for, on `resource_id`.
    async fn assign(archivist: &Archivist, resource_id: &str, job_id: &str) {
        let command = json!({
            "_userId": "did:web:kb.example:agents:xynolog-dispatcher",
            "resourceId": resource_id,
            "jobId": job_id,
            "jobType": "mark",
            "holder": SOFTWARE,
            "requester": PERSON,
        });
        done(archivist, JobAssign::NAME, &object(command)).await;
    }

    /// A worker that hears nothing of a batch sends it again, and a retry is
    /// assigned the job again and may make the same annotations. Neither
    /// brings back what somebody deleted meanwhile. A job assigned later does.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_deleted_while_a_job_runs_stays_deleted() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");

        let commit = async |on: &str, job_id: Option<&str>| {
            let mut command = object(json!({
                "_userId": SOFTWARE,
                "resourceId": on,
                "annotations": [annotation("ann-1"), annotation("ann-2")],
            }));
            command.extend(job_id.map(|job_id| ("jobId".to_owned(), json!(job_id))));
            let written = mark_commit(&archivist, &command).await;
            assert_eq!(written.expect("it is answered").response.persisted, 2);
        };
        let delete = async |on: &str| {
            let deleting = json!({ "_userId": PERSON, "resourceId": on, "annotationId": "ann-1" });
            let deleted = mark_delete(&archivist, &object(deleting)).await;
            assert!(deleted.is_ok(), "{deleted:?}");
        };
        let mut added = || {
            let mut added = Vec::new();
            while let Ok(event) = published.try_recv() {
                if event["type"] == MarkAdded::NAME {
                    added.push(event["payload"]["annotation"]["id"].clone());
                }
            }
            added
        };

        let none = Vec::<Value>::new();
        assign(&archivist, &source, "job-1").await;
        commit(&source, Some("job-1")).await;
        assert_eq!(added(), ["ann-1", "ann-2"]);
        delete(&source).await;
        commit(&source, Some("job-1")).await;
        assert_eq!(added(), none, "the batch sent again");
        assign(&archivist, &source, "job-1").await;
        commit(&source, Some("job-1")).await;
        assert_eq!(added(), none, "the job's retry");
        assign(&archivist, &source, "job-2").await;
        commit(&source, Some("job-2")).await;
        assert_eq!(added(), ["ann-1"], "a later job");
        delete(&source).await;
        commit(&source, None).await;
        assert_eq!(added(), ["ann-1"], "a commit that cites no job");

        // On what the job made, whose record holds no assignment of it.
        store(&archivist, MADE).await;
        let made = ids::mint();
        let command = json!({
            "_userId": SOFTWARE,
            "storageUri": MADE,
            "name": "Summary",
            "format": "text/markdown",
            "jobId": "job-1",
            "generatedFrom": { "resourceId": source },
        });
        let created = yield_create(&archivist, &object(command), &made).await;
        assert!(created.is_ok(), "{created:?}");
        commit(&made, Some("job-1")).await;
        assert_eq!(added(), ["ann-1", "ann-2"]);
        delete(&made).await;
        commit(&made, Some("job-1")).await;
        assert_eq!(added(), none, "on what the job made");
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// The file is put back with part of a line after its last, as a write that
    /// failed leaves it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_batch_after_one_whose_log_could_not_be_read_is_on_a_line_of_its_own() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, _published) = with_two_files(&base).await;
        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");
        assign(&archivist, &source, "job-1").await;
        let batch = object(json!({
            "_userId": SOFTWARE,
            "resourceId": source,
            "jobId": "job-1",
            "annotations": [annotation("ann-1")],
        }));

        let stream = StreamName::Resource(source.parse().expect("an id"));
        let dir = archivist.record().log.stream_dir(&stream);
        let file = dir.join(archivist_layout_event_file_name(1));
        let whole = std::fs::read_to_string(&file).expect("its file is read");
        std::fs::remove_file(&file).expect("its file is taken away");
        std::fs::create_dir(&file).expect("a directory is in its place");
        assert!(mark_commit(&archivist, &batch).await.is_err());
        std::fs::remove_dir(&file).expect("the directory is taken away");
        let cut = &whole[..whole.len() / 2];
        std::fs::write(&file, format!("{whole}{cut}")).expect("its file is put back");

        done(&archivist, MarkCommit::NAME, &batch).await;
        let held = std::fs::read_to_string(&file).expect("its file is read");
        let lines: Vec<&str> = held.lines().collect();
        assert_eq!((lines.len(), lines[2]), (4, cut));
        let events = archivist.events(&source).expect("its events are read");
        assert_eq!(events.len(), 3);
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// The view is put back without the annotation, as a write of it that failed
    /// leaves it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_batch_sent_again_is_in_the_view_that_did_not_take_it_in() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");
        assign(&archivist, &source, "job-1").await;

        for (id, sent_by) in [
            ("ann-1", json!({ "_userId": SOFTWARE, "jobId": "job-1" })),
            ("ann-2", json!({ "_userId": PERSON })),
        ] {
            let mut batch =
                object(json!({ "resourceId": source, "annotations": [annotation(id)] }));
            batch.extend(object(sent_by));
            let path = archivist.record().views.path(&source).expect("a path");
            let before = std::fs::read(&path).expect("its view is read");
            done(&archivist, MarkCommit::NAME, &batch).await;
            std::fs::write(&path, before).expect("its view is put back");
            while published.try_recv().is_ok() {}

            done(&archivist, MarkCommit::NAME, &batch).await;
            let view = archivist.held_view(&source).expect("a view is read");
            let view = view.expect("the resource has a view");
            let held = view["annotations"]["annotations"].as_array();
            let last = held.and_then(|held| held.last()).expect("one is held");
            assert_eq!(last["id"], json!(id));
            let fact = published.try_recv().expect("it is published");
            assert_eq!(fact["payload"]["annotation"]["id"], json!(id));
        }
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// A deletion comes on a channel of its own, so it is recorded at any moment
    /// of a commit's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_is_deleted_as_its_batch_is_sent_again_stays_deleted() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, _published) = with_two_files(&base).await;
        let archivist = Arc::new(archivist);
        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");
        assign(&archivist, &source, "job-1").await;

        for at in 0..20 {
            let id = format!("ann-{at}");
            let batch = object(json!({
                "_userId": SOFTWARE,
                "resourceId": source,
                "jobId": "job-1",
                "annotations": [annotation(&id)],
            }));
            let deletion =
                object(json!({ "_userId": PERSON, "resourceId": source, "annotationId": id }));
            done(&archivist, MarkCommit::NAME, &batch).await;
            let sent = [(MarkCommit::NAME, batch), (MarkDelete::NAME, deletion)];
            let at_once = sent.map(|(channel, command)| {
                let archivist = archivist.clone();
                tokio::spawn(async move { done(&archivist, channel, &command).await })
            });
            for answered in at_once {
                answered.await.expect("it is answered");
            }
        }
        let view = archivist.held_view(&source).expect("a view is read");
        let view = view.expect("the resource has a view");
        assert_eq!(view["annotations"]["annotations"], json!([]));
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    #[test]
    fn a_removal_during_a_job_is_one_of_what_was_held_since_it_was_first_assigned() {
        let event =
            |kind: &str, payload: Value| object(json!({ "type": kind, "payload": payload }));
        let made = event(YieldCreated::NAME, json!({ "jobId": "job-1" }));
        let added = event(MarkAdded::NAME, json!({ "annotation": { "id": "ann-1" } }));
        let removed = event(MarkRemoved::NAME, json!({ "annotationId": "ann-1" }));
        let assigned = event(JobAssigned::NAME, json!({ "jobId": "job-1" }));
        let another = event(JobAssigned::NAME, json!({ "jobId": "job-2" }));
        let bare = object(json!({ "type": MarkRemoved::NAME }));
        for (events, during) in [
            (vec![&assigned, &added], false),
            (vec![&assigned, &added, &bare], false),
            (vec![&added, &assigned, &removed], true),
            (vec![&added, &assigned, &removed, &assigned], true),
            (vec![&added, &another, &assigned, &removed], true),
            (vec![&made, &added, &removed], true),
            (vec![&added, &removed, &assigned], false),
            (vec![&added, &another, &removed, &assigned], false),
            (vec![&added, &removed, &assigned, &removed], false),
        ] {
            let events: Vec<Object> = events.into_iter().cloned().collect();
            let expected: &[&str] = if during { &["ann-1"] } else { &[] };
            let expected = expected.iter().map(|id| (*id).to_owned()).collect();
            assert_eq!(removed_during(&events, "job-1"), expected, "{events:?}");
        }
    }

    /// Whose a job is, and who asked for it, is read off its assignment
    /// alone, whatever a job of its type was called when it was recorded.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_assignment_says_whose_a_job_is_by_its_holder_and_who_asked() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, _published) = with_two_files(&base).await;
        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");

        for (job_id, holder, requester, unnamed) in [
            ("job-1", SOFTWARE, PERSON, None),
            ("job-2", "a worker", PERSON, Some("holder")),
            ("job-3", SOFTWARE, "somebody", Some("requester")),
        ] {
            let assigned = json!({
                "_userId": "did:web:kb.example:agents:xynolog-dispatcher",
                "resourceId": source,
                "jobId": job_id,
                "jobType": "highlight-annotation",
                "holder": holder,
                "requester": requester,
            });
            let assigned = job(&archivist, JobAssign::NAME, &object(assigned)).await;
            assert!(assigned.is_ok(), "{assigned:?}");
            let command = json!({
                "_userId": SOFTWARE,
                "resourceId": source,
                "jobId": job_id,
                "annotations": [annotation(&format!("ann-of-{job_id}"))],
            });
            let written = mark_commit(&archivist, &object(command)).await;
            assert_eq!(
                written.err().map(|refusal| refusal.message),
                unnamed.map(|member| format!(
                    "refused: the job:assigned of {job_id} on {source} names no {member}"
                ))
            );
        }
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// Send `command` of `PERSON`'s on `channel`, and hold that it is not
    /// refused: a channel that is an operation's request is answered with its
    /// result, and any other with nothing.
    async fn done(archivist: &Archivist, channel: &str, command: &Object) {
        let (replied, payload) = bus::handle(archivist, channel, command)
            .await
            .map(|reply| (reply.channel, reply.payload))
            .unzip();
        assert_eq!(
            replied,
            operation(channel).map(|operation| operation.result),
            "{channel}: {payload:?}"
        );
    }

    /// Each command whose channel Protocol says takes an instrument records it
    /// on every event it appends, and never in a payload. Each other records
    /// none, though it is sent one.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_command_was_done_with_is_on_every_event_it_appends() {
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../protocol");
        let registry = bus_registry(&protocol).expect("bus/registry.json is read as its type");
        let (field, takes) = (&registry.instrument.field, &registry.instrument.takes);
        for channel in takes {
            assert!(
                bus::COMMANDS.contains(&channel.as_str()),
                "{channel} takes an instrument, and is no command of the Archivist's"
            );
        }

        for channel in bus::COMMANDS {
            let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
            let (archivist, mut published) = with_two_files(&base).await;
            let id = ids::mint();
            let new = json!({ "name": "Page", "format": "text/markdown" });
            let created = yield_create(&archivist, &naming(SHOWN, new), &id).await;
            assert!(created.is_ok(), "{created:?}");
            let token = clone_token(&archivist, &object(json!({ "resourceId": id }))).await;
            let token = token.expect("a token").response.token;
            store(&archivist, MADE).await;
            let place = match channel {
                // Its resource's own.
                YieldUpdate::NAME => SHOWN,
                _ => MADE,
            };

            // What a command on any channel may hold, all of it at once. Two of
            // the lists are there for a command that appends an event for each.
            let instrument = json!([{ "name": "A pencil", "settings": { "hardness": 2 } }]);
            let mut command = object(json!({
                "_userId": PERSON,
                "resourceId": id,
                "parentResourceId": id,
                "token": token,
                "archiveOriginal": true,
                "storageUri": place,
                "name": "Page",
                "format": "text/markdown",
                "generatedFrom": { "resourceId": id, "annotationId": "ann-1" },
                "request": { "motivation": "highlighting", "target": { "source": id } },
                "annotations": [annotation("ann-1"), annotation("ann-2")],
                "annotationId": "ann-1",
                "operations": [{
                    "op": "add",
                    "item": { "type": "TextualBody", "value": "A note" },
                }],
                "currentEntityTypes": ["Person"],
                "updatedEntityTypes": ["Place", "Event"],
                "tag": "Date",
                "schema": {
                    "id": "irac",
                    "name": "IRAC",
                    "description": "The parts of a case",
                    "domain": "legal",
                    "tags": [],
                },
                "jobId": "job-1",
                "jobType": "mark",
                "holder": PERSON,
                "requester": PERSON,
                "outcome": "cancelled",
                "conversationId": "c",
                "turnId": "q",
                "runId": "r",
                "answersTurnId": "q",
                "shownFromTurnId": "q",
                "givenResourceIds": [],
                "calls": [{ "callId": "k", "tool": "browse", "arguments": {} }],
                "callId": "k",
                "told": "One.",
            }));
            done(&archivist, JobAssign::NAME, &command).await;
            // A conversation with a turn, and a run that answers it and has called a tool.
            let mut begins = command.clone();
            begins.remove("runId");
            done(&archivist, YieldAddTurn::NAME, &begins).await;
            for has in [ConversationStartRun::NAME, ConversationCallTools::NAME] {
                done(&archivist, has, &command).await;
            }
            // What each says that is not what was said already, or not what another command says by the same member.
            let its_own = match channel {
                YieldAddTurn::NAME => json!({ "turnId": "a", "priorTurnId": "q" }),
                ConversationStartRun::NAME => json!({ "runId": "another" }),
                ConversationCallTools::NAME => {
                    json!({ "calls": [{ "callId": "another", "tool": "browse", "arguments": {} }] })
                }
                ConversationReturnTool::NAME => json!({ "outcome": "returned" }),
                ConversationEndRun::NAME => json!({ "outcome": "stopped" }),
                _ => json!({}),
            };
            command.extend(object(its_own));
            for entity_type in ["Place", "Event"] {
                let known = json!({ "_userId": PERSON, "tag": entity_type });
                done(&archivist, FrameAddEntityType::NAME, &object(known)).await;
            }
            while published.try_recv().is_ok() {}

            command.insert(field.clone(), instrument.clone());
            done(&archivist, channel, &command).await;
            let mut appended = Vec::new();
            while let Ok(event) = published.try_recv() {
                appended.push(event);
            }
            let expected = match channel {
                // Its link from the annotation it was generated for.
                YieldCreate::NAME => 2,
                // Its original's archive.
                YieldCloneCreate::NAME => 2,
                MarkCommit::NAME => 2,
                // Two added, and one removed.
                MarkUpdateEntityTypes::NAME => 3,
                _ => 1,
            };
            assert_eq!(appended.len(), expected, "{channel}: {appended:?}");
            let said = takes
                .iter()
                .any(|taking| taking == channel)
                .then_some(&instrument);
            for event in &appended {
                assert_eq!(event.get(field), said, "{channel}: {event:?}");
                let payload = event["payload"].to_string();
                assert!(!payload.contains("A pencil"), "{channel}: {payload}");
            }
            std::fs::remove_dir_all(base).expect("the directory is removed");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_command_that_names_a_hidden_place_is_refused_and_changes_nothing() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;

        let new = json!({ "name": "Page", "format": "text/markdown" });
        let id = ids::mint();
        let shown = yield_create(&archivist, &naming(SHOWN, new.clone()), &id).await;
        assert!(shown.is_ok(), "{shown:?}");
        published.try_recv().expect("the resource's creation");
        let of_it = json!({ "resourceId": id });
        let token = clone_token(&archivist, &object(of_it.clone())).await;
        let token = token.expect("a token").response.token;

        let mut copy = new.clone();
        copy["parentResourceId"] = json!(id);
        let mut by_token = new.clone();
        by_token["token"] = json!(token);
        let hidden = |more: &Value| naming(HIDDEN, more.clone());
        let done = [
            yield_create(&archivist, &hidden(&new), &ids::mint())
                .await
                .map(drop),
            yield_clone_persist(&archivist, &hidden(&copy))
                .await
                .map(drop),
            clone_create(&archivist, &hidden(&by_token), &ids::mint())
                .await
                .map(drop),
            yield_update(&archivist, &hidden(&of_it)).await.map(drop),
        ];
        for answer in done {
            assert_eq!(
                answer.expect_err("a refusal").message,
                archivist_messages_refusals_storage_uri_hidden(HIDDEN)
            );
        }
        assert!(published.is_empty(), "something was recorded");
        assert_eq!(archivist.content.exists(HIDDEN).await, Ok(true));
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// The place of a resource's file is that resource's, by whatever name, and
    /// though the file is the one the command says it is.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_resource_at_the_place_of_another_is_refused_and_changes_nothing() {
        const AGAIN: &str = "file://docs/./page.md";
        const LINKED: &str = "file://linked/page.md";
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        symlink("docs", base.join("kb/linked")).expect("the link is made");
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let id = ids::mint();
        let first = yield_create(&archivist, &naming(SHOWN, new.clone()), &id).await;
        assert!(first.is_ok(), "{first:?}");
        published.try_recv().expect("the resource's creation");
        let token = clone_token(&archivist, &object(json!({ "resourceId": id }))).await;
        let token = token.expect("a token").response.token;

        let mut copy = new.clone();
        copy["parentResourceId"] = json!(id);
        let mut by_token = new.clone();
        by_token["token"] = json!(token);
        for uri in [SHOWN, AGAIN, LINKED] {
            let there = |more: &Value| naming(uri, more.clone());
            let done = [
                yield_create(&archivist, &there(&new), &ids::mint())
                    .await
                    .map(drop),
                yield_clone_persist(&archivist, &there(&copy))
                    .await
                    .map(drop),
                clone_create(&archivist, &there(&by_token), &ids::mint())
                    .await
                    .map(drop),
            ];
            for answer in done {
                assert_eq!(
                    answer.expect_err("a refusal").message,
                    archivist_messages_refusals_storage_uri_taken(uri)
                );
            }
        }
        assert!(published.is_empty(), "something was recorded");
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// Protocol's two commands hold no `storageUri`, and the gateway sends on a member that a
    /// command's schema does not name.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_archive_and_an_unarchive_that_name_a_file_leave_it_and_are_recorded() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let id = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &id).await;
        assert!(created.is_ok(), "{created:?}");
        published.try_recv().expect("the resource's creation");

        for uri in [SHOWN, HIDDEN] {
            let command = naming(uri, json!({ "resourceId": id }));
            let archived = mark_archive(&archivist, &command).await;
            assert!(archived.is_ok(), "{uri}: {archived:?}");
            let event = published.try_recv().expect("the archive");
            assert_eq!(event["type"], MarkArchived::NAME, "{uri}");
            assert_eq!(archivist.content.exists(uri).await, Ok(true), "{uri}");

            let unarchived = mark_unarchive(&archivist, &command).await;
            assert!(unarchived.is_ok(), "{uri}: {unarchived:?}");
            let event = published.try_recv().expect("the unarchive");
            assert_eq!(event["type"], MarkUnarchived::NAME, "{uri}");
        }
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// The annotations before the one a batch is refused for are recorded, each
    /// once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_batch_records_the_annotations_before_the_one_it_refuses() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let id = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &id).await;
        assert!(created.is_ok(), "{created:?}");
        published.try_recv().expect("the resource's creation");

        let mut by_another = annotation("third");
        by_another["creator"] = json!({ "type": "Person", "name": "Somebody" });
        let sent = [
            annotation("first"),
            annotation("second"),
            annotation("first"),
            by_another,
            annotation("fourth"),
        ];
        let command = object(json!({ "_userId": PERSON, "resourceId": id, "annotations": sent }));
        let refusal = mark_commit(&archivist, &command)
            .await
            .expect_err("a refusal");
        assert_eq!(
            refusal.message,
            archivist_messages_refusals_annotation_with_provenance(
                MarkCommit::NAME,
                "creator",
                "third"
            )
        );
        for expected in ["first", "second"] {
            let fact = published.try_recv().expect("an annotation's fact");
            assert_eq!(fact["annotation"]["id"], expected);
            assert_eq!(fact["annotation"], fact["payload"]["annotation"]);
        }
        assert!(published.is_empty(), "more was recorded");
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    fn res_1() -> StreamName {
        "resources/res-1".parse().expect("a stream's name")
    }

    /// A file is on the disk before the event that names it, and that event
    /// before any view has it and before it is published. A batch is written
    /// once and flushed once.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_recorded_is_on_the_disk_before_it_is_viewed_or_published() {
        let test =
            "commands::tests::what_is_recorded_is_on_the_disk_before_it_is_viewed_or_published";
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        std::fs::create_dir_all(&base).expect("the directory is made");
        let Some(seen) = traced::seen(test, &base) else {
            let (archivist, mut published) = with_two_files(&std::env::temp_dir()).await;
            traced::say("stored");
            let new = json!({ "name": "Page", "format": "text/markdown" });
            let created = yield_create(&archivist, &naming(SHOWN, new), "res-1").await;
            assert!(created.is_ok(), "{created:?}");
            published.try_recv().expect("the resource's creation");
            traced::say("created");
            let sent = [
                annotation("first"),
                annotation("second"),
                annotation("third"),
            ];
            let command = json!({ "_userId": PERSON, "resourceId": "res-1", "annotations": sent });
            let committed = mark_commit(&archivist, &object(command)).await;
            assert!(committed.is_ok(), "{committed:?}");
            traced::say("committed");
            return;
        };
        std::fs::remove_dir_all(&base).expect("the directory is removed");

        let dir = Log::new(Path::new("/kb")).stream_dir(&res_1());
        let name = |path: &Path| traced::call("fsync", path.to_str().expect("a path of letters"));
        let events = dir.join(archivist_layout_event_file_name(1));
        let events = events.to_str().expect("a path of letters");
        let recorded = [
            traced::call("write", events),
            traced::call("fdatasync", events),
        ];
        let between = |from: &str, to: &str| {
            let at = |what: &str| {
                let said = Seen::Said(what.to_owned());
                seen.iter()
                    .position(|seen| *seen == said)
                    .expect("it was said")
            };
            seen[at(from) + 1..at(to)].to_vec()
        };

        let mut creating = vec![
            traced::call("fdatasync", "/kb/docs/page.md"),
            traced::call("fsync", "/kb/docs"),
            traced::call("fsync", "/kb"),
        ];
        creating.extend(
            dir.ancestors()
                .take_while(|path| *path != Path::new("/"))
                .map(name),
        );
        creating.extend(recorded.clone());
        for (done, expected) in [
            (between("stored", "created"), creating),
            (between("created", "committed"), recorded.to_vec()),
        ] {
            let (on_the_disk, viewed) = done.split_at(expected.len());
            assert_eq!(on_the_disk, expected);
            assert!(!viewed.is_empty(), "its view is written after");
            for seen in viewed {
                let of_the_state =
                    matches!(seen, Seen::Call(_, path) if path.starts_with("/state/"));
                assert!(of_the_state, "{seen:?}");
            }
        }
    }

    /// The log's flush fails, and no other.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_event_that_cannot_be_flushed_ends_the_process_and_is_recorded_when_sent_again() {
        let test = "commands::tests::an_event_that_cannot_be_flushed_ends_the_process_and_is_recorded_when_sent_again";
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        std::fs::create_dir_all(&base).expect("the directory is made");
        let new = naming(SHOWN, json!({ "name": "Page", "format": "text/markdown" }));
        let log = Log::new(&base.join("kb"));
        let dir = log.stream_dir(&res_1());
        let events = dir.join(archivist_layout_event_file_name(1));
        let failing = [
            "strace",
            "-f",
            "-qq",
            "-o",
            "/dev/null",
            "-P",
            events.to_str().expect("a path of letters"),
            "-e",
            "inject=fdatasync:error=EIO",
        ];
        let Some(ended) = traced::again(test, &failing, &base) else {
            let (archivist, _published) = with_two_files(&std::env::temp_dir()).await;
            let answer = yield_create(&archivist, &new, "res-1").await;
            panic!("it was answered: {answer:?}");
        };
        let left = log.read(&res_1()).expect("the stream is read").events;
        let (archivist, mut published) = started(&base);
        let again = yield_create(&archivist, &new, "res-1").await;
        let held = log.read(&res_1()).expect("the stream is read").events;
        std::fs::remove_dir_all(&base).expect("the directory is removed");

        let printed = [ended.stdout, ended.stderr].concat();
        let printed = String::from_utf8_lossy(&printed);
        assert_eq!(ended.status.code(), Some(1), "{printed}");
        assert_eq!(left, Vec::<Object>::new());
        assert!(again.is_ok(), "{again:?}");
        assert_eq!(held.len(), 1);
        assert_eq!(
            published.try_recv().expect("its fact")["type"],
            YieldCreated::NAME
        );
    }
}
