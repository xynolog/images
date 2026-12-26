//! The Archivist's state: the record and what stands around it. One lock
//! holds the record, so a command's events for a stream are on the disk, their
//! views changed and their facts queued before the next append is begun.

use crate::anchored::SmeltProgress;
use crate::content::Content;
use crate::locks::Locks;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{OwnedMutexGuard, RwLock};
use xynolog::channels::{Channel, MarkAdded, MarkBodyUpdated, Recorded};
use xynolog::service_texts::{
    archivist_messages_refusals_annotated_resource_not_found,
    archivist_messages_refusals_annotation_not_found, archivist_messages_refusals_call_not_found,
    archivist_messages_refusals_conversation_not_found,
    archivist_messages_refusals_message_not_found, archivist_messages_refusals_resource_not_found,
    archivist_messages_refusals_run_not_found, archivist_messages_refusals_turn_not_found,
};
use xynolog::types::{ArchivistConfig, CommandErrorCode, Instrument, InvalidIdentifier};
use xynolog_archivist_record::kb::Committed;
use xynolog_archivist_record::log::NotAppended;
use xynolog_archivist_record::record::Record;
use xynolog_archivist_record::view;
use xynolog_archivist_record::{Object, RecordError};
use xynolog_archivist_staging::Staging;
use xynolog_core::streams::StreamName;

/// A clone token: the resource it lets its holder copy, and until when.
pub struct CloneToken {
    pub resource_id: String,
    pub expires_at: jiff::Timestamp,
}

pub struct Archivist {
    pub config: ArchivistConfig,
    pub root: PathBuf,
    /// What the knowledge base said of itself at boot.
    pub kb: Committed,
    record: Mutex<Record>,
    /// The resources being given a file, by id: an upload sent again while the
    /// first is recorded waits for it, and a resource gains one file at a time.
    pub resources: Locks,
    /// The conversations being added to, by id: what is sent of one, by command
    /// and by upload, is handled one at a time.
    pub conversations: Locks,
    /// The places in the working tree a file is being stored at or taken into
    /// the record from, each by what all its names have in common. Whoever
    /// holds a resource too has taken the resource before them.
    pub places: Locks,
    /// The working tree's files. Whoever stores one, or takes one into the
    /// record, shares them. An upload that takes its files out again when it is
    /// refused has them alone, from before it stores the first until it can no
    /// longer be refused, so that nobody has recorded one of those it takes
    /// out. Holding their places keeps that for the names we know a place by,
    /// and a disk may have others. Whoever holds a resource, a conversation or
    /// a place too has taken those before the files.
    pub files: RwLock<()>,
    pub content: Content,
    pub staging: Arc<dyn Staging>,
    pub tokens: Mutex<HashMap<String, CloneToken>>,
    pub smelt: SmeltProgress,
    facts: UnboundedSender<Object>,
    /// Events appended and not yet published.
    pub unpublished: Arc<AtomicI64>,
    /// The most a frame on the bus may be, in bytes.
    pub largest_bus_message: usize,
}

/// A command refused, or a read that could not be answered.
#[derive(Debug)]
pub struct Refusal {
    pub message: String,
    pub code: Option<CommandErrorCode>,
}

impl Refusal {
    fn not_found(message: String) -> Refusal {
        Refusal {
            message,
            code: Some(CommandErrorCode::NotFound),
        }
    }

    pub fn resource_not_found() -> Refusal {
        Refusal::not_found(archivist_messages_refusals_resource_not_found())
    }

    /// An annotation asked for on a resource the Archivist holds no view of.
    pub fn annotated_resource_not_found(resource_id: &str) -> Refusal {
        Refusal::not_found(archivist_messages_refusals_annotated_resource_not_found(
            resource_id,
        ))
    }

    pub fn annotation_not_found() -> Refusal {
        Refusal::not_found(archivist_messages_refusals_annotation_not_found())
    }

    /// A conversation that has no turn.
    pub fn conversation_not_found() -> Refusal {
        Refusal::not_found(archivist_messages_refusals_conversation_not_found())
    }

    pub fn run_not_found(run_id: &str) -> Refusal {
        Refusal::not_found(archivist_messages_refusals_run_not_found(run_id))
    }

