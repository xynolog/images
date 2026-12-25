//! The record as one thing: an append writes the line and changes the views,
//! and a rebuild makes the views what the log says.

use crate::index::UriIndex;
use crate::log::{Appended, Log};
use crate::names::Ways;
use crate::projections::Projections;
use crate::view::{self, Views};
use crate::{Object, RecordError, SYSTEM};
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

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
    /// The streams that could not be rebuilt, each with why.
    pub failed: Vec<(String, String)>,
    /// Lines and directories of the log that were passed over.
    pub notes: Vec<String>,
}

/// An appended event, and what it left to do.
pub struct Recorded {
    /// The stored event.
    pub event: Object,
    /// The paths of the working tree the append changed.
    pub changed: Vec<PathBuf>,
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

    /// Append `event`: to its resource's stream, or to the knowledge base's
    /// own when it names none. The line is written, then the views changed.
    pub fn append(&mut self, event: Object) -> Result<Recorded, RecordError> {
        let stream = event
            .get("resourceId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .unwrap_or(SYSTEM)
            .to_owned();
        let Appended { event, changed } = self.log.append(&stream, event)?;
        if stream == SYSTEM {
            self.projections.apply(&event)?;
        } else {
            let mut view = match self.views.get(&stream)? {
                Some(view) => view,
                None => {
                    let mut earlier = self.log.read(&stream)?.events;
                    earlier.retain(|held| held.get("metadata") != event.get("metadata"));
                    view::build(&stream, &earlier).unwrap_or_else(|| view::empty(&stream))
                }
            };
            let before = view::places(&view);
            view::apply(&mut view, &event);
            self.views.save(&stream, &view)?;
            let after = view::places(&view);
            self.index
                .follow(&stream, &before, &after, &mut Ways::default())?;
        }
        Ok(Recorded { event, changed })
    }

    /// Every event of a resource, oldest first: none for `SYSTEM`, whose
    /// events are no resource's.
    pub fn resource_events(&self, resource_id: &str) -> Result<Vec<Object>, RecordError> {
        if resource_id == SYSTEM {
            return Ok(Vec::new());
        }
        Ok(self.log.read(resource_id)?.events)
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

    /// Make the views and projections what the log says: replay the
    /// knowledge base's own stream, rebuild every resource's view and its
    /// index entries, and delete every view whose resource has no stream.
    pub fn rebuild(&mut self) -> Result<Rebuilt, RecordError> {
        let mut rebuilt = Rebuilt::default();
        self.projections.clear()?;
        let system = self.log.read(SYSTEM)?;
        rebuilt.notes.extend(system.unread);
        for event in &system.events {
            self.projections.apply(event)?;
        }

        self.index.clear()?;
        let mut ways = Ways::default();
        let (streams, notes) = self.log.streams()?;
        rebuilt.notes.extend(notes);
        let mut known: HashSet<String> = HashSet::new();
        for stream in streams {
            known.insert(stream.clone());
            let outcome = (|| -> Result<bool, RecordError> {
                let read = self.log.read(&stream)?;
                rebuilt.notes.extend(read.unread);
                let Some(view) = view::build(&stream, &read.events) else {
                    return Ok(false);
                };
                self.views.save(&stream, &view)?;
                let places = view::places(&view);
                self.index
                    .follow(&stream, &BTreeSet::new(), &places, &mut ways)?;
                Ok(true)
            })();
            match outcome {
                Ok(true) => rebuilt.views += 1,
                Ok(false) => {
                    known.remove(&stream);
                }
                Err(error) => rebuilt.failed.push((stream, error.to_string())),
            }
        }

        for (path, view) in self.views.all() {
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
    use serde_json::json;
    use xynolog::channels::{Channel, FrameEntityTypeAdded, YieldCreated};

    const ALICE: &str = "did:web:kb.example:users:alice";

    fn event(kind: &str, resource_id: Option<&str>, payload: Value) -> Object {
        let mut event = json!({ "type": kind, "userId": ALICE, "version": 1, "payload": payload });
        if let Some(resource_id) = resource_id {
            event["resourceId"] = json!(resource_id);
        }
        event.as_object().expect("an event is an object").clone()
    }

    /// The knowledge base's own stream has events and is no resource's:
    /// nothing is read or viewed of it by a resource's id, before the views
    /// are rebuilt and after.
    #[test]
    fn the_knowledge_bases_own_stream_is_no_resource() {
        let root = std::env::temp_dir().join(format!("xynolog-record-{}", uuid::Uuid::new_v4()));
        let mut record = Record::new(&root, &root.join("state"));
        for event in [
            event(
                FrameEntityTypeAdded::NAME,
                None,
                json!({ "entityType": "Person" }),
            ),
            event(
                YieldCreated::NAME,
                Some("res-1"),
                json!({ "name": "One", "format": "text/plain", "contentChecksum": "ab12" }),
            ),
        ] {
            record.append(event).expect("appended");
        }
        let held = |record: &Record| {
            for id in [SYSTEM, "res-2"] {
                assert_eq!(record.resource_events(id).expect("read"), [], "{id}");
                assert_eq!(record.view(id).expect("read"), None, "{id}");
            }
            assert_eq!(record.resource_events("res-1").expect("read").len(), 1);
            let view = record.view("res-1").expect("read").expect("a view");
            assert_eq!(view["resource"]["name"], "One");
        };
        held(&record);
        let rebuilt = record.rebuild().expect("rebuilt");
        assert_eq!((rebuilt.views, rebuilt.failed), (1, vec![]));
        held(&record);
        assert_eq!(record.log.read(SYSTEM).expect("read").events.len(), 1);
        std::fs::remove_dir_all(&root).expect("the record is deleted");
    }
}
