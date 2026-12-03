//! The commands the Archivist records: each checks what it is told, appends
//! what it stands for, and answers what its reply carries.

use crate::archivist::{
    Archivist, CloneToken, Refusal, event, locked, primary_representation, read_as, text,
};
use serde_json::{Value, json};
use xynolog::channels::{
    Channel, Empty, FrameAddEntityType, FrameAddTagSchema, FrameEntityTypeAdded,
    FrameTagSchemaAdded, JobAssign, JobAssigned, JobComplete, JobCompleted, JobFailed, JobStart,
    JobStarted, MarkAdded, MarkArchive, MarkArchived, MarkBodyUpdated, MarkCommit,
    MarkCreateRequest, MarkDelete, MarkEntityTagAdded, MarkEntityTagRemoved, MarkRemoved,
    MarkUnarchive, MarkUnarchived, MarkUpdateEntityTypes, PrincipalProfile, PrincipalProfiled,
    Response, YieldCloneCreate, YieldClonePersist, YieldCloneResourceRequested,
    YieldCloneTokenRequested, YieldCloned, YieldCreate, YieldCreated, YieldUpdate, YieldUpdated,
};
use xynolog::media_types::{AnchoringModel, capabilities_of};
use xynolog::roles::XYNOLOG_WORKER_ROLE;
use xynolog::service_texts::{
    archivist_messages_refusals_annotation_with_creator,
    archivist_messages_refusals_clone_content_not_found,
    archivist_messages_refusals_clone_source_not_found,
    archivist_messages_refusals_entity_type_not_registered,
    archivist_messages_refusals_executor_not_software,
    archivist_messages_refusals_generator_not_executor, archivist_messages_refusals_invalid_token,
    archivist_messages_refusals_multi_agent_annotation,
    archivist_messages_refusals_multi_agent_create, archivist_messages_refusals_not_annotatable,
    archivist_messages_refusals_not_the_holder, archivist_messages_refusals_sourceless_create,
    archivist_messages_refusals_token_expired, archivist_messages_refusals_token_source_not_found,
    archivist_messages_refusals_unarchive_without_file, archivist_messages_refusals_unassigned_job,
    archivist_messages_refusals_uncited_worker,
};
use xynolog::types::{
    AnnotationId, CloneResourceWithTokenResponse, GetResourceByTokenResponse, MarkCommitOk,
    MarkCommitOkResponse, MarkCreateOk, MarkCreateOkResponse, MarkDeleteOk, MarkDeleteOkResponse,
    ResourceId, YieldCloneCreated, YieldClonePersistOk, YieldCreateOk, YieldUpdateOk,
    YieldedResource,
};
use xynolog_archivist_record::agents::{Attribution, Unattributable, attribution};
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

/// The attribution of what `requester` asked for on `channel` and
/// `executor` sent, or the refusal of its supplied generator.
fn attributed(
    channel: &str,
    requester: &str,
    executor: &str,
    supplied: Option<&Object>,
) -> Result<Attribution, Refusal> {
    attribution(requester, executor, supplied).map_err(|unattributable| {
        Refusal::from(match unattributable {
            Unattributable::NotSoftware => {
                archivist_messages_refusals_executor_not_software(channel, executor)
            }
            Unattributable::NotTheExecutor { generator } => {
                archivist_messages_refusals_generator_not_executor(channel, &generator, executor)
            }
        })
    })
}

/// Copy a field a command may leave out.
fn carry(into: &mut Object, key: &str, from: Option<&Value>) {
    if let Some(value) = from.filter(|v| !v.is_null()) {
        into.insert(key.into(), value.clone());
    }
}

fn entity_types(command: &Object) -> Value {
    command
        .get("entityTypes")
        .filter(|types| types.is_array())
        .cloned()
        .unwrap_or_else(|| json!([]))
}