    pub fn turn_not_found(turn_id: &str) -> Refusal {
        Refusal::not_found(archivist_messages_refusals_turn_not_found(turn_id))
    }

    /// The resource a turn says its message is.
    pub fn message_not_found() -> Refusal {
        Refusal::not_found(archivist_messages_refusals_message_not_found())
    }

    pub fn call_not_found(run_id: &str, call_id: &str) -> Refusal {
        Refusal::not_found(archivist_messages_refusals_call_not_found(run_id, call_id))
    }
}

impl From<String> for Refusal {
    fn from(message: String) -> Refusal {
        Refusal {
            message,
            code: None,
        }
    }
}

impl From<&str> for Refusal {
    fn from(message: &str) -> Refusal {
        Refusal::from(message.to_owned())
    }
}

impl From<RecordError> for Refusal {
    fn from(error: RecordError) -> Refusal {
        Refusal::from(error.to_string())
    }
}

impl From<InvalidIdentifier> for Refusal {
    fn from(error: InvalidIdentifier) -> Refusal {
        Refusal::from(error.to_string())
    }
}

/// `value`, `what` the record holds, read as the type a reply carries it as.
/// One the type does not admit is refused, never patched.
pub fn read_as<T: DeserializeOwned>(value: Value, what: &str) -> Result<T, Refusal> {
    serde_json::from_value(value)
        .map_err(|error| Refusal::from(format!("{what} is not what a reply carries: {error}")))
}

pub fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `payload` as the object an event of `C` holds as its own payload.
pub fn event_payload<C: Recorded>(payload: &C::Event) -> Object
where
    C::Event: Serialize,
{
    let Value::Object(payload) =
        serde_json::to_value(payload).expect("an event's payload serializes")
    else {
        unreachable!("an event's payload is an object")
    };
    payload
}

/// An event of `C`, whose own payload is `payload`, as a command builds one.
pub fn recorded<C: Recorded>(
    resource_id: Option<&str>,
    user: &str,
    instrument: Option<&[Instrument]>,
    payload: &C::Event,
) -> Object
where
    C::Event: Serialize,
{
    event(
        C::NAME,
        resource_id,
        user,
        instrument,
        event_payload::<C>(payload),
    )
}

/// An event as a command builds one: its type, the resource it is about when
/// it is about one, who sent the command, what they say they did it with when
/// they say, and its payload.
pub fn event(
    kind: &str,
    resource_id: Option<&str>,
    user: &str,
    instrument: Option<&[Instrument]>,
    payload: Object,
) -> Object {
    let mut event = Object::new();
    event.insert("type".into(), json!(kind));
    if let Some(resource_id) = resource_id {
        event.insert("resourceId".into(), json!(resource_id));
    }
    event.insert("userId".into(), json!(user));
    if let Some(instrument) = instrument {
        event.insert("instrument".into(), json!(instrument));
    }
    event.insert("version".into(), json!(1));
    event.insert("payload".into(), Value::Object(payload));
    event
}

/// The id of the annotation `event` adds or changes the body of, whose fact
/// carries it.
fn annotation_changed(event: &Object) -> Option<&Value> {
    match event.get("type").and_then(Value::as_str) {
        Some(MarkAdded::NAME) => event["payload"]["annotation"].get("id"),
        Some(MarkBodyUpdated::NAME) => event["payload"].get("annotationId"),
        _ => None,
    }
}

impl Archivist {
    pub fn new(
        config: ArchivistConfig,
        root: PathBuf,
        kb: Committed,
        record: Record,
        staging: Arc<dyn Staging>,
        facts: UnboundedSender<Object>,
        largest_bus_message: usize,
    ) -> Archivist {
        Archivist {
            content: Content::new(&root, staging.clone()),
            config,
            root,
            kb,
            record: Mutex::new(record),
            resources: Locks::default(),
            conversations: Locks::default(),
            places: Locks::default(),
            files: RwLock::new(()),
            staging,
            tokens: Mutex::new(HashMap::new()),
            smelt: SmeltProgress::default(),
            facts,
            unpublished: Arc::new(AtomicI64::new(0)),
            largest_bus_message,
        }
    }

