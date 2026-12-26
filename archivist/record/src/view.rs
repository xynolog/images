//! A resource's view: what the events of its stream add up to.

use crate::index::place_of;
use crate::log::listed;
use crate::shard::shard_path;
use crate::{Object, RecordError, failed, ids, indented, read_object, write_whole};
use serde_json::{Value, json};
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::fs::DirEntry;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use xynolog::channels::{
    Channel, MarkAdded, MarkArchived, MarkBodyUpdated, MarkEntityTagAdded, MarkEntityTagRemoved,
    MarkRemoved, MarkUnarchived, YieldCloned, YieldCreated, YieldMoved, YieldRepresentationAdded,
    YieldRepresentationRemoved, YieldUpdated,
};
use xynolog::service_texts::archivist_layout_view_path;
use xynolog::types::RepresentationRel;
use xynolog_core::spec::spec;

/// The members every view has.
static MEMBERS: LazyLock<Vec<&str>> = LazyLock::new(|| {
    let required = spec().required("ResourceView");
    required.into_iter().map(|(member, _)| member).collect()
});

/// The views of a knowledge base: one file per resource.
pub struct Views {
    state_dir: PathBuf,
}

fn text<'a>(object: &'a Object, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str)
}

/// A value an event may leave out, placed only when it is there.
fn place(into: &mut Object, key: &str, value: Option<&Value>) {
    if let Some(value) = value.filter(|v| !v.is_null()) {
        into.insert(key.into(), value.clone());
    }
}

/// A value that new content states anew: where its event leaves it out, there
/// is none.
fn restate(into: &mut Object, key: &str, value: Option<&Value>) {
    match value.filter(|v| !v.is_null()) {
        Some(value) => {
            into.insert(key.into(), value.clone());
        }
        None => {
            into.shift_remove(key);
        }
    }
}

/// `made`, a thing `event` holds in its payload, with what the event says it
/// was made with. The payload does not say that.
fn made_with(made: &Value, event: &Object) -> Value {
    let mut made = made.clone();
    if let Some(made) = made.as_object_mut() {
        place(made, "instrument", event.get("instrument"));
    }
    made
}

/// Take away an annotation's `body` where it is an empty list. There is no empty
/// list: an annotation with nothing to say has no `body`.
fn drop_empty_body(annotation: &mut Object) {
    let body = annotation.get("body").and_then(Value::as_array);
    if body.is_some_and(Vec::is_empty) {
        annotation.shift_remove("body");
    }
}

/// A view no event has been applied to.
pub fn empty(resource_id: &str) -> Object {
    let mut view = Object::new();
    view.insert(
        "resource".into(),
        json!({
            "@context": "https://schema.org/",
            "@id": resource_id,
            "name": "",
            "representations": [],
            "archived": false,
            "entityTypes": [],
        }),
    );
    view.insert(
        "annotations".into(),
        json!({ "resourceId": resource_id, "annotations": [], "version": 0, "updatedAt": "" }),
    );
    view
}

/// Whether two body items are the same item: the same type and the same
/// source or value, and the same purpose when the one asked for names one.
fn same_item(item: &Value, asked: &Value) -> bool {
    let (Some(item), Some(asked)) = (item.as_object(), asked.as_object()) else {
        return false;
    };
    let Some(kind) = text(asked, "type") else {
        return false;
    };
    if item.get("type") != asked.get("type") {
        return false;
    }
    let identity = if kind == "SpecificResource" {
        "source"
    } else {
        "value"
    };
    if !item.contains_key(identity) || item.get(identity) != asked.get(identity) {
        return false;
    }
    match asked.get("purpose") {
        Some(purpose) => item.get("purpose") == Some(purpose),
        None => true,
    }
}

fn find_item(body: &[Value], asked: Option<&Value>) -> Option<usize> {
    let asked = asked?;
    body.iter().position(|item| same_item(item, asked))
}

