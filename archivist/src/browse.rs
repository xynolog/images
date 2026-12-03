//! The reads the Archivist answers: from its views, its log, the working
//! tree and the knowledge base's engines. Each answers its channel's payload.

use crate::archivist::{Archivist, Refusal, primary_representation, read_as, text};
use crate::naming;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::path::{Component, Path};
use xynolog::channels::{Channel, MarkAdded, MarkBodyUpdated, MarkRemoved};
use xynolog::service_texts::{
    archivist_messages_refusals_annotation_not_found, archivist_messages_refusals_path_escapes,
    archivist_messages_refusals_path_not_found, archivist_messages_refusals_resource_not_found,
};
use xynolog::types::{
    Annotation, AnnotationId, AttributedEvent, BrowseAnnotationHistoryResult,
    BrowseAnnotationResult, BrowseDirectoryFailed, BrowseDirectoryResult,
    BrowseDirectoryResultResponse, BrowseEnginesResult, BrowseEnginesResultResponse,
    BrowseEntityTypesResult, BrowseEventsResult, BrowseKbResult, BrowseProfilesResult,
    BrowseProfilesResultResponse, BrowseResourceResult, BrowseResourceResultResponse,
    BrowseResourcesResult, BrowseTagSchemasResult, CommandErrorCode, DirEntry, DirEntryType,
    DirectoryEntry, Engine, EngineEntry, FileEntry, FileEntryType, GetAnnotationHistoryResponse,
    GetAnnotationResponse, GetAnnotationsResponse, GetEntityTypesResponse, GetEventsResponse,
    GetResourceResponse, GetTagSchemasResponse, JobFilter, KbDescription, ListResourcesResponse,
    MarkJobFilter, MarkJobFilterParams, ResourceId, YieldJobFilter,
};
use xynolog_archivist_record::agents::did_to_agent;
use xynolog_archivist_record::{Object, dictionary_order, kb};

const NOT_IN_VIEWS: &str = "not found in view storage";

fn required<'a>(request: &'a Object, key: &str) -> Result<&'a str, Refusal> {
    text(request, key).ok_or_else(|| Refusal::from(format!("{key} is required")))
}

fn view_of(archivist: &Archivist, resource_id: &str) -> Result<Object, Refusal> {
    archivist
        .held_view(resource_id)?
        .ok_or_else(|| Refusal::from(format!("Resource {resource_id} {NOT_IN_VIEWS}")))
}

/// A member every view holds.
fn member(view: &mut Object, key: &str) -> Result<Value, Refusal> {
    view.remove(key)
        .ok_or_else(|| Refusal::from(format!("a view holds no {key}")))
}