/// Who a job was done for, read from the record of the resource written on:
/// either it holds the job's assignment, whose holder must be the writer, or
/// the job made it, and the writer is the one who made it.
fn requester_of(
    archivist: &Archivist,
    channel: &str,
    resource_id: &str,
    job_id: &str,
    writer: &str,
) -> Result<String, Refusal> {
    let events = archivist.events(resource_id)?;
    let assigned = events.iter().find(|e| {
        e.get("type") == Some(&json!(JobAssigned::NAME)) && e["payload"]["jobId"] == job_id
    });
    if let Some(assigned) = assigned {
        let holder = assigned["payload"]["holder"].as_str().unwrap_or_default();
        if holder != writer {
            return Err(archivist_messages_refusals_not_the_holder(
                channel, job_id, holder, writer,
            )
            .into());
        }
        return Ok(assigned["payload"]["requester"]
            .as_str()
            .unwrap_or_default()
            .to_owned());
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
            Refusal::from(format!(
                "refused: the yield:created of {resource_id} names no creator"
            ))
        })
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
            requester_of(archivist, CHANNEL, source_resource, job_id, user)?
        }
        None => user.to_owned(),
    };
    if command.get("generator").is_some_and(Value::is_array) {
        return Err(archivist_messages_refusals_multi_agent_create().into());
    }
    let derived = attributed(
        CHANNEL,
        &requester,
        user,
        command.get("generator").and_then(Value::as_object),
    )?;
    Ok(Creating {
        user,
        uri: required(CHANNEL, command, "storageUri")?,
        job_id,
        source_resource,
        source_annotation,
        derived,
    })
}

/// What `yield:created` records of `command`, whose content's checksum is
/// `checksum`.
fn created(command: &Object, creating: Creating, checksum: &str) -> Object {
    let Creating {
        uri,
        job_id,
        source_resource,
        source_annotation,
        derived,
        ..
    } = creating;
    let mut payload = Object::new();
    carry(&mut payload, "name", command.get("name"));
    carry(&mut payload, "format", command.get("format"));
    payload.insert("contentChecksum".into(), json!(checksum));
    carry(&mut payload, "contentByteSize", command.get("byteSize"));
    payload.insert("storageUri".into(), json!(uri));
    payload.insert("entityTypes".into(), entity_types(command));
    if let Some(language) = text(command, "language") {
        payload.insert("language".into(), json!(language));
    }
    payload.insert(
        "isDraft".into(),
        json!(
            command
                .get("isDraft")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        ),
    );
    if let Some(job_id) = job_id {
        payload.insert("jobId".into(), json!(job_id));
    }
    if let Some(resource) = source_resource {
        let mut from = Object::new();
        from.insert("resourceId".into(), json!(resource));
        if let Some(annotation) = source_annotation {
            from.insert("annotationId".into(), json!(annotation));
        }
        payload.insert("generatedFrom".into(), Value::Object(from));
    }
    carry(
        &mut payload,
        "generationPrompt",
        command.get("generationPrompt"),
    );
    if let Some(generator) = derived.generator {
        payload.insert("generator".into(), Value::Object(generator));
    }
    payload.insert("creator".into(), Value::Object(derived.creator));
    payload.insert(
        "wasAttributedTo".into(),
        Value::Array(derived.was_attributed_to),
    );
    payload
}