    /// Hold what a command that takes a file into the record names: its
    /// resource, and then the place of its file, as an upload holds them.
    pub async fn hold_named(&self, command: &Object) -> Vec<OwnedMutexGuard<()>> {
        let mut held = Vec::new();
        if let Some(resource_id) = text(command, "resourceId") {
            held.push(self.resources.hold(resource_id).await);
        }
        if let Some(uri) = text(command, "storageUri")
            && let Ok(place) = self.content.place(uri)
        {
            held.push(self.places.hold(place.key()).await);
        }
        held
    }

    /// The record, held: nothing else reads or appends until it is let go.
    pub fn record(&self) -> MutexGuard<'_, Record> {
        locked(&self.record)
    }

    /// Append events of one stream: put them on the disk, change the views,
    /// stage what changed, and queue the fact of each, carrying its annotation
    /// when its type calls for one.
    pub fn append(&self, events: Vec<Object>) -> Result<(), Refusal> {
        tokio::task::block_in_place(|| self.append_to(&mut self.record(), events))
    }

    /// Append an event of the vocabulary or of a principal, unless it says
    /// what its stream said last of the same thing: compared and appended with
    /// the record held once, so that of two alike sent at once, one is
    /// appended. Answers whether it was.
    pub fn append_unless_repeated(&self, event: Object) -> Result<bool, Refusal> {
        tokio::task::block_in_place(|| {
            let mut record = self.record();
            if record.repeats(&event)? {
                return Ok(false);
            }
            self.append_to(&mut record, vec![event])?;
            Ok(true)
        })
    }

    /// Append to the record while it is held. Where the disk may not have what
    /// the log holds the process ends, before anything reads the record again.
    fn append_to(&self, record: &mut Record, events: Vec<Object>) -> Result<(), Refusal> {
        let appended = match record.append(events) {
            Ok(appended) => appended,
            Err(NotAppended::Refused(why)) => return Err(why.into()),
            Err(NotAppended::Unsure(why)) => {
                xynolog_logging::error(
                    "The disk may not have what was written to the event log: the Archivist ends",
                    json!({ "component": "archivist", "error": why.to_string() }),
                );
                std::process::exit(1);
            }
        };
        for path in &appended.changed {
            self.staging.stage(path);
        }
        let annotated = appended
            .events
            .iter()
            .find(|event| annotation_changed(event).is_some())
            .and_then(|event| event.get("resourceId")?.as_str());
        let view = match annotated {
            Some(resource_id) => record.views.get(resource_id)?,
            None => None,
        };
        let annotations = view
            .as_ref()
            .and_then(|view| view["annotations"]["annotations"].as_array());
        for mut fact in appended.events {
            let annotation = annotation_changed(&fact)
                .zip(annotations)
                .and_then(|(id, held)| held.iter().find(|a| a.get("id") == Some(id)));
            if let Some(annotation) = annotation {
                fact.insert("annotation".into(), annotation.clone());
            }
            self.unpublished.fetch_add(1, Ordering::SeqCst);
            let _ = self.facts.send(fact);
        }
        Ok(())
    }

    /// A resource's view as held, or none.
    pub fn held_view(&self, resource_id: &str) -> Result<Option<Object>, Refusal> {
        Ok(tokio::task::block_in_place(|| {
            self.record().views.get(resource_id)
        })?)
    }

    /// Every event of a resource, oldest first.
    pub fn events(&self, resource_id: &str) -> Result<Vec<Object>, Refusal> {
        Ok(tokio::task::block_in_place(|| {
            self.record().resource_events(resource_id)
        })?)
    }

    /// A resource's view as held, or none, and every event of it, oldest
    /// first: read together, for an append that hangs on them.
    pub fn held_to_append(
        &self,
        resource_id: &str,
    ) -> Result<(Option<Object>, Vec<Object>), Refusal> {
        Ok(tokio::task::block_in_place(|| {
            let mut record = self.record();
            let events = record.resource_events_to_append(resource_id)?;
            Ok::<_, RecordError>((record.views.get(resource_id)?, events))
        })?)
    }

    /// A stream's events from sequence `from` on, at most `at_most` of them,
    /// and the sequence number of its last event, read together.
    pub fn events_from(
        &self,
        stream: &StreamName,
        from: u64,
        at_most: usize,
    ) -> Result<(Vec<Object>, u64), Refusal> {
        Ok(tokio::task::block_in_place(|| {
            let record = self.record();
            let read = record.log.read_from(stream, from, at_most)?;
            let last = record.log.last_sequence(stream)?;
            Ok::<_, RecordError>((read.events, last))
        })?)
    }

    /// Every stream of the log that has an event, each with the sequence
    /// number of its last.
    pub fn streams(&self) -> Result<Vec<(StreamName, u64)>, Refusal> {
        Ok(tokio::task::block_in_place(|| {
            let record = self.record();
            let streams = record.log.streams()?;
            if let Some((_, error)) = streams.unread.into_iter().next() {
                return Err(error);
            }
            let mut listed = Vec::new();
            for stream in streams.names {
                match record.log.last_sequence(&stream)? {
                    0 => {}
                    last => listed.push((stream, last)),
                }
            }
            Ok(listed)
        })?)
    }
}

