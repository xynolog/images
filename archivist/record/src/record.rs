//! The record as one thing: an append writes the line and changes the views,
//! and a rebuild makes the views what the log says.

use crate::index::UriIndex;
use crate::log::{Appended, Log, NotAppended};
use crate::names::Ways;
use crate::projections::Projections;
use crate::view::{self, Views};
use crate::{Object, RecordError};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use xynolog::channels::{Channel, FrameEntityTypeAdded, FrameTagSchemaAdded};
use xynolog::types::ResourceId;
use xynolog_core::streams::{NoStream, StreamName};

pub struct Record {
    pub log: Log,
    pub views: Views,
    pub projections: Projections,
    pub index: UriIndex,
}

/// What a rebuild did.
#[derive(Debug, Default)]
pub struct Rebuilt {
    pub views: usize,
    pub reaped: Vec<PathBuf>,
    /// The streams that could not be replayed, each with why: by its name, or
    /// by its directory where whose it is cannot be told.
    pub failed: Vec<(String, String)>,
    /// Lines and directories of the log that were passed over.
    pub notes: Vec<String>,
}

/// The stream `event` is in, by its type.
fn stream_of(event: &Object) -> Result<StreamName, NoStream> {
    let text = |member: &str| event.get(member).and_then(Value::as_str);
    StreamName::of(
        text("type").unwrap_or_default(),
        text("resourceId"),
        text("userId"),
    )
}

/// What `event` says something of, where its stream holds events of more
/// things than one: an entity type, or a tag schema by its id.
fn subject(event: &Object) -> Option<&Value> {
    let payload = event.get("payload")?;
    match event.get("type")?.as_str()? {
        FrameEntityTypeAdded::NAME => payload.get("entityType"),
        FrameTagSchemaAdded::NAME => payload.get("schema")?.get("id"),
        _ => None,
    }
}

impl Record {
    /// The record of the working tree at `root`, with its views in
    /// `state_dir`.
    pub fn new(root: &Path, state_dir: &Path) -> Record {
        Record {
            log: Log::new(root),
            views: Views::new(state_dir),
            projections: Projections::new(state_dir),
            index: UriIndex::new(root, state_dir),
        }
    }

    /// Append `events`, which are of one stream. They are put on the disk, and
    /// then the views are changed.
    pub fn append(&mut self, events: Vec<Object>) -> Result<Appended, NotAppended> {
        let mut streams = Vec::with_capacity(events.len());
        for event in &events {
            streams.push(stream_of(event).map_err(RecordError::from)?);
        }
        streams.dedup();
        let stream = match streams.as_slice() {
            [] => return Ok(Appended::default()),
            [stream] => stream,
            _ => panic!("events of several streams are not appended together"),
        };
        let appended = self.log.append(stream, events)?;
        if let StreamName::Resource(id) = stream {
            let mut view = match self.views.get(id)? {
                Some(view) => view,
                None => {
                    let mut earlier = self.log.read(stream)?.events;
                    earlier.truncate(earlier.len().saturating_sub(appended.events.len()));
                    view::build(id, &earlier).unwrap_or_else(|| view::empty(id))
                }
            };
            let before = view::places(&view);
            for event in &appended.events {
                view::apply(&mut view, event);
            }
            self.views.save(id, &view)?;
            let after = view::places(&view);
            self.index
                .follow(id, &before, &after, &mut Ways::default())?;
        } else {
            for event in &appended.events {
                self.projections.apply(event)?;
            }
        }
        Ok(appended)
    }

    /// Whether `event`, of the vocabulary or of a principal, says what its
    /// stream said last of the same thing: an entity type that is there, a
    /// tag schema equal to the one under its id, or the name a principal
    /// already has. It would change nothing.
    pub fn repeats(&mut self, event: &Object) -> Result<bool, RecordError> {
        let recorded = self.log.read_to_append(&stream_of(event)?)?.events;
        let last = recorded
            .iter()
            .rev()
            .find(|held| held.get("type") == event.get("type") && subject(held) == subject(event));
        Ok(last.is_some_and(|last| last.get("payload") == event.get("payload")))
    }