fn annotations_of(view: &Object) -> Vec<Value> {
    view["annotations"]["annotations"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// What the principals a reply mentions are called, by DID. With no
/// readable projection, no one is named.
fn names(archivist: &Archivist) -> Object {
    match tokio::task::block_in_place(|| archivist.record().projections.profiles()) {
        Ok(profiles) => profiles,
        Err(error) => {
            xynolog_observability::logging::warn(
                "Profiles projection unreadable — this reply names no one",
                json!({ "component": "browser", "error": error.to_string() }),
            );
            Object::new()
        }
    }
}

/// `value`, `what` the record holds, every principal in it named as `names`
/// calls it, read as what a reply carries.
fn named<T: DeserializeOwned>(mut value: Value, names: &Object, what: &str) -> Result<T, Refusal> {
    naming::name(&mut value, names);
    read_as(value, what)
}

fn body_items(annotation: &Value) -> Vec<&Value> {
    match annotation.get("body") {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(one) => vec![one],
    }
}

/// What the JSON-LD route answers: the resource and its annotations. None for
/// a resource with no events.
pub fn resource_graph(
    archivist: &Archivist,
    resource_id: &str,
) -> Result<Option<GetResourceResponse>, Refusal> {
    let view = tokio::task::block_in_place(|| archivist.record().view(resource_id))?;
    let Some(mut view) = view else {
        return Ok(None);
    };
    let names = names(archivist);
    let annotations = Value::Array(annotations_of(&view));
    Ok(Some(GetResourceResponse {
        resource: named(member(&mut view, "resource")?, &names, "a resource")?,
        annotations: named(annotations, &names, "a resource's annotations")?,
    }))
}

/// A resource's descriptor and the sequence number of its last event. Its
/// annotations are not here: their number follows the document's, and they
/// are read over HTTP.
pub async fn resource(
    archivist: &Archivist,
    request: &Object,
) -> Result<BrowseResourceResult, Refusal> {
    let resource_id = required(request, "resourceId")?;
    let view = tokio::task::block_in_place(|| archivist.record().view(resource_id))?;
    let Some(mut view) = view else {
        return Err(Refusal {
            message: archivist_messages_refusals_resource_not_found(),
            code: Some(CommandErrorCode::NotFound),
        });
    };
    Ok(BrowseResourceResult {
        response: BrowseResourceResultResponse {
            resource: named(
                member(&mut view, "resource")?,
                &names(archivist),
                "a resource",
            )?,
            last_sequence: read_as(member(&mut view, "lastSequence")?, "a view's lastSequence")?,
        },
    })
}

fn millis(descriptor: &Value) -> i64 {
    descriptor
        .get("dateCreated")
        .and_then(Value::as_str)
        .and_then(|at| at.parse::<jiff::Timestamp>().ok())
        .map_or(0, jiff::Timestamp::as_millisecond)
}

pub async fn resources(
    archivist: &Archivist,
    request: &Object,
) -> Result<BrowseResourcesResult, Refusal> {
    let offset = request.get("offset").and_then(Value::as_u64).unwrap_or(0);
    let limit = request.get("limit").and_then(Value::as_u64).unwrap_or(50);
    let archived = request.get("archived").and_then(Value::as_bool);
    let entity_type = text(request, "entityType");
    let views = tokio::task::block_in_place(|| archivist.record().views.all());
    let mut matching: Vec<Value> = views
        .into_iter()
        .filter_map(|(_, view)| view?.remove("resource"))
        .filter(|d| {
            archived.is_none_or(|wanted| {
                d.get("archived").and_then(Value::as_bool).unwrap_or(false) == wanted
            })
        })
        .filter(|d| {
            entity_type.is_none_or(|wanted| {
                d.get("entityTypes")
                    .and_then(Value::as_array)
                    .is_some_and(|types| types.iter().any(|t| t == wanted))
            })
        })
        .collect();
    let id = |d: &Value| {
        d.get("@id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    matching.sort_by(|a, b| millis(b).cmp(&millis(a)).then_with(|| id(a).cmp(&id(b))));
    let total = matching.len() as u64;
    let page: Vec<Value> = matching
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect();
    Ok(BrowseResourcesResult {
        response: ListResourcesResponse {
            resources: named(Value::Array(page), &names(archivist), "a resource")?,
            total,
            offset,
            limit,
        },
    })
}

/// Every annotation on a resource, the persons it mentions named, and how
/// many there are: what the annotations route answers. None for a resource with no
/// events.
pub fn resource_annotations(
    archivist: &Archivist,
    resource_id: &str,
) -> Result<Option<GetAnnotationsResponse>, Refusal> {
    let Some(view) = archivist.held_view(resource_id)? else {
        return Ok(None);
    };
    let annotations: Vec<Annotation> = named(
        Value::Array(annotations_of(&view)),
        &names(archivist),
        "a resource's annotations",
    )?;
    Ok(Some(GetAnnotationsResponse {
        total: annotations.len() as u64,
        annotations,
        motivation: None,
    }))
}

/// The profiles of the principals asked after, by DID. One with no profile
/// is left out.
pub async fn profiles(
    archivist: &Archivist,
    request: &Object,
) -> Result<BrowseProfilesResult, Refusal> {
    let Some(dids) = request.get("dids").and_then(Value::as_array) else {
        return Err(Refusal::from("dids is required"));
    };
    let profiles = tokio::task::block_in_place(|| archivist.record().projections.profiles())?;
    let asked: Object = dids
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|did| {
            profiles
                .get(did)
                .map(|profile| (did.to_owned(), profile.clone()))
        })
        .collect();
    Ok(BrowseProfilesResult {
        response: BrowseProfilesResultResponse {
            profiles: read_as(Value::Object(asked), "a principal's profile")?,
        },
    })
}

fn annotation_in(view: &Object, annotation_id: &str) -> Result<Value, Refusal> {
    annotations_of(view)
        .into_iter()
        .find(|a| a.get("id").and_then(Value::as_str) == Some(annotation_id))
        .ok_or_else(|| Refusal::from(archivist_messages_refusals_annotation_not_found()))
}

pub async fn annotation(
    archivist: &Archivist,
    request: &Object,
) -> Result<BrowseAnnotationResult, Refusal> {
    let mut view = view_of(archivist, required(request, "resourceId")?)?;
    let annotation = annotation_in(&view, required(request, "annotationId")?)?;
    let linked = body_items(&annotation)
        .into_iter()
        .find(|item| item.get("type").and_then(Value::as_str) == Some("SpecificResource"))
        .and_then(|item| item.get("source"))
        .and_then(Value::as_str);
    let resolved = match linked {
        Some(source) => archivist
            .held_view(source)?
            .and_then(|mut v| v.remove("resource")),
        None => None,
    };
    let names = names(archivist);
    let descriptor = |held: Option<Value>| {
        held.map(|descriptor| named(descriptor, &names, "a resource"))
            .transpose()
    };
    Ok(BrowseAnnotationResult {
        response: GetAnnotationResponse {
            resource: descriptor(view.remove("resource"))?,
            resolved_resource: descriptor(resolved)?,
            annotation: named(annotation, &names, "an annotation")?,
        },
    })
}

/// Each event with its sender beside it, as an agent. Only the agent is
/// named: an event's payload is as recorded.
fn attributed(events: Vec<Object>, names: &Object) -> Result<Vec<AttributedEvent>, Refusal> {
    events
        .into_iter()
        .map(|mut event| {
            let Some(sender) = event.get("userId").and_then(Value::as_str) else {
                return Err(Refusal::from("a stored event names no userId"));
            };
            let mut agent = Value::Object(did_to_agent(sender));
            naming::name(&mut agent, names);
            event.insert("agent".into(), agent);
            read_as(Value::Object(event), "a stored event")
        })
        .collect()
}

pub async fn events(
    archivist: &Archivist,
    request: &Object,
) -> Result<BrowseEventsResult, Refusal> {
    let resource_id = required(request, "resourceId")?;
    let kind = text(request, "type");
    let user = text(request, "userId");
    let mut events: Vec<Object> = archivist
        .events(resource_id)?
        .into_iter()
        .filter(|e| user.is_none_or(|u| e.get("userId").and_then(Value::as_str) == Some(u)))
        .filter(|e| kind.is_none_or(|k| e.get("type").and_then(Value::as_str) == Some(k)))
        .collect();
    if let Some(limit) = request
        .get("limit")
        .and_then(Value::as_u64)
        .filter(|l| *l > 0)
    {
        events.truncate(limit as usize);
    }
    Ok(BrowseEventsResult {
        response: GetEventsResponse {
            total: events.len() as u64,
            events: attributed(events, &names(archivist))?,
            resource_id: ResourceId::new(resource_id)?,
        },
    })
}

pub async fn annotation_history(
    archivist: &Archivist,
    request: &Object,
) -> Result<BrowseAnnotationHistoryResult, Refusal> {
    let resource_id = required(request, "resourceId")?;
    let annotation_id = required(request, "annotationId")?;
    annotation_in(&view_of(archivist, resource_id)?, annotation_id)?;
    let about = |event: &Object| -> bool {
        let payload = &event["payload"];
        let named = match event.get("type").and_then(Value::as_str) {
            Some(MarkAdded::NAME) => payload["annotation"].get("id"),
            Some(MarkRemoved::NAME | MarkBodyUpdated::NAME) => payload.get("annotationId"),
            _ => None,
        };
        named.and_then(Value::as_str) == Some(annotation_id)
    };
    let mut events: Vec<Object> = archivist
        .events(resource_id)?
        .into_iter()
        .filter(about)
        .collect();
    events.sort_by_key(|e| e["metadata"]["sequenceNumber"].as_u64().unwrap_or(0));
    Ok(BrowseAnnotationHistoryResult {
        response: GetAnnotationHistoryResponse {
            total: events.len() as u64,
            events: attributed(events, &names(archivist))?,
            annotation_id: AnnotationId::new(annotation_id)?,
            resource_id: ResourceId::new(resource_id)?,
        },
    })
}

pub async fn entity_types(
    archivist: &Archivist,
    _: &Object,
) -> Result<BrowseEntityTypesResult, Refusal> {
    let types = tokio::task::block_in_place(|| archivist.record().projections.entity_types())?;
    Ok(BrowseEntityTypesResult {
        response: GetEntityTypesResponse {
            entity_types: read_as(Value::Array(types), "an entity type")?,
        },
    })
}

pub async fn tag_schemas(
    archivist: &Archivist,
    _: &Object,
) -> Result<BrowseTagSchemasResult, Refusal> {
    let schemas = tokio::task::block_in_place(|| archivist.record().projections.tag_schemas())?;
    Ok(BrowseTagSchemasResult {
        response: GetTagSchemasResponse {
            tag_schemas: read_as(Value::Array(schemas), "a tag schema")?,
        },
    })
}

/// The knowledge base's engines: each once, in the order it is first named,
/// with the jobs it is used for, each named as a claim would name it. The
/// order is the engines document's own: a `mark` job of each motivation it
/// names, a `yield` job, then each actor. An engine is a provider and a
/// model, not a principal: it carries no identity of its own.
pub async fn engines(archivist: &Archivist, _: &Object) -> Result<BrowseEnginesResult, Refusal> {
    let unreadable = |error: serde_json::Error| Refusal::from(error.to_string());
    let engines = &archivist.config.engines;
    let mut uses: Vec<(Engine, Option<JobFilter>)> = Vec::new();
    let marking = serde_json::to_value(&engines.jobs.mark).map_err(unreadable)?;
    for (motivation, engine) in marking.as_object().into_iter().flatten() {
        let motivation =
            serde_json::from_value(Value::String(motivation.clone())).map_err(unreadable)?;
        let filter = MarkJobFilter::new(MarkJobFilterParams { motivation });
        uses.push((read_as(engine.clone(), "an engine")?, Some(filter.into())));
    }
    if let Some(engine) = &engines.jobs.r#yield {
        uses.push((engine.clone(), Some(YieldJobFilter::new().into())));
    }
    let actors = serde_json::to_value(&engines.actors).map_err(unreadable)?;
    for engine in actors
        .as_object()
        .into_iter()
        .flat_map(|actors| actors.values())
    {
        uses.push((read_as(engine.clone(), "an engine")?, None));
    }

    let mut entries: Vec<(Engine, Vec<JobFilter>)> = Vec::new();
    for (engine, job) in uses {
        let at = match entries.iter().position(|(held, _)| *held == engine) {
            Some(at) => at,
            None => {
                entries.push((engine, Vec::new()));
                entries.len() - 1
            }
        };
        entries[at].1.extend(job);
    }
    Ok(BrowseEnginesResult {
        response: BrowseEnginesResultResponse {
            engines: entries
                .into_iter()
                .map(|(engine, jobs)| EngineEntry {
                    engine,
                    jobs: (!jobs.is_empty()).then_some(jobs),
                })
                .collect(),
        },
    })
}

pub async fn knowledge_base(archivist: &Archivist, _: &Object) -> Result<BrowseKbResult, Refusal> {
    let Some(domain) = kb::committed(&archivist.root)?.domain else {
        return Err(
            "The knowledge base commits no .xynolog/config.yaml, so declares no site.domain".into(),
        );
    };
    let git_branch = archivist
        .staging
        .current_branch()
        .await
        .map_err(|e| Refusal::from(e.to_string()))?;
    Ok(BrowseKbResult {
        response: KbDescription {
            name: archivist.kb.name.clone(),
            domain,
            git_branch,
        },
    })
}

fn modified(metadata: Option<&std::fs::Metadata>) -> String {
    let at = metadata
        .and_then(|m| m.modified().ok())
        .and_then(|modified| jiff::Timestamp::try_from(modified).ok())
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    format!("{at:.3}")
}

fn name_of(entry: &DirectoryEntry) -> &str {
    match entry {
        DirectoryEntry::FileEntry(file) => &file.name,
        DirectoryEntry::DirEntry(dir) => &dir.name,
    }
}

fn mtime_of(entry: &DirectoryEntry) -> &str {
    match entry {
        DirectoryEntry::FileEntry(file) => &file.mtime,
        DirectoryEntry::DirEntry(dir) => &dir.mtime,
    }
}

/// How many annotations an entry's resource has, to sort by: none for a
/// directory or a file the knowledge base does not track.
fn annotation_count_of(entry: &DirectoryEntry) -> i64 {
    match entry {
        DirectoryEntry::FileEntry(file) => file.annotation_count.unwrap_or(0),
        DirectoryEntry::DirEntry(_) => 0,
    }
}

/// The file entry of a file whose content is a resource the record holds:
/// its view's.
fn tracked_entry(mut untracked: FileEntry, view: &Object) -> Result<FileEntry, Refusal> {
    let resource = &view["resource"];
    let entity_types = resource
        .get("entityTypes")
        .cloned()
        .ok_or_else(|| Refusal::from("a tracked resource holds no entityTypes"))?;
    untracked.tracked = true;
    untracked.resource_id = Some(read_as(resource["@id"].clone(), "a resource's @id")?);
    untracked.entity_types = Some(read_as(entity_types, "a resource's entityTypes")?);
    untracked.annotation_count = Some(annotations_of(view).len() as i64);
    untracked.creator = resource["wasAttributedTo"]
        .get(0)
        .and_then(|a| a.get("@id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(untracked)
}

/// The directories and regular files at a path of the working tree.
pub async fn directory(
    archivist: &Archivist,
    request: &Object,
) -> Result<BrowseDirectoryResult, BrowseDirectoryFailed> {
    let asked = request
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let refuse = |message: &str| BrowseDirectoryFailed {
        code: None,
        message: message.to_owned(),
        details: None,
        path: asked.clone(),
    };
    let relative = Path::new(&asked);
    let mut inside = Vec::new();
    for part in relative.components() {
        match part {
            Component::Normal(name) => inside.push(name),
            Component::CurDir => {}
            Component::ParentDir => {
                if inside.pop().is_none() {
                    return Err(refuse(&archivist_messages_refusals_path_escapes()));
                }
            }
            _ => return Err(refuse(&archivist_messages_refusals_path_escapes())),
        }
    }
    let relative: std::path::PathBuf = inside.iter().collect();
    let dir = archivist.root.join(&relative);
    let entries = tokio::task::block_in_place(|| std::fs::read_dir(&dir));
    let entries = match entries {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(refuse(&archivist_messages_refusals_path_not_found()));
        }
        Err(error) => return Err(refuse(&error.to_string())),
    };
    let sort = request
        .get("sort")
        .and_then(Value::as_str)
        .unwrap_or("name")
        .to_owned();

    // The resources whose content is in this directory, by file.
    let views = tokio::task::block_in_place(|| archivist.record().views.all());
    let tracked = |file: &Path| -> Option<&Object> {
        let uri = archivist.content.uri_of(file)?;
        views
            .iter()
            .filter_map(|(_, view)| view.as_ref())
            .find(|view| {
                primary_representation(view)
                    .and_then(|r| r.get("storageUri"))
                    .and_then(Value::as_str)
                    == Some(&uri)
            })
    };

    let mut listed: Vec<DirectoryEntry> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = relative.join(&name).to_string_lossy().into_owned();
        let metadata = entry.metadata().ok();
        let mtime = modified(metadata.as_ref());
        if kind.is_dir() {
            listed.push(DirectoryEntry::DirEntry(DirEntry {
                r#type: DirEntryType::Dir,
                name,
                path,
                mtime,
            }));
        } else if kind.is_file() {
            let size = i64::try_from(metadata.as_ref().map_or(0, std::fs::Metadata::len))
                .map_err(|_| refuse("a file is larger than an entry's size can say"))?;
            let file = FileEntry {
                r#type: FileEntryType::File,
                name,
                path,
                size,
                mtime,
                tracked: false,
                resource_id: None,
                entity_types: None,
                annotation_count: None,
                creator: None,
            };
            listed.push(DirectoryEntry::FileEntry(match tracked(&entry.path()) {
                Some(view) => {
                    tracked_entry(file, view).map_err(|refusal| refuse(&refusal.message))?
                }
                None => file,
            }));
        }
    }
    match sort.as_str() {
        "mtime" => listed.sort_by(|a, b| mtime_of(b).cmp(mtime_of(a))),
        "annotationCount" => listed.sort_by_key(|e| std::cmp::Reverse(annotation_count_of(e))),
        _ => listed.sort_by(|a, b| dictionary_order(name_of(a), name_of(b))),
    }
    Ok(BrowseDirectoryResult {
        response: BrowseDirectoryResultResponse {
            path: asked,
            entries: listed,
        },
    })
}