/// `yield:create`: record, as `resource_id`, a resource whose content is in
/// the working tree.
pub async fn yield_create(
    archivist: &Archivist,
    command: &Object,
    resource_id: &str,
) -> Result<YieldCreateOk, Refusal> {
    let resource = ResourceId::new(resource_id)?;
    let creating = creating(archivist, command)?;
    let checksum = archivist
        .content
        .register(creating.uri, text(command, "contentChecksum"))
        .await?;
    let (user, source_resource, source_annotation) = (
        creating.user,
        creating.source_resource,
        creating.source_annotation,
    );
    let payload = created(command, creating, &checksum);
    archivist.append(event(YieldCreated::NAME, Some(resource_id), user, payload))?;

    // The new resource is linked from the annotation it was generated for.
    if let Some((resource, annotation)) = source_resource.zip(source_annotation) {
        let mut link = Object::new();
        link.insert("annotationId".into(), json!(annotation));
        link.insert(
            "operations".into(),
            json!([{ "op": "add", "item": { "type": "SpecificResource", "source": resource_id, "purpose": "linking" } }]),
        );
        if let Err(refusal) =
            archivist.append(event(MarkBodyUpdated::NAME, Some(resource), user, link))
        {
            xynolog_observability::logging::warn(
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
    types: Value,
    checksum: &str,
) -> Result<Object, Refusal> {
    let user = sender(channel, command)?;
    let derived = attributed(channel, user, user, None)?;
    let uri = required(channel, command, "storageUri")?;
    let mut payload = Object::new();
    carry(&mut payload, "name", command.get("name"));
    carry(&mut payload, "format", command.get("format"));
    payload.insert("contentChecksum".into(), json!(checksum));
    carry(&mut payload, "contentByteSize", command.get("byteSize"));
    payload.insert("storageUri".into(), json!(uri));
    payload.insert("parentResourceId".into(), json!(parent));
    payload.insert("entityTypes".into(), types);
    if let Some(language) = text(command, "language") {
        payload.insert("language".into(), json!(language));
    }
    payload.insert("creator".into(), Value::Object(derived.creator));
    payload.insert(
        "wasAttributedTo".into(),
        Value::Array(derived.was_attributed_to),
    );
    Ok(payload)
}

/// Record, as `resource_id`, a copy of `parent` whose content is at the
/// command's URI.
async fn clone_persist_as(
    archivist: &Archivist,
    channel: &str,
    command: &Object,
    parent: &str,
    types: Value,
    resource_id: &str,
) -> Result<(), Refusal> {
    let user = sender(channel, command)?;
    let uri = required(channel, command, "storageUri")?;
    let checksum = archivist
        .content
        .register(uri, text(command, "contentChecksum"))
        .await?;
    let payload = cloned(channel, command, parent, types, &checksum)?;
    archivist.append(event(YieldCloned::NAME, Some(resource_id), user, payload))?;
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
        entity_types(command),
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
    let resource_id = ResourceId::new(required(CHANNEL, command, "resourceId")?)?;
    let uri = required(CHANNEL, command, "storageUri")?;
    archivist
        .content
        .register(uri, text(command, "contentChecksum"))
        .await?;
    let mut payload = Object::new();
    carry(
        &mut payload,
        "contentChecksum",
        command.get("contentChecksum"),
    );
    carry(&mut payload, "contentByteSize", command.get("byteSize"));
    archivist.append(event(YieldUpdated::NAME, Some(&resource_id), user, payload))?;
    Ok(YieldUpdateOk {
        response: YieldedResource { resource_id },
    })
}

/// Record one annotation as sent, attributed to `requester` and the sender.
fn record_annotation(
    archivist: &Archivist,
    channel: &str,
    resource_id: &str,
    user: &str,
    requester: &str,
    annotation: &Object,
) -> Result<(), Refusal> {
    let id = annotation
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if annotation.contains_key("creator") {
        return Err(archivist_messages_refusals_annotation_with_creator(channel, id).into());
    }
    if annotation.get("generator").is_some_and(Value::is_array) {
        return Err(archivist_messages_refusals_multi_agent_annotation(channel, id).into());
    }
    let derived = attributed(
        channel,
        requester,
        user,
        annotation.get("generator").and_then(Value::as_object),
    )?;
    let mut recorded = annotation.clone();
    recorded.insert("creator".into(), Value::Object(derived.creator));
    if let Some(generator) = derived.generator {
        recorded.insert("generator".into(), Value::Object(generator));
    }
    recorded.insert(
        "wasAttributedTo".into(),
        Value::Array(derived.was_attributed_to),
    );
    let mut payload = Object::new();
    payload.insert("annotation".into(), Value::Object(recorded));
    archivist.append(event(MarkAdded::NAME, Some(resource_id), user, payload))?;
    Ok(())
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
    let resource_id = ids::safe(required(CHANNEL, command, "resourceId")?)?;
    let none = Object::new();
    let request = command
        .get("request")
        .and_then(Value::as_object)
        .unwrap_or(&none);

    let view = archivist.held_view(resource_id)?;
    let Some(media_type) = view
        .as_ref()
        .and_then(primary_representation)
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
    if text(request, "motivation").is_none() {
        return Err("motivation is required".into());
    }

    let annotation_id = AnnotationId::new(ids::mint())?;
    let now = log::now();
    let mut annotation = Object::new();
    annotation.insert("@context".into(), json!("http://www.w3.org/ns/anno.jsonld"));
    annotation.insert("type".into(), json!("Annotation"));
    annotation.insert("id".into(), json!(annotation_id.as_str()));
    carry(&mut annotation, "motivation", request.get("motivation"));
    carry(&mut annotation, "target", request.get("target"));
    carry(&mut annotation, "body", request.get("body"));
    annotation.insert("created".into(), json!(now));
    annotation.insert("modified".into(), json!(now));
    record_annotation(archivist, CHANNEL, resource_id, user, user, &annotation)?;
    Ok(MarkCreateOk {
        response: MarkCreateOkResponse { annotation_id },
    })
}

/// `mark:commit`: record a batch, each annotation once.
pub async fn mark_commit(archivist: &Archivist, command: &Object) -> Result<MarkCommitOk, Refusal> {
    const CHANNEL: &str = MarkCommit::NAME;
    let user = sender(CHANNEL, command)?;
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
    let requester = match job_id {
        Some(job_id) => requester_of(archivist, CHANNEL, resource_id, job_id, user)?,
        None => user.to_owned(),
    };
    let mut present: Vec<Value> = archivist
        .held_view(resource_id)?
        .and_then(|view| view["annotations"]["annotations"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|held| held.get("id").cloned())
        .collect();
    for annotation in &annotations {
        let Some(id) = annotation.get("id") else {
            continue;
        };
        if present.contains(id) {
            continue;
        }
        record_annotation(
            archivist,
            CHANNEL,
            resource_id,
            user,
            &requester,
            annotation,
        )?;
        present.push(id.clone());
    }
    Ok(MarkCommitOk {
        response: MarkCommitOkResponse {
            persisted: annotations.len() as i64,
            annotation_ids,
        },
    })
}

/// `mark:delete`.
pub async fn mark_delete(archivist: &Archivist, command: &Object) -> Result<MarkDeleteOk, Refusal> {
    const CHANNEL: &str = MarkDelete::NAME;
    let user = sender(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    let annotation_id = AnnotationId::new(required(CHANNEL, command, "annotationId")?)?;
    let mut payload = Object::new();
    carry(&mut payload, "annotationId", command.get("annotationId"));
    archivist.append(event(MarkRemoved::NAME, Some(resource_id), user, payload))?;
    Ok(MarkDeleteOk {
        response: MarkDeleteOkResponse { annotation_id },
    })
}

/// `mark:update-body` and `bind:update-body`: record body operations.
pub async fn update_body(
    archivist: &Archivist,
    channel: &str,
    command: &Object,
) -> Result<(), Refusal> {
    let Some(user) = text(command, "_userId") else {
        return Err("_userId is required (injected by bus gateway)".into());
    };
    let resource_id = required(channel, command, "resourceId")?;
    let mut payload = Object::new();
    carry(&mut payload, "annotationId", command.get("annotationId"));
    carry(&mut payload, "operations", command.get("operations"));
    archivist.append(event(
        MarkBodyUpdated::NAME,
        Some(resource_id),
        user,
        payload,
    ))?;
    Ok(())
}

/// `frame:add-entity-type`.
pub async fn frame_add_entity_type(
    archivist: &Archivist,
    command: &Object,
) -> Result<Empty, Refusal> {
    let user = sender(FrameAddEntityType::NAME, command)?;
    let mut payload = Object::new();
    carry(&mut payload, "entityType", command.get("tag"));
    archivist.append(event(FrameEntityTypeAdded::NAME, None, user, payload))?;
    Ok(Empty {})
}

/// `frame:add-tag-schema`.
pub async fn frame_add_tag_schema(
    archivist: &Archivist,
    command: &Object,
) -> Result<Empty, Refusal> {
    let user = sender(FrameAddTagSchema::NAME, command)?;
    let mut payload = Object::new();
    carry(&mut payload, "schema", command.get("schema"));
    archivist.append(event(FrameTagSchemaAdded::NAME, None, user, payload))?;
    Ok(Empty {})
}

/// `mark:archive`: remove the file the command names, and record the archive.
pub async fn mark_archive(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    const CHANNEL: &str = MarkArchive::NAME;
    let user = sender(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    if let Some(uri) = text(command, "storageUri") {
        let keep = command
            .get("keepFile")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        archivist.content.remove(uri, keep).await?;
    }
    archivist.append(event(
        MarkArchived::NAME,
        Some(resource_id),
        user,
        Object::new(),
    ))?;
    Ok(Empty {})
}

/// `mark:unarchive`.
pub async fn mark_unarchive(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    const CHANNEL: &str = MarkUnarchive::NAME;
    let user = sender(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    if let Some(uri) = text(command, "storageUri")
        && !archivist.content.exists(uri).await?
    {
        return Err(archivist_messages_refusals_unarchive_without_file(uri).into());
    }
    archivist.append(event(
        MarkUnarchived::NAME,
        Some(resource_id),
        user,
        Object::new(),
    ))?;
    Ok(Empty {})
}

/// `mark:update-entity-types`: add and remove what the two lists differ by.
pub async fn mark_update_entity_types(
    archivist: &Archivist,
    command: &Object,
) -> Result<Empty, Refusal> {
    const CHANNEL: &str = MarkUpdateEntityTypes::NAME;
    let user = sender(CHANNEL, command)?;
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
    for (kind, types) in [
        (MarkEntityTagAdded::NAME, added),
        (MarkEntityTagRemoved::NAME, removed),
    ] {
        for entity_type in types {
            let mut payload = Object::new();
            payload.insert("entityType".into(), entity_type.clone());
            archivist.append(event(kind, Some(resource_id), user, payload))?;
        }
    }
    Ok(Empty {})
}

/// `principal:profile`: record the sender's name, when it is new.
pub async fn principal_profile(archivist: &Archivist, command: &Object) -> Result<(), Refusal> {
    let user = sender(PrincipalProfile::NAME, command)?;
    let profiles = tokio::task::block_in_place(|| archivist.record().projections.profiles())?;
    if profiles.get(user).and_then(|profile| profile.get("name")) == command.get("name") {
        return Ok(());
    }
    let mut payload = Object::new();
    carry(&mut payload, "name", command.get("name"));
    archivist.append(event(PrincipalProfiled::NAME, None, user, payload))?;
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
/// which verb's it is.
pub async fn job(archivist: &Archivist, channel: &str, command: &Object) -> Result<(), Refusal> {
    let user = sender(channel, command)?;
    let resource_id = required(channel, command, "resourceId")?;
    if channel == JobComplete::NAME
        && let Some(job_id) = command.get("jobId")
        && let Some(recorded) = recorded_verb(archivist, resource_id, job_id)?
        && command.get("jobType") != Some(&recorded)
    {
        xynolog_observability::logging::warn(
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
    let (kind, fields): (&str, &[&str]) = match channel {
        JobStart::NAME => (JobStarted::NAME, &["jobId", "jobType", "annotationId"]),
        JobAssign::NAME => (
            JobAssigned::NAME,
            &["jobId", "jobType", "resourceId", "holder", "requester"],
        ),
        JobComplete::NAME => (
            JobCompleted::NAME,
            &[
                "jobId",
                "jobType",
                "annotationId",
                "result",
                "attempt",
                "durability",
            ],
        ),
        _ => (
            JobFailed::NAME,
            &[
                "jobId",
                "jobType",
                "annotationId",
                "error",
                "attempt",
                "failureClass",
                "willRetry",
                "durability",
            ],
        ),
    };
    let mut payload = Object::new();
    for field in fields {
        carry(&mut payload, field, command.get(*field));
    }
    archivist.append(event(kind, Some(resource_id), user, payload))?;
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
    let uri = primary_representation(&view)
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

/// `yield:clone-create`: spend a token on a copy, recorded as `resource_id`.
pub async fn clone_create(
    archivist: &Archivist,
    command: &Object,
    resource_id: &str,
) -> Result<YieldCloneCreated, Refusal> {
    const CHANNEL: &str = YieldCloneCreate::NAME;
    let resource = ResourceId::new(resource_id)?;
    let user = sender(CHANNEL, command)?;
    let token = required(CHANNEL, command, "token")?;
    let (source_id, _) = token_of(archivist, token)?;
    let Some(source) = archivist.held_view(&source_id)? else {
        return Err(archivist_messages_refusals_token_source_not_found().into());
    };
    let types = source["resource"]
        .get("entityTypes")
        .filter(|t| t.is_array())
        .cloned()
        .unwrap_or_else(|| json!([]));
    clone_persist_as(
        archivist,
        CHANNEL,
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
        archivist.append(event(
            MarkArchived::NAME,
            Some(&source_id),
            user,
            Object::new(),
        ))?;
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
/// event that made the resource, holds. Its content's checksum is the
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
        cloned(
            YieldCloneCreate::NAME,
            &clone_persisting(command),
            parent,
            types.clone(),
            checksum,
        )?
    } else {
        created(command, creating(archivist, command)?, checksum)
    };
    Ok(&would == recorded)
}