    /// Every event of a resource, oldest first.
    pub fn resource_events(&self, resource_id: &str) -> Result<Vec<Object>, RecordError> {
        let id = ResourceId::new(resource_id).map_err(NoStream::from)?;
        Ok(self.log.read(&StreamName::Resource(id))?.events)
    }

    /// Every event of a resource, oldest first, for an append that hangs on
    /// them.
    pub fn resource_events_to_append(
        &mut self,
        resource_id: &str,
    ) -> Result<Vec<Object>, RecordError> {
        let id = ResourceId::new(resource_id).map_err(NoStream::from)?;
        Ok(self.log.read_to_append(&StreamName::Resource(id))?.events)
    }

    /// A resource's view: the one held, or else the one its events add up
    /// to. None for a resource with no events.
    pub fn view(&self, resource_id: &str) -> Result<Option<Object>, RecordError> {
        match self.views.get(resource_id)? {
            Some(view) => Ok(Some(view)),
            None => Ok(view::build(
                resource_id,
                &self.resource_events(resource_id)?,
            )),
        }
    }

    /// The view of every resource that has a view file: the one its events add
    /// up to, where the file cannot be read as one.
    pub fn every_view(&self) -> Result<Vec<Object>, RecordError> {
        let mut views = Vec::new();
        for (path, view) in self.views.all()? {
            // The name of a resource's file is its id. Another file is nobody's.
            let id = path.file_stem().and_then(OsStr::to_str);
            views.extend(match (view, id.map(ResourceId::new)) {
                (Some(view), _) => Some(view),
                (None, Some(Ok(id))) => view::build(&id, &self.resource_events(&id)?),
                (None, _) => None,
            });
        }
        Ok(views)
    }

    /// Make a resource's view and its index entries what `events` add up to.
    /// Answers whether it has a view: with no events it has none.
    fn rebuild_view(
        &mut self,
        id: &ResourceId,
        events: &[Object],
        ways: &mut Ways,
    ) -> Result<bool, RecordError> {
        let Some(view) = view::build(id, events) else {
            return Ok(false);
        };
        self.views.save(id, &view)?;
        self.index
            .follow(id, &BTreeSet::new(), &view::places(&view), ways)?;
        Ok(true)
    }