/// A text field of a payload, when it holds one that is not empty.
pub fn text<'a>(payload: &'a Object, key: &str) -> Option<&'a str> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

/// The representations of a view's resource.
pub fn representations(view: &Object) -> impl Iterator<Item = &Object> {
    view.get("resource")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(view::held)
}

/// The display of a view's resource: the representation its content is.
pub fn display(view: &Object) -> Option<&Object> {
    view::display(view.get("resource")?.as_object()?)
}

/// The representation of a view's resource whose bytes have `checksum`: the
/// display, where more than one's do.
pub fn representation_of<'a>(view: &'a Object, checksum: &str) -> Option<&'a Object> {
    display(view)
        .into_iter()
        .chain(representations(view))
        .find(|held| text(held, "checksum") == Some(checksum))
}

#[cfg(test)]
mod tests {
    use super::{Refusal, event};
    use serde_json::json;
    use std::collections::BTreeMap;
    use xynolog::channels::{Channel, MarkRemoved};
    use xynolog::service_tables::archivist_messages;
    use xynolog::types::Instrument;
    use xynolog_archivist_record::Object;

    /// What a sender did it with stands beside who they are. Of one who does
    /// not say, the event says nothing.
    #[test]
    fn an_event_says_what_it_was_done_with_beside_who_did_it() {
        const ALICE: &str = "did:web:kb.example:users:alice";
        let written = |instrument: Option<&[Instrument]>| {
            let mut payload = Object::new();
            payload.insert("annotationId".into(), json!("ann-1"));
            let made = event(MarkRemoved::NAME, Some("res-1"), ALICE, instrument, payload);
            serde_json::to_string(&made).expect("an event serializes")
        };
        assert_eq!(
            written(Some(&[Instrument::new("A pencil")])),
            r#"{"type":"mark:removed","resourceId":"res-1","userId":"did:web:kb.example:users:alice","instrument":[{"name":"A pencil"}],"version":1,"payload":{"annotationId":"ann-1"}}"#
        );
        assert_eq!(
            written(None),
            r#"{"type":"mark:removed","resourceId":"res-1","userId":"did:web:kb.example:users:alice","version":1,"payload":{"annotationId":"ann-1"}}"#
        );
    }

    /// Each refusal that Protocol's table gives a code is made here, in the
    /// table's words and with its code. A row that gains a code fails this
    /// until its refusal carries one.
    #[test]
    fn the_refusals_that_carry_a_code_are_the_table_s() {
        let made = BTreeMap::from([
            ("resource-not-found", Refusal::resource_not_found()),
            (
                "annotated-resource-not-found",
                Refusal::annotated_resource_not_found("{resourceId}"),
            ),
            ("annotation-not-found", Refusal::annotation_not_found()),
            ("conversation-not-found", Refusal::conversation_not_found()),
            ("run-not-found", Refusal::run_not_found("{runId}")),
            ("turn-not-found", Refusal::turn_not_found("{turnId}")),
            ("message-not-found", Refusal::message_not_found()),
            (
                "call-not-found",
                Refusal::call_not_found("{runId}", "{callId}"),
            ),
        ])
        .into_iter()
        .map(|(name, refusal)| (name.to_owned(), (refusal.code, refusal.message)))
        .collect::<BTreeMap<_, _>>();
        let stated = archivist_messages()
            .expect("the table reads")
            .refusals
            .into_iter()
            .filter(|row| row.code.is_some())
            .map(|row| (row.name, (row.code, row.message)))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(made, stated);
    }
}