/// Adds an item the body does not hold. A reference holds one link: a
/// `SpecificResource` takes the place of the one the body holds, where it
/// was, and any other item is appended.
fn add_item(body: &mut Vec<Value>, item: &Value) {
    let link = |held: &Value| held.get("type").and_then(Value::as_str) == Some("SpecificResource");
    match body.iter().position(link).filter(|_| link(item)) {
        Some(at) => body[at] = item.clone(),
        None => body.push(item.clone()),
    }
}

/// The representations a resource holds.
pub fn held(resource: &Object) -> impl Iterator<Item = &Object> {
    resource
        .get("representations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

fn is_display(representation: &Object) -> bool {
    text(representation, "rel") == Some(RepresentationRel::Display.as_str())
}

/// The display: the representation a resource's content is.
pub fn display(resource: &Object) -> Option<&Object> {
    held(resource).find(|representation| is_display(representation))
}

/// The one representation of `resource` that `chosen` picks, to change.
fn one_of(resource: &mut Object, chosen: impl Fn(&Object) -> bool) -> Option<&mut Object> {
    resource
        .get_mut("representations")?
        .as_array_mut()?
        .iter_mut()
        .filter_map(Value::as_object_mut)
        .find(|representation| chosen(representation))
}

/// The places in the working tree a view's representations are at, each by its
/// path's one URI.
pub fn places(view: &Object) -> BTreeSet<String> {
    view.get("resource")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(held)
        .filter_map(|representation| text(representation, "storageUri"))
        .filter_map(place_of)
        .collect()
}

/// The display a new resource's event makes.
fn representation(event: &Object, payload: &Object) -> Value {
    let mut representation = Object::new();
    place(&mut representation, "mediaType", payload.get("format"));
    place(
        &mut representation,
        "checksum",
        payload.get("contentChecksum"),
    );
    place(
        &mut representation,
        "byteSize",
        payload.get("contentByteSize"),
    );
    representation.insert("rel".into(), json!(RepresentationRel::Display));
    place(&mut representation, "language", payload.get("language"));
    place(&mut representation, "storageUri", payload.get("storageUri"));
    place(&mut representation, "instrument", event.get("instrument"));
    Value::Object(representation)
}

fn representations(resource: &mut Object) -> &mut Vec<Value> {
    let held = resource
        .entry("representations")
        .or_insert_with(|| json!([]));
    if !held.is_array() {
        *held = json!([held.take()]);
    }
    held.as_array_mut().expect("representations is a list")
}

/// The descriptor fields a new resource's event states, for a resource
/// created and for one cloned.
fn begin(resource: &mut Object, event: &Object, payload: &Object) {
    place(resource, "name", payload.get("name"));
    resource.insert(
        "entityTypes".into(),
        payload
            .get("entityTypes")
            .filter(|types| types.is_array())
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    place(resource, "dateCreated", event.get("timestamp"));
}

/// A view's annotations while events are applied to it: each is found by its id,
/// however many there are.
struct Annotations {
    /// In the order they were added, with a gap where one was removed.
    held: Vec<Option<Value>>,
    /// Where in `held` the annotation with an id is.
    places: HashMap<Option<Value>, usize>,
}

impl Annotations {
    fn of(list: Vec<Value>) -> Annotations {
        let mut annotations = Annotations {
            held: Vec::with_capacity(list.len()),
            places: HashMap::with_capacity(list.len()),
        };
        for annotation in list {
            annotations.add(annotation);
        }
        annotations
    }

    /// Add `annotation`, unless one with its id is held.
    fn add(&mut self, annotation: Value) {
        if let Entry::Vacant(place) = self.places.entry(annotation.get("id").cloned()) {
            place.insert(self.held.len());
            self.held.push(Some(annotation));
        }
    }

    fn remove(&mut self, id: Option<&Value>) {
        if let Some(place) = self.places.remove(&id.cloned()) {
            self.held[place] = None;
        }
    }

    fn get_mut(&mut self, id: Option<&Value>) -> Option<&mut Value> {
        self.held[*self.places.get(&id.cloned())?].as_mut()
    }

    fn into_list(self) -> Vec<Value> {
        self.held.into_iter().flatten().collect()
    }
}

/// The list of a view's annotations.
fn listed_annotations(view: &mut Object) -> Option<&mut Vec<Value>> {
    view.get_mut("annotations")?
        .get_mut("annotations")?
        .as_array_mut()
}

/// Apply events of a resource's stream, in their order, to its view.
pub fn apply<'a>(view: &mut Object, events: impl IntoIterator<Item = &'a Object>) {
    let list = listed_annotations(view).map(std::mem::take);
    let mut annotations = list.map(Annotations::of);
    for event in events {
        apply_one(view, annotations.as_mut(), event);
    }
    if let Some(list) = listed_annotations(view)
        && let Some(annotations) = annotations
    {
        *list = annotations.into_list();
    }
}

/// Apply `event` to `view`, whose annotations are `held` while it is.
fn apply_one(view: &mut Object, held: Option<&mut Annotations>, event: &Object) {
    let kind = text(event, "type").unwrap_or_default().to_owned();
    let none = Object::new();
    let payload = event
        .get("payload")
        .and_then(Value::as_object)
        .unwrap_or(&none);
    let timestamp = event.get("timestamp").cloned().unwrap_or(Value::Null);

    if let Some(resource) = view.get_mut("resource").and_then(Value::as_object_mut) {
        match kind.as_str() {
            YieldCreated::NAME => {
                begin(resource, event, payload);
                place(resource, "wasAttributedTo", payload.get("wasAttributedTo"));
                representations(resource).push(representation(event, payload));
                place(resource, "isDraft", payload.get("isDraft"));
                place(
                    resource,
                    "wasDerivedFrom",
                    payload
                        .get("generatedFrom")
                        .and_then(|from| from.get("resourceId")),
                );
                place(resource, "generator", payload.get("generator"));
                place(resource, "originatedFrom", payload.get("originatedFrom"));
                place(resource, "instrument", event.get("instrument"));
            }
            YieldCloned::NAME => {
                begin(resource, event, payload);
                place(
                    resource,
                    "sourceResourceId",
                    payload.get("parentResourceId"),
                );
                place(resource, "wasAttributedTo", payload.get("wasAttributedTo"));
                place(resource, "generator", payload.get("generator"));
                representations(resource).push(representation(event, payload));
                place(resource, "instrument", event.get("instrument"));
            }
            YieldUpdated::NAME => {
                if let Some(display) = one_of(resource, is_display) {
                    place(display, "checksum", payload.get("contentChecksum"));
                    restate(display, "byteSize", payload.get("contentByteSize"));
                    restate(display, "instrument", event.get("instrument"));
                }
                resource.insert("dateModified".into(), timestamp.clone());
            }
            YieldMoved::NAME => {
                let from = text(payload, "fromUri").and_then(place_of);
                if let Some(moved) = one_of(resource, |r| {
                    from.is_some() && text(r, "storageUri").and_then(place_of) == from
                }) {
                    place(moved, "storageUri", payload.get("toUri"));
                }
                resource.insert("dateModified".into(), timestamp.clone());
            }
            YieldRepresentationAdded::NAME => {
                if let Some(added) = payload.get("representation") {
                    let held = representations(resource);
                    if !held
                        .iter()
                        .any(|r| r.get("checksum") == added.get("checksum"))
                    {
                        held.push(made_with(added, event));
                    }
                }
            }
            YieldRepresentationRemoved::NAME => {
                let removed = payload.get("checksum");
                representations(resource).retain(|r| r.get("checksum") != removed);
            }
            MarkArchived::NAME => {
                resource.insert("archived".into(), json!(true));
            }
            MarkUnarchived::NAME => {
                resource.insert("archived".into(), json!(false));
            }
            MarkEntityTagAdded::NAME => {
                if let Some(added) = payload.get("entityType") {
                    let types = resource.entry("entityTypes").or_insert_with(|| json!([]));
                    if let Some(types) = types.as_array_mut()
                        && !types.contains(added)
                    {
                        types.push(added.clone());
                    }
                }
            }
            MarkEntityTagRemoved::NAME => {
                let removed = payload.get("entityType");
                if let Some(types) = resource
                    .get_mut("entityTypes")
                    .and_then(Value::as_array_mut)
                {
                    types.retain(|held| Some(held) != removed);
                }
            }
            _ => {}
        }
    }

    if let Some(annotations) = view.get_mut("annotations").and_then(Value::as_object_mut) {
        if let Some(held) = held {
            match kind.as_str() {
                MarkAdded::NAME => {
                    if let Some(added) = payload.get("annotation") {
                        let mut added = made_with(added, event);
                        if let Some(added) = added.as_object_mut() {
                            drop_empty_body(added);
                        }
                        held.add(added);
                    }
                }
                MarkRemoved::NAME => held.remove(payload.get("annotationId")),
                MarkBodyUpdated::NAME => {
                    if let Some(annotation) = held
                        .get_mut(payload.get("annotationId"))
                        .and_then(Value::as_object_mut)
                    {
                        let body = match annotation.get("body") {
                            Some(Value::Array(items)) => items.clone(),
                            Some(Value::Null) | None => Vec::new(),
                            Some(one) => vec![one.clone()],
                        };
                        let mut body = body;
                        let operations = payload
                            .get("operations")
                            .and_then(Value::as_array)
                            .map(Vec::as_slice)
                            .unwrap_or_default();
                        for operation in operations {
                            match operation.get("op").and_then(Value::as_str) {
                                Some("add") => {
                                    if let Some(item) = operation.get("item")
                                        && find_item(&body, Some(item)).is_none()
                                    {
                                        add_item(&mut body, item);
                                    }
                                }
                                Some("remove") => {
                                    if let Some(at) = find_item(&body, operation.get("item")) {
                                        body.remove(at);
                                    }
                                }
                                Some("replace") => {
                                    if let Some(at) = find_item(&body, operation.get("oldItem"))
                                        && let Some(new) = operation.get("newItem")
                                    {
                                        body[at] = new.clone();
                                    }
                                }
                                _ => {}
                            }
                        }
                        annotation.insert("body".into(), Value::Array(body));
                        drop_empty_body(annotation);
                        annotation.insert("modified".into(), timestamp.clone());
                    }
                }
                _ => {}
            }
        }
        let version = annotations
            .get("version")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        annotations.insert("version".into(), json!(version + 1));
        annotations.insert("updatedAt".into(), timestamp);
    }

    let sequence = event
        .get("metadata")
        .and_then(|m| m.get("sequenceNumber"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let last = view
        .get("lastSequence")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    view.insert("lastSequence".into(), json!(last.max(sequence)));
}

/// The view every event of a stream adds up to, applied in sequence order.
/// None for a stream with no events.
pub fn build(resource_id: &str, events: &[Object]) -> Option<Object> {
    if events.is_empty() {
        return None;
    }
    let mut ordered: Vec<&Object> = events.iter().collect();
    ordered.sort_by_key(|event| {
        event
            .get("metadata")
            .and_then(|m| m.get("sequenceNumber"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    });
    let mut view = empty(resource_id);
    apply(&mut view, ordered);
    Some(view)
}

impl Views {
    pub fn new(state_dir: &Path) -> Views {
        Views {
            state_dir: state_dir.to_path_buf(),
        }
    }

    pub fn path(&self, resource_id: &str) -> Result<PathBuf, RecordError> {
        let id = ids::safe(resource_id)?;
        Ok(self
            .state_dir
            .join(archivist_layout_view_path(&shard_path(id), id)))
    }

    /// A resource's view, or none: when there is no file, and when what is there
    /// cannot be read as a view. That is logged, and left for the next write to
    /// replace. What the view would say, the log does.
    pub fn get(&self, resource_id: &str) -> Result<Option<Object>, RecordError> {
        Ok(read(&self.path(resource_id)?))
    }

    pub fn save(&self, resource_id: &str, view: &Object) -> Result<(), RecordError> {
        write_whole(&self.path(resource_id)?, &indented(view))
    }

    /// Every view file, with the view in it where it can be read. A directory of
    /// them that cannot be listed is a failure: its views would be left out.
    pub fn all(&self) -> Result<Vec<(PathBuf, Option<Object>)>, RecordError> {
        let mut found = Vec::new();
        let mut pending = vec![self.state_dir.join("resources")];
        while let Some(dir) = pending.pop() {
            let mut entries = listed(&dir)?;
            entries.sort_by_key(DirEntry::path);
            for entry in entries {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "json") {
                    let view = read(&path);
                    found.push((path, view));
                } else if !entry
                    .file_type()
                    .map_err(|error| failed("cannot look at", &path, error))?
                    .is_file()
                {
                    pending.push(path);
                }
            }
        }
        Ok(found)
    }
}

/// The view at `path`, or none, as `Views::get` answers it.
fn read(path: &Path) -> Option<Object> {
    let why = match read_object(path) {
        Ok(None) => return None,
        Ok(Some(view)) if MEMBERS.iter().all(|member| view.contains_key(*member)) => {
            return Some(view);
        }
        Ok(Some(_)) => failed("cannot read", path, "it is not a view"),
        Err(why) => why,
    };
    xynolog_logging::error(
        "A view cannot be read, and the event log is read in its place",
        json!({ "component": "archivist", "error": why.to_string() }),
    );
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::a_text_made_by;
    use xynolog::channels::JobCancelled;

    fn link(source: &str, purpose: Option<&str>) -> Value {
        match purpose {
            Some(purpose) => {
                json!({ "type": "SpecificResource", "source": source, "purpose": purpose })
            }
            None => json!({ "type": "SpecificResource", "source": source }),
        }
    }

    fn tag(value: &str) -> Value {
        json!({ "type": "TextualBody", "value": value, "purpose": "tagging" })
    }

    fn event(sequence: u64, kind: &str, payload: Value) -> Object {
        let event = json!({
            "type": kind,
            "payload": payload,
            "timestamp": format!("2026-12-18T00:00:{sequence:02}.000Z"),
            "metadata": { "sequenceNumber": sequence },
        });
        event.as_object().expect("an event is an object").clone()
    }

    fn created(more: Value) -> Object {
        const ALICE: &str = "did:web:kb.example:users:alice";
        let mut payload = a_text_made_by(ALICE, "One");
        for (name, value) in more.as_object().expect("an object") {
            payload[name] = value.clone();
        }
        event(1, YieldCreated::NAME, payload)
    }

    /// `event`, whose sender says they did it with `instrument`.
    fn done_with(instrument: &Value, mut event: Object) -> Object {
        event.insert("instrument".into(), instrument.clone());
        event
    }

    /// A resource shows who made it and what they made it with, whether it was
    /// created or is a copy, and its content shows what it was made with.
    #[test]
    fn a_resource_shows_who_made_it_and_with_what() {
        let pencil = json!([{ "name": "A pencil" }]);
        let mut copied = created(json!({ "parentResourceId": "res-0" }));
        copied["type"] = json!(YieldCloned::NAME);
        for made in [created(json!({})), copied] {
            let kind = &made["type"];
            let view = build("res-1", &[done_with(&pencil, made.clone())]).expect("a view");
            let resource = &view["resource"];
            for member in ["generator", "wasAttributedTo"] {
                let recorded = made["payload"].get(member);
                assert_eq!(resource.get(member), recorded, "{kind}: {member}");
            }
            assert_eq!(resource.get("instrument"), Some(&pencil), "{kind}");
            let display = &resource["representations"][0];
            assert_eq!(display.get("instrument"), Some(&pencil), "{kind}");
        }
    }

    /// New content shows what it was made with, and shows nothing where that
    /// is not said. What the resource was made with stays as it was.
    #[test]
    fn new_content_shows_what_it_was_made_with_and_not_what_the_last_was() {
        let pencil = json!([{ "name": "A pencil" }]);
        let pen = json!([{ "name": "A pen" }]);
        let updated = |sequence| {
            let payload = json!({ "contentChecksum": "cd34", "contentByteSize": 4 });
            event(sequence, YieldUpdated::NAME, payload)
        };
        let events = [
            done_with(&pencil, created(json!({}))),
            done_with(&pen, updated(2)),
            updated(3),
        ];
        for (applied, content) in [(1, Some(&pencil)), (2, Some(&pen)), (3, None)] {
            let view = build("res-1", &events[..applied]).expect("a view");
            let resource = &view["resource"];
            let display = &resource["representations"][0];
            assert_eq!(display.get("instrument"), content, "after {applied}");
            let made = resource.get("instrument");
            assert_eq!(made, Some(&pencil), "after {applied}");
        }
    }

    /// A file added to a resource and an annotation on it each show what they
    /// were made with. What anything else was done with is only in the log.
    #[test]
    fn an_added_file_and_an_annotation_show_what_they_were_made_with() {
        let pencil = json!([{ "name": "A pencil" }]);
        let pen = json!([{ "name": "A pen" }]);
        let file = json!({
            "representation": { "mediaType": "text/html", "checksum": "cd34", "rel": "source" },
        });
        let annotation = json!({ "annotation": { "id": "ann-1", "motivation": "tagging" } });
        let bound = json!({ "annotationId": "ann-1", "operations": add(tag("Animal")) });
        let events = [
            created(json!({})),
            done_with(&pencil, event(2, YieldRepresentationAdded::NAME, file)),
            done_with(&pencil, event(3, MarkAdded::NAME, annotation)),
            done_with(&pen, event(4, MarkBodyUpdated::NAME, bound)),
            done_with(&pen, event(5, MarkArchived::NAME, json!({}))),
        ];
        let view = build("res-1", &events).expect("a view");
        let resource = &view["resource"];
        assert_eq!(resource.get("instrument"), None);
        let files = &resource["representations"];
        assert_eq!(files[0].get("instrument"), None);
        assert_eq!(files[1].get("instrument"), Some(&pencil));
        let annotation = &view["annotations"]["annotations"][0];
        assert_eq!(annotation["body"], json!([tag("Animal")]));
        assert_eq!(annotation.get("instrument"), Some(&pencil));
    }

    /// Where a resource came from is said when it is created, and new content
    /// for it does not change that. One created with nothing said has nothing.
    #[test]
    fn a_resource_keeps_where_it_was_said_to_come_from() {
        let origin = json!({ "address": "https://example.org/one", "learned": "read" });
        let updated = event(
            2,
            YieldUpdated::NAME,
            json!({ "contentChecksum": "cd34", "contentByteSize": 4 }),
        );
        let said = build(
            "res-1",
            &[created(json!({ "originatedFrom": origin })), updated],
        )
        .expect("a view");
        assert_eq!(said["resource"]["originatedFrom"], origin);
        assert_eq!(said["resource"]["representations"][0]["checksum"], "cd34");

        let unsaid = build("res-1", &[created(json!({}))]).expect("a view");
        assert_eq!(unsaid["resource"].get("originatedFrom"), None);
    }

    /// A job's end is in its resource's record, and changes nothing the
    /// resource or its annotations are: only how far the view has read.
    #[test]
    fn a_job_that_ended_changes_only_how_far_the_view_has_read() {
        let before = build("res-1", &[created(json!({}))]).expect("a view");
        let cancelled = event(
            2,
            JobCancelled::NAME,
            json!({ "jobId": "job-1", "jobType": "mark", "requester": "did:web:kb.example:users:alice" }),
        );
        let mut after = before.clone();
        apply(&mut after, [&cancelled]);
        let mut expected = before;
        expected["annotations"]["version"] = json!(2);
        expected["annotations"]["updatedAt"] = cancelled["timestamp"].clone();
        expected["lastSequence"] = json!(2);
        assert_eq!(after, expected);
    }

    /// Annotations are held in the order they were added, each once. One that was
    /// removed is not held, and goes last when it is added again. A view changed
    /// event by event is the one its events add up to.
    #[test]
    fn annotations_are_held_in_the_order_they_were_added() {
        let added = |id: &str, said: &str| {
            let annotation = json!({ "id": id, "motivation": "tagging", "body": [tag(said)] });
            json!({ "annotation": annotation })
        };
        let retagged = |id: &str, said: &str| {
            let operation = json!({ "op": "replace", "oldItem": tag("one"), "newItem": tag(said) });
            json!({ "annotationId": id, "operations": [operation] })
        };
        let removed = |id: &str| json!({ "annotationId": id });
        let steps = [
            (MarkAdded::NAME, added("a", "one"), vec![("a", "one")]),
            (
                MarkAdded::NAME,
                added("b", "one"),
                vec![("a", "one"), ("b", "one")],
            ),
            (
                MarkAdded::NAME,
                added("a", "two"),
                vec![("a", "one"), ("b", "one")],
            ),
            (
                MarkBodyUpdated::NAME,
                retagged("b", "three"),
                vec![("a", "one"), ("b", "three")],
            ),
            (MarkRemoved::NAME, removed("a"), vec![("b", "three")]),
            (MarkRemoved::NAME, removed("a"), vec![("b", "three")]),
            (
                MarkBodyUpdated::NAME,
                retagged("a", "four"),
                vec![("b", "three")],
            ),
            (
                MarkAdded::NAME,
                added("a", "one"),
                vec![("b", "three"), ("a", "one")],
            ),
            (
                MarkBodyUpdated::NAME,
                retagged("a", "five"),
                vec![("b", "three"), ("a", "five")],
            ),
        ];
        let mut events = vec![created(json!({}))];
        let mut changed = build("res-1", &events).expect("a view");
        for (sequence, (kind, payload, expected)) in (2..).zip(steps) {
            events.push(event(sequence, kind, payload));
            apply(&mut changed, events.last());
            let built = build("res-1", &events).expect("a view");
            let annotations = built["annotations"]["annotations"].as_array();
            let held: Vec<_> = annotations
                .expect("a list")
                .iter()
                .map(|held| (held["id"].as_str(), held["body"][0]["value"].as_str()))
                .collect();
            let expected: Vec<_> = expected
                .into_iter()
                .map(|(id, said)| (Some(id), Some(said)))
                .collect();
            assert_eq!(held, expected, "after event {sequence}");
            assert_eq!(changed, built, "after event {sequence}");
        }
    }

    /// The log is only sure to hold a payload that is an object. Those with no id
    /// are one annotation, as those with the same id are.
    #[test]
    fn an_annotation_with_no_id_is_held_once_and_ends_nothing() {
        let kinds = [
            json!({ "motivation": "tagging" }),
            json!("a note"),
            json!(7),
        ];
        let events: Vec<_> = (1..)
            .zip(&kinds)
            .map(|(n, kind)| event(n, MarkAdded::NAME, json!({ "annotation": kind })))
            .collect();
        for first in 0..kinds.len() {
            let view = build("res-1", &events[first..]).expect("a view");
            assert_eq!(view["annotations"]["annotations"], json!([kinds[first]]));
        }
        let removed = event(9, MarkRemoved::NAME, json!({}));
        let view = build("res-1", &[events[0].clone(), removed]).expect("a view");
        assert_eq!(view["annotations"]["annotations"], json!([]));
    }

    /// The body of `ann-1`, where it has one, after it is added with `body` and
    /// then updated by each list of operations in turn.
    fn body_after(body: Option<Value>, updates: &[Value]) -> Option<Value> {
        let mut annotation = json!({ "id": "ann-1", "motivation": "linking" });
        if let Some(body) = body {
            annotation["body"] = body;
        }
        let mut events = vec![event(
            1,
            MarkAdded::NAME,
            json!({ "annotation": annotation }),
        )];
        for (at, operations) in updates.iter().enumerate() {
            events.push(event(
                2 + at as u64,
                MarkBodyUpdated::NAME,
                json!({ "annotationId": "ann-1", "operations": operations }),
            ));
        }
        let view = build("res-1", &events).expect("a stream with events has a view");
        let annotation = &view["annotations"]["annotations"][0];
        annotation.get("body").cloned()
    }

    fn add(item: Value) -> Value {
        json!([{ "op": "add", "item": item }])
    }

    /// Protocol's Archivist suite, "holds one link" (annotations.ml): a link
    /// the body does not hold takes the place of the one it holds, where that
    /// one was; one that names another purpose is not the one held, and one
    /// that names none is; removing the link leaves none.
    #[test]
    fn a_reference_holds_one_link_as_the_suites_rebound_history_says() {
        let identifying = link("res-3", Some("identifying"));
        let mut updates = vec![json!([
            { "op": "add", "item": link("res-2", Some("linking")) },
            { "op": "add", "item": tag("Animal") },
        ])];
        assert_eq!(
            body_after(None, &updates),
            Some(json!([link("res-2", Some("linking")), tag("Animal")])),
            "the body bound"
        );
        updates.push(add(link("res-3", Some("linking"))));
        assert_eq!(
            body_after(None, &updates),
            Some(json!([link("res-3", Some("linking")), tag("Animal")])),
            "the body bound again"
        );
        updates.push(add(identifying.clone()));
        assert_eq!(
            body_after(None, &updates),
            Some(json!([identifying, tag("Animal")])),
            "the body bound to its link for another purpose"
        );
        updates.push(add(link("res-3", None)));
        assert_eq!(
            body_after(None, &updates),
            Some(json!([identifying, tag("Animal")])),
            "the body bound to its link with no purpose"
        );
        updates.push(json!([{ "op": "remove", "item": identifying }]));
        assert_eq!(
            body_after(None, &updates),
            Some(json!([tag("Animal")])),
            "the body unbound"
        );
    }

    #[test]
    fn removing_a_link_a_later_bind_replaced_finds_nothing_and_unbinding_the_later_leaves_none() {
        let replaced = body_after(
            Some(json!([link("res-2", Some("linking"))])),
            &[
                add(link("res-3", Some("linking"))),
                json!([{ "op": "remove", "item": link("res-2", Some("linking")) }]),
            ],
        );
        assert_eq!(replaced, Some(json!([link("res-3", Some("linking"))])));
        let unbound = body_after(
            Some(json!([link("res-2", Some("linking"))])),
            &[
                add(link("res-3", Some("linking"))),
                json!([{ "op": "remove", "item": link("res-3", Some("linking")) }]),
            ],
        );
        assert_eq!(unbound, None);
    }

    #[test]
    fn an_annotation_left_with_nothing_to_say_has_no_body() {
        let held = link("res-2", Some("linking"));
        let remove = |item: &Value| json!([{ "op": "remove", "item": item }]);
        for (said, body, updates) in [
            (
                "its one item removed",
                Some(json!([held])),
                vec![remove(&held)],
            ),
            (
                "its one item, no list, removed",
                Some(held.clone()),
                vec![remove(&held)],
            ),
            ("added with an empty list", Some(json!([])), vec![]),
            ("nothing to remove", None, vec![remove(&held)]),
            ("no operations", None, vec![json!([])]),
            (
                "an empty list and no operations",
                Some(json!([])),
                vec![json!([])],
            ),
            (
                "an item added and removed",
                None,
                vec![add(held.clone()), remove(&held)],
            ),
        ] {
            assert_eq!(body_after(body, &updates), None, "{said}");
        }
    }
}