    /// Make the views and projections what the log says: replay the
    /// vocabulary's stream and every principal's, rebuild every resource's
    /// view and its index entries, and delete every view whose resource has
    /// no stream.
    pub fn rebuild(&mut self) -> Result<Rebuilt, RecordError> {
        let mut rebuilt = Rebuilt::default();
        self.projections.clear()?;
        self.index.clear()?;
        let mut ways = Ways::default();
        let streams = self.log.streams()?;
        rebuilt.notes.extend(streams.notes);
        for (dir, error) in streams.unread {
            let dir = dir.display().to_string();
            rebuilt.failed.push((dir, error.to_string()));
        }
        let mut known: HashSet<String> = HashSet::new();
        for stream in streams.names {
            let outcome = self.log.read(&stream).and_then(|read| {
                rebuilt.notes.extend(read.unread);
                match &stream {
                    StreamName::Resource(id) => self.rebuild_view(id, &read.events, &mut ways),
                    StreamName::Vocabulary | StreamName::Principal(_) => {
                        for event in &read.events {
                            self.projections.apply(event)?;
                        }
                        Ok(false)
                    }
                }
            });
            let viewed = match outcome {
                Ok(viewed) => {
                    rebuilt.views += usize::from(viewed);
                    viewed
                }
                // The view of a resource whose stream fails is kept.
                Err(error) => {
                    rebuilt.failed.push((stream.to_string(), error.to_string()));
                    true
                }
            };
            if viewed && let StreamName::Resource(id) = stream {
                known.insert(id.to_string());
            }
        }

        let held = self.views.all().unwrap_or_else(|error| {
            xynolog_logging::error(
                "The views of resources with no stream were not deleted",
                json!({ "component": "archivist", "error": error.to_string() }),
            );
            Vec::new()
        });
        for (path, view) in held {
            let of = view
                .as_ref()
                .and_then(|view| view.get("resource"))
                .and_then(|resource| resource.get("@id"))
                .and_then(Value::as_str);
            let kept = match of {
                Some(id) => known.contains(id),
                // A file that is not a view is not this pass's to judge.
                None => true,
            };
            if !kept && std::fs::remove_file(&path).is_ok() {
                rebuilt.reaped.push(path);
            }
        }
        Ok(rebuilt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::a_text_made_by;
    use xynolog::channels::{
        MarkAdded, MarkBodyUpdated, MarkEntityTagAdded, PrincipalProfiled, YieldCreated,
    };

    const ALICE: &str = "did:web:kb.example:users:alice%40kb.example";
    const BOB: &str = "did:web:kb.example:users:bob";
    const KB: &str = "did:web:kb.example";

    /// A record of its own for a test, taken away with it.
    struct Kept {
        root: PathBuf,
        record: Record,
    }

    impl Kept {
        fn new() -> Kept {
            let root =
                std::env::temp_dir().join(format!("xynolog-record-{}", uuid::Uuid::new_v4()));
            let record = Record::new(&root, &root.join("state"));
            Kept { root, record }
        }

        fn append(&mut self, event: &Object) {
            self.record
                .append(vec![event.clone()])
                .expect("it is appended");
        }

        /// What a repeat of `event` is taken for.
        fn repeats(&mut self, event: &Object) -> bool {
            self.record.repeats(event).expect("its stream is read")
        }

        fn file(&self, stream: &str) -> PathBuf {
            let stream = stream.parse().expect("a stream's name");
            let first = xynolog::service_texts::archivist_layout_event_file_name(1);
            self.record.log.stream_dir(&stream).join(first)
        }

        /// The view in the file of the resource `id`.
        fn viewed(&self, id: &str) -> Object {
            let view = self.record.views.get(id).expect("an id");
            view.expect("a view is held")
        }

        fn rebuilt(&mut self) -> Rebuilt {
            self.record.rebuild().expect("the views are rebuilt")
        }

        fn projected(&self) -> Value {
            let projections = &self.record.projections;
            json!({
                "types": projections.entity_types().expect("read"),
                "schemas": projections.tag_schemas().expect("read"),
                "names": projections.profiles().expect("read")
                    .iter()
                    .map(|(did, profile)| json!([did, profile["name"]]))
                    .collect::<Vec<_>>(),
            })
        }
    }

    impl Drop for Kept {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn event(kind: &str, sender: &str, resource_id: Option<&str>, payload: Value) -> Object {
        let mut event = json!({ "type": kind, "userId": sender, "version": 1, "payload": payload });
        if let Some(resource_id) = resource_id {
            event["resourceId"] = json!(resource_id);
        }
        event.as_object().expect("an event is an object").clone()
    }

    fn entity_type(sender: &str, tag: &str) -> Object {
        let payload = json!({ "entityType": tag });
        event(FrameEntityTypeAdded::NAME, sender, None, payload)
    }

    fn tag_schema(schema: Value) -> Object {
        let payload = json!({ "schema": schema });
        event(FrameTagSchemaAdded::NAME, ALICE, None, payload)
    }

    fn named(who: &str, name: &str) -> Object {
        event(PrincipalProfiled::NAME, who, None, json!({ "name": name }))
    }

    fn created(id: &str) -> Object {
        event(
            YieldCreated::NAME,
            ALICE,
            Some(id),
            a_text_made_by(ALICE, id),
        )
    }

    #[test]
    fn each_event_is_filed_in_its_own_stream_and_a_rebuild_reads_them_all() {
        let mut kept = Kept::new();
        // Bob is named first, and is second by the bytes of the DIDs.
        for event in [
            entity_type(KB, "Person"),
            created("res-1"),
            named(BOB, "Bob"),
            named(ALICE, "Alice"),
            tag_schema(json!({ "id": "one" })),
            named(ALICE, "Alice A."),
        ] {
            kept.append(&event);
        }
        let alices = format!("principals/{ALICE}");
        let names = |kept: &Kept| -> BTreeSet<String> {
            let streams = kept.record.log.streams().expect("listed");
            assert_eq!((streams.notes.len(), streams.unread.len()), (0, 0));
            streams.names.iter().map(StreamName::to_string).collect()
        };
        assert_eq!(
            names(&kept),
            [
                "resources/res-1",
                "vocabulary",
                &alices,
                &format!("principals/{BOB}")
            ]
            .map(str::to_owned)
            .into()
        );
        for (stream, events) in [("resources/res-1", 1), ("vocabulary", 2), (&alices, 2)] {
            let held = std::fs::read_to_string(kept.file(stream)).expect("its file is read");
            assert_eq!(held.lines().count(), events, "{stream}");
        }
        assert_eq!(kept.record.log.misplaced().expect("looked for"), None);

        let adds_up_to = json!({
            "types": ["Person"],
            "schemas": [{ "id": "one" }],
            "names": [[ALICE, "Alice A."], [BOB, "Bob"]],
        });
        assert_eq!(kept.projected(), adds_up_to);
        let rebuilt = kept.rebuilt();
        assert_eq!((rebuilt.views, rebuilt.failed), (1, vec![]));
        assert_eq!(rebuilt.notes, Vec::<String>::new());
        assert_eq!(kept.projected(), adds_up_to);
    }

    /// A file that is a link to itself cannot be read, whoever asks.
    #[test]
    fn a_stream_that_cannot_be_read_costs_a_rebuild_no_other() {
        let alices = format!("principals/{ALICE}");
        for (broken, left) in [
            (
                "vocabulary",
                json!({ "types": [], "schemas": [], "names": [[ALICE, "Alice"], [BOB, "Bob"]] }),
            ),
            (
                &alices,
                json!({ "types": ["Person"], "schemas": [], "names": [[BOB, "Bob"]] }),
            ),
        ] {
            let mut kept = Kept::new();
            for event in [
                entity_type(KB, "Person"),
                named(ALICE, "Alice"),
                named(BOB, "Bob"),
                created("res-1"),
            ] {
                kept.append(&event);
            }
            let file = kept.file(broken);
            std::fs::remove_file(&file).expect("its file is taken away");
            std::os::unix::fs::symlink(&file, &file).expect("a link to itself is made");

            assert_eq!(kept.record.log.misplaced().expect("looked for"), None);
            let rebuilt = kept.rebuilt();
            assert_eq!(rebuilt.views, 1, "{broken}");
            assert_eq!(rebuilt.failed.len(), 1, "{broken}: {:?}", rebuilt.failed);
            assert_eq!(kept.projected(), left, "{broken}");
        }
    }

    #[test]
    fn an_entity_type_repeats_when_the_vocabulary_holds_it_whoever_adds_it() {
        let mut kept = Kept::new();
        let person = entity_type(KB, "Person");
        assert!(!kept.repeats(&person));
        kept.append(&person);
        kept.append(&entity_type(ALICE, "Place"));
        let mut with_a_pencil = entity_type(ALICE, "Person");
        with_a_pencil.insert("instrument".into(), json!([{ "name": "A pencil" }]));
        assert!(kept.repeats(&person));
        assert!(kept.repeats(&with_a_pencil));
        for other in ["person", "Person ", "Pérson"] {
            assert!(!kept.repeats(&entity_type(KB, other)), "{other}");
        }
    }

    #[test]
    fn a_tag_schema_repeats_when_it_is_equal_to_the_last_under_its_id() {
        let mut kept = Kept::new();
        let read = |schema: &str| tag_schema(serde_json::from_str(schema).expect("JSON"));
        let first = read(r#"{"id":"a","name":"A","tags":[{"name":"x","examples":["1","2"]}]}"#);
        let turned = read(r#"{"tags":[{"examples":["1","2"],"name":"x"}],"name":"A","id":"a"}"#);
        let reordered = read(r#"{"id":"a","name":"A","tags":[{"name":"x","examples":["2","1"]}]}"#);
        assert!(!kept.repeats(&first));
        kept.append(&first);
        kept.append(&read(r#"{"id":"b","name":"A","tags":[]}"#));
        assert!(kept.repeats(&first));
        assert!(kept.repeats(&turned), "the order of members says nothing");
        assert!(!kept.repeats(&reordered), "the order of a list does");
        kept.append(&reordered);
        assert!(kept.repeats(&reordered));
        assert!(!kept.repeats(&first), "another has replaced it");
    }

    #[test]
    fn a_name_repeats_when_it_is_the_last_of_its_own_principal() {
        let mut kept = Kept::new();
        assert!(!kept.repeats(&named(ALICE, "Alice")));
        kept.append(&named(ALICE, "Alice"));
        assert!(kept.repeats(&named(ALICE, "Alice")));
        assert!(!kept.repeats(&named(BOB, "Alice")));
        kept.append(&named(ALICE, "Alice A."));
        assert!(!kept.repeats(&named(ALICE, "Alice")));
    }

    /// The file is put back with part of a line after its last, as a write that
    /// failed leaves it.
    #[test]
    fn an_event_after_one_whose_stream_could_not_be_read_is_on_a_line_of_its_own() {
        let mut kept = Kept::new();
        kept.append(&entity_type(KB, "Person"));
        let file = kept.file("vocabulary");
        let whole = std::fs::read_to_string(&file).expect("its file is read");
        std::fs::remove_file(&file).expect("its file is taken away");
        std::fs::create_dir(&file).expect("a directory is in its place");
        assert!(kept.record.repeats(&entity_type(KB, "Place")).is_err());
        std::fs::remove_dir(&file).expect("the directory is taken away");
        let cut = &whole[..whole.len() / 2];
        std::fs::write(&file, format!("{whole}{cut}")).expect("its file is put back");

        assert!(!kept.repeats(&entity_type(KB, "Place")));
        kept.append(&entity_type(KB, "Place"));
        let held = std::fs::read_to_string(&file).expect("its file is read");
        let lines: Vec<&str> = held.lines().collect();
        assert_eq!((lines.len(), lines[1]), (3, cut));
        assert_eq!(kept.projected()["types"], json!(["Person", "Place"]));
    }

    #[test]
    fn an_event_whose_stream_nobody_can_name_is_refused_and_writes_nothing() {
        let mut kept = Kept::new();
        for refused in [
            named(KB, "The knowledge base"),
            named("ada", "Ada"),
            event(YieldCreated::NAME, ALICE, None, json!({})),
            event(YieldCreated::NAME, ALICE, Some("../../res"), json!({})),
            event("no:such-event", ALICE, Some("res-1"), json!({})),
        ] {
            assert!(kept.record.append(vec![refused]).is_err());
        }
        assert!(!kept.root.exists());
    }

    /// One view held before, and one that is not there and is built first.
    #[test]
    fn a_view_takes_in_every_event_appended_together() {
        let mut kept = Kept::new();
        kept.append(&created("res-1"));
        let tagged = |entity_type: &str| {
            let payload = json!({ "entityType": entity_type });
            event(MarkEntityTagAdded::NAME, ALICE, Some("res-1"), payload)
        };
        for types in [["Person", "Place"], ["Date", "Author"]] {
            let record = &mut kept.record;
            record.append(types.map(tagged).to_vec()).expect("appended");
            let view = record.views.get("res-1").expect("read").expect("a view");
            let events = record.resource_events("res-1").expect("read");
            assert_eq!(Some(&view), view::build("res-1", &events).as_ref());
            assert_eq!(
                view["resource"]["entityTypes"].as_array().map(Vec::len),
                Some(events.len() - 1)
            );
            let state = kept.root.join("state");
            std::fs::remove_dir_all(state).expect("the views are deleted");
        }
    }

    /// The view held is as one written before now left it, with an empty list.
    #[test]
    fn a_rebuild_leaves_an_unlinked_annotation_no_body() {
        let mut kept = Kept::new();
        let link = json!({ "type": "SpecificResource", "source": "res-2", "purpose": "linking" });
        let annotation = json!({
            "id": "ann-1",
            "motivation": "linking",
            "target": { "source": "res-1" },
            "body": [link],
        });
        let unlinked = json!({
            "annotationId": "ann-1",
            "operations": [{ "op": "remove", "item": link }],
        });
        let added = json!({ "annotation": annotation });
        kept.append(&created("res-1"));
        kept.append(&event(MarkAdded::NAME, ALICE, Some("res-1"), added));
        kept.append(&event(
            MarkBodyUpdated::NAME,
            ALICE,
            Some("res-1"),
            unlinked,
        ));
        let mut old = kept.viewed("res-1");
        old["annotations"]["annotations"][0]["body"] = json!([]);
        kept.record
            .views
            .save("res-1", &old)
            .expect("it is written");

        kept.rebuilt();
        let annotation = &kept.viewed("res-1")["annotations"]["annotations"][0];
        assert_eq!(annotation["id"], json!("ann-1"));
        assert_eq!(annotation.get("body"), None);
    }

    /// Put a link to itself where `path` is: nobody can read or list it.
    fn made_unreadable(path: &Path) {
        std::os::unix::fs::symlink(path, path).expect("a link to itself is made");
    }

    #[test]
    fn a_view_that_cannot_be_read_is_built_from_the_log_and_written_again() {
        let mut kept = Kept::new();
        kept.append(&created("res-1"));
        let whole = kept.viewed("res-1");
        let path = kept.record.views.path("res-1").expect("a path");
        std::fs::remove_file(&path).expect("the view is taken away");
        made_unreadable(&path);

        let read = kept.record.view("res-1").expect("the log is read");
        assert_eq!(read.as_ref(), Some(&whole));
        assert_eq!(kept.record.every_view().expect("they are read"), [whole]);

        let payload = json!({ "entityType": "Person" });
        kept.append(&event(
            MarkEntityTagAdded::NAME,
            ALICE,
            Some("res-1"),
            payload,
        ));
        let events = kept.record.resource_events("res-1").expect("read");
        assert_eq!(Some(kept.viewed("res-1")), view::build("res-1", &events));
    }

    /// Only one shard of them cannot be: which views it holds is not known.
    #[test]
    fn views_that_cannot_be_listed_are_a_failure_and_delete_nothing() {
        let mut kept = Kept::new();
        kept.append(&created("res-1"));
        let views = &kept.record.views;
        let mut of_nobody = kept.viewed("res-1");
        of_nobody["resource"]["@id"] = json!("res-2");
        views
            .save("res-2", &of_nobody)
            .expect("a view with no stream is written");
        let path = views.path("res-2").expect("a path");
        let shard = kept.root.join("state/resources/a-shard");
        made_unreadable(&shard);

        assert!(kept.record.every_view().is_err());
        let rebuilt = kept.rebuilt();
        assert_eq!((rebuilt.views, rebuilt.reaped.len()), (1, 0));
        assert!(path.exists());

        std::fs::remove_file(&shard).expect("the link is removed");
        assert_eq!(kept.rebuilt().reaped, [path]);
    }
}
