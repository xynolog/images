//! Brings a knowledge base's event log to the shape protocol/contract/ARCHIVIST.md gives it: an agent
//! is who somebody is and nothing else, what an act was done with is on its event, and each event that
//! makes something says who made it and who asked. archivist/tools/README.md says how it is run.
//!
//! ```text
//! convert-instruments <the knowledge base's root> [--confirm]
//! ```

#![forbid(unsafe_code)]

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, fchown};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use xynolog::channels::{Channel, MarkAdded, YieldCloned, YieldCreated};
use xynolog::identity::{Kind, kind_of};
use xynolog::service_texts::{
    archivist_layout_event_file_name, archivist_messages_logged_not_an_event_fields_what,
};
use xynolog::types::{AgentSoftwareType, UserId};
use xynolog_archivist_record::agents::attribution;
use xynolog_archivist_record::log::{Log, event_in};
use xynolog_archivist_record::{Object, RecordError, failed};
use xynolog_core::spec::problems;

const CONFIRM: &str = "--confirm";

/// What an agent in an old log says it ran, and the member of an `Instrument` that says the same, in
/// an instrument's order.
const RAN: [(&str, &str); 3] = [
    ("model", "name"),
    ("provider", "provider"),
    ("parameters", "settings"),
];

/// What an old log says of software beside what it ran: which software it was. An instrument has no
/// place for it.
const WHICH: [&str; 4] = ["@type", "@id", "name", "worker"];

/// Where an event that makes something says who made it.
struct Made {
    /// The place in the event, a JSON pointer.
    at: &'static str,
    /// The schema of what is there.
    schema: &'static str,
    /// The members that say it, in the order the Archivist writes them.
    members: [&'static str; 3],
    /// Whether somebody else may have asked its sender for it. Nobody asks for a copy: who sends one is
    /// who made it and who it is for.
    asked_for: bool,
}

fn made_by(kind: &Value) -> Option<Made> {
    let resource = |schema, asked_for| Made {
        at: "/payload",
        schema,
        members: ["generator", "creator", "wasAttributedTo"],
        asked_for,
    };
    match kind.as_str()? {
        YieldCreated::NAME => Some(resource("ResourceCreatedPayload", true)),
        YieldCloned::NAME => Some(resource("ResourceClonedPayload", false)),
        MarkAdded::NAME => Some(Made {
            at: "/payload/annotation",
            schema: "Annotation",
            members: ["creator", "generator", "wasAttributedTo"],
            asked_for: true,
        }),
        _ => None,
    }
}

/// The one agent, or each of a list of them.
fn each(agents: &Value) -> &[Value] {
    match agents {
        Value::Array(agents) => agents,
        agent => std::slice::from_ref(agent),
    }
}

/// Take what `agent` says it ran, as an `Instrument` says it.
fn take_what_it_ran(agent: &mut Object) -> Object {
    RAN.iter()
        .filter_map(|&(was, is)| Some((is.to_owned(), agent.shift_remove(was)?)))
        .collect()
}

/// Whether `event` is an annotation a person sent as their own, with software named as its maker and
/// nothing else said of who made it, or with what. The person made it, and used the software.
fn names_what_they_used(event: &Value, sender: &UserId) -> bool {
    let annotation = &event["payload"]["annotation"];
    let generator = &annotation["generator"];
    let is_software = |did: &Value| did.as_str().map(kind_of) == Some(Kind::Software);
    event["type"] == MarkAdded::NAME
        && event.get("instrument").is_none()
        && annotation.get("instrument").is_none()
        && kind_of(sender) == Kind::Person
        && annotation["creator"]["@id"] == sender.as_str()
        && annotation.get("wasAttributedTo").is_none()
        && generator["@type"] == json!(AgentSoftwareType::Software)
        && generator.get("@id").is_none_or(is_software)
}

/// Move what the event's sender ran from its agent to the event, and name whom the event leaves out.
/// Answers the sender where the event named software they used as the maker, in their place. Refused,
/// with each reason and its place in the event, where the event does not say enough.
fn attribute(event: &mut Value, made: Made) -> Result<Option<UserId>, Vec<String>> {
    let Made {
        at,
        schema,
        members,
        asked_for,
    } = made;
    let sender: UserId =
        xynolog::read_as(event["userId"].clone()).expect("an event says who sent it");
    let they_used_it = names_what_they_used(event, &sender);
    let Some(thing) = event.pointer_mut(at).and_then(Value::as_object_mut) else {
        return Err(vec![format!("{at} is no object")]);
    };
    let mut refused = Vec::new();

    let software = json!(AgentSoftwareType::Software);
    let sender_did = json!(sender);
    let mut ran: Option<(String, Object)> = None;
    if they_used_it && let Some(Value::Object(mut used)) = thing.shift_remove("generator") {
        let place = format!("{at}/generator");
        let said = take_what_it_ran(&mut used);
        for (member, held) in &used {
            if !(WHICH.contains(&member.as_str()) && held.is_string()) {
                refused.push(format!("{place} has a member no rule covers: {member}"));
            }
        }
        ran = (!said.is_empty()).then_some((place, said));
    }
    for member in members {
        let place = format!("{at}/{member}");
        let agents = match thing.get_mut(member) {
            Some(Value::Array(agents)) => agents.as_mut_slice(),
            Some(agent) => std::slice::from_mut(agent),
            None => continue,
        };
        for agent in agents.iter_mut().filter_map(Value::as_object_mut) {
            agent.shift_remove("name");
            if agent.get("@type") != Some(&software) {
                continue;
            }
            let said = take_what_it_ran(agent);
            if said.is_empty() {
                continue;
            }
            if agent.get("@id") != Some(&sender_did) {
                refused.push(format!("{place} says what it ran, and is not the sender"));
                continue;
            }
            match &ran {
                Some((first, before)) if *before != said => {
                    refused.push(format!("{place} says it ran other than {first} says"));
                }
                Some(_) => {}
                None => ran = Some((place.clone(), said)),
            }
        }
    }
    for member in members {
        let Some(held) = thing.get(member) else {
            continue;
        };
        if let Some(problem) = problems(&format!("{schema}/properties/{member}"), held) {
            refused.push(format!(
                "{at}/{member} is not as {schema} has it: {problem}"
            ));
        }
    }
    if !refused.is_empty() {
        return Err(refused);
    }

    let by_a_person = kind_of(&sender) == Kind::Person;
    let requester = match thing.get("creator") {
        _ if !asked_for => sender.to_string(),
        Some(creator) => creator["@id"]
            .as_str()
            .expect("an agent the schema admits has an @id")
            .to_owned(),
        None if by_a_person => sender.to_string(),
        None => {
            return Err(vec![format!(
                "{at}/creator is missing, and software sent the event: nothing says who asked"
            )]);
        }
    };
    let names_a_maker = ["generator", "wasAttributedTo"]
        .iter()
        .any(|member| thing.contains_key(*member));
    if by_a_person && requester != sender.as_str() && !names_a_maker {
        return Err(vec![format!(
            "{at}/creator is not the person who sent it, and nothing else says who made it"
        )]);
    }
    let derived = attribution(&requester, &sender);
    let derived = json!({
        "creator": derived.creator,
        "generator": derived.generator,
        "wasAttributedTo": derived.was_attributed_to,
    });
    let mut next = thing
        .keys()
        .position(|key| members.contains(&key.as_str()))
        .unwrap_or(thing.len());
    for member in members {
        let whom = &derived[member];
        if let Some(place) = thing.keys().position(|key| key == member) {
            if each(&thing[member]) != each(whom) {
                refused.push(format!(
                    "{at}/{member} is not as who sent it and who asked for it are recorded"
                ));
            }
            next = place + 1;
        } else {
            thing.shift_insert(next, member.to_owned(), whom.clone());
            next += 1;
        }
    }
    if !refused.is_empty() {
        return Err(refused);
    }

    let maker = they_used_it.then(|| sender.clone());
    let Some((place, instrument)) = ran else {
        return Ok(maker);
    };
    let event = event.as_object_mut().expect("an event is an object");
    if event.contains_key("instrument") {
        return Err(vec![format!(
            "{place} says what it ran, and the event has an instrument already"
        )]);
    }
    let instrument = json!([instrument]);
    if let Some(problem) = problems("StoredEventResponse/properties/instrument", &instrument) {
        return Err(vec![format!(
            "{place} says what it ran, which makes no instrument: {problem}"
        )]);
    }
    let after_the_sender = event
        .keys()
        .position(|key| key == "userId")
        .expect("the event names its sender")
        + 1;
    event.shift_insert(after_the_sender, "instrument".to_owned(), instrument);
    Ok(maker)
}

/// The place of each agent in `value` that says what it ran. `value` is itself at `at`.
fn that_ran(value: &Value, at: &str) -> Vec<String> {
    let mut places = Vec::new();
    if value.get("@type").is_some() && RAN.iter().any(|(was, _)| value.get(was).is_some()) {
        places.push(at.to_owned());
    }
    match value {
        Value::Object(members) => {
            for (name, member) in members {
                places.extend(that_ran(member, &format!("{at}/{name}")));
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                places.extend(that_ran(item, &format!("{at}/{index}")));
            }
        }
        _ => {}
    }
    places
}

/// `event` in the present shape, which most have already, and its sender where they made the thing
/// and the event named software they used. Refused, with each reason and its place in the event, where
/// no rule here brings it there.
fn converted(event: &Value) -> Result<(Value, Option<UserId>), Vec<String>> {
    let mut converted = event.clone();
    let maker = match made_by(&event["type"]) {
        Some(made) => attribute(&mut converted, made)?,
        None => None,
    };
    let left = that_ran(&converted, "");
    if left.is_empty() {
        return Ok((converted, maker));
    }
    let reason = |place: String| format!("{place} says what it ran, and no rule covers it there");
    Err(left.into_iter().map(reason).collect())
}

/// `maker`, with what `event` says they used, where it says it.
fn with_what_they_used(maker: &UserId, event: &Value) -> String {
    let Some(instrument) = event.pointer("/instrument/0") else {
        return format!("{maker} with no model named");
    };
    let model = &instrument["name"];
    match instrument.get("provider") {
        Some(provider) => format!("{maker} with {model} of {provider}"),
        None => format!("{maker} with {model}"),
    }
}

/// A file of the log that changes.
#[derive(Debug, PartialEq)]
struct Changed {
    path: PathBuf,
    /// How many of its events change.
    events: usize,
    /// All it is to hold.
    bytes: Vec<u8>,
}

impl Changed {
    /// Where what it is to hold is written first. The log has no file of such a name.
    fn beside(&self) -> PathBuf {
        self.path.with_extension("jsonl.new")
    }

    fn write_beside(&self) -> std::io::Result<()> {
        let mut file = File::create(self.beside())?;
        file.write_all(&self.bytes)?;
        let (old, new) = (std::fs::metadata(&self.path)?, file.metadata()?);
        // A container without root's rights sees an owner it does not know as one it may not name.
        if (new.uid(), new.gid()) != (old.uid(), old.gid()) {
            fchown(&file, Some(old.uid()), Some(old.gid()))?;
        }
        file.set_permissions(old.permissions())?;
        file.sync_all()
    }
}

/// What a reading of the whole log found.
#[derive(Debug, Default, PartialEq)]
struct Found {
    events: usize,
    changed: Vec<Changed>,
    /// Each event that named software as the maker of what its sender made, and that sender with what
    /// they used.
    by_sender: Vec<(String, String)>,
    /// Each thing no rule here covers. While there is one, nothing is written.
    refused: Vec<String>,
    /// Each line that is no event, and each directory that is no stream.
    notes: Vec<String>,
}

impl Found {
    /// Take in line `number` of the file at `path`, and answer what it becomes, where it changes.
    fn take_in(&mut self, path: &Path, number: usize, line: &[u8]) -> Option<Vec<u8>> {
        if line.trim_ascii().is_empty() {
            return None;
        }
        let Some(event) = event_in(line) else {
            let note = archivist_messages_logged_not_an_event_fields_what(
                &path.display().to_string(),
                &number.to_string(),
            );
            self.notes.push(note);
            return None;
        };
        self.events += 1;
        let event = Value::Object(event);
        let which = format!(
            "{} line {number}: {} {}",
            path.display(),
            event["type"],
            event["id"]
        );
        let reasons = match converted(&event) {
            Ok((converted, _)) if converted == event => return None,
            Ok((converted, maker)) if event.to_string().as_bytes() == line => {
                if let Some(maker) = maker {
                    let whose = with_what_they_used(&maker, &converted);
                    self.by_sender.push((which, whose));
                }
                return Some(converted.to_string().into_bytes());
            }
            // A member twice, or a number JSON is read to otherwise, would be lost without a word.
            Ok(_) => vec![
                "the line is not the compact JSON the log writes: read and written again, it is other bytes"
                    .to_owned(),
            ],
            Err(reasons) => reasons,
        };
        for reason in reasons {
            self.refused.push(format!("{which}: {reason}"));
        }
        None
    }
}

/// Read the whole log under `root`, and work out what each file that changes is to hold.
fn read(root: &Path) -> Result<Found, RecordError> {
    let log = Log::new(root);
    let streams = log.streams()?;
    if let Some((_, error)) = streams.unread.into_iter().next() {
        return Err(error);
    }
    let mut found = Found {
        notes: streams.notes,
        ..Found::default()
    };
    for stream in &streams.names {
        let dir = log.stream_dir(stream);
        for number in log.files(&dir)? {
            let path = dir.join(archivist_layout_event_file_name(number));
            let held = std::fs::read(&path).map_err(|e| failed("cannot read", &path, e))?;
            let mut events = 0;
            let mut lines = Vec::new();
            for (index, line) in held.split(|byte| *byte == b'\n').enumerate() {
                let becomes = found.take_in(&path, index + 1, line);
                events += usize::from(becomes.is_some());
                lines.push(becomes.unwrap_or_else(|| line.to_vec()));
            }
            if events > 0 {
                found.changed.push(Changed {
                    path,
                    events,
                    bytes: lines.join(&b'\n'),
                });
            }
        }
    }
    Ok(found)
}

/// Write each file that changes. Every one is written whole beside the old one before the first takes
/// an old one's place, and none does unless the log still reads as `found` has it.
fn write(root: &Path, found: &Found) -> Result<(), RecordError> {
    let written = (|| -> Result<(), RecordError> {
        for file in &found.changed {
            file.write_beside()
                .map_err(|e| failed("cannot write", &file.beside(), e))?;
        }
        if read(root)? != *found {
            return Err(RecordError(
                "the log changed while it was read, so something still writes to it".to_owned(),
            ));
        }
        for file in &found.changed {
            std::fs::rename(file.beside(), &file.path)
                .map_err(|e| failed("cannot write", &file.path, e))?;
        }
        Ok(())
    })();
    if written.is_err() {
        for file in &found.changed {
            let _ = std::fs::remove_file(file.beside());
        }
    }
    written
}

/// Read the log under `root`, and once `confirmed` write what changes, unless something is refused.
fn convert(root: &Path, confirmed: bool) -> Result<Found, RecordError> {
    let found = read(root)?;
    if found.events == 0 {
        return Err(RecordError(format!(
            "{} is the root of no knowledge base: its log has no event",
            root.display()
        )));
    }
    if confirmed && found.refused.is_empty() {
        write(root, &found)?;
    }
    Ok(found)
}

/// What the person who ran it is told.
fn report(found: &Found, confirmed: bool) -> String {
    let mut lines = Vec::new();
    for note in &found.notes {
        lines.push(format!("Left as it is: {note}"));
    }
    for refused in &found.refused {
        lines.push(format!("Not converted: {refused}"));
    }
    let mut made = BTreeMap::new();
    for (event, whose) in &found.by_sender {
        lines.push(format!("Its sender made it: {event}: {whose}"));
        *made.entry(whose).or_insert(0) += 1;
    }
    let mut events = 0;
    for file in &found.changed {
        lines.push(format!("Changes {}: {}", file.path.display(), file.events));
        events += file.events;
    }
    for (whose, events) in made {
        lines.push(format!("Made by {whose}: {events}"));
    }
    let outcome = if !found.refused.is_empty() {
        "Nothing is written while an event is not converted."
    } else if found.changed.is_empty() {
        "Nothing has to change."
    } else if confirmed {
        "Written."
    } else {
        "Nothing is written without --confirm."
    };
    lines.push(format!(
        "Events that change: {events} of {}. Files: {}. {outcome}",
        found.events,
        found.changed.len()
    ));
    lines.join("\n")
}

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let (root, confirmed) = match arguments.as_slice() {
        [root] if root != CONFIRM => (root, false),
        [root, confirm] if confirm == CONFIRM => (root, true),
        _ => {
            eprintln!("usage: convert-instruments <the knowledge base's root> [{CONFIRM}]");
            return ExitCode::FAILURE;
        }
    };
    match convert(Path::new(root), confirmed) {
        Ok(found) => {
            println!("{}", report(&found, confirmed));
            if found.refused.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, chown};
    use xynolog::channels::{MarkArchived, MarkBodyUpdated, PERSISTED_EVENT_TYPES};
    use xynolog::service_texts::archivist_layout_streams_resource_directory;
    use xynolog::types::{ResourceId, ResourceView};
    use xynolog_archivist_record::LAYOUT;
    use xynolog_archivist_record::record::Record;
    use xynolog_core::streams::StreamName;

    const ADA: &str = "did:web:kb.example:users:ada";
    const BOB: &str = "did:web:kb.example:users:bob";
    const WORKER: &str = "did:web:kb.example:agents:xynolog-worker";
    const CURATOR: &str = "did:web:kb.example:agents:a-curator";
    /// An agent whose DID is its provider and its model.
    const ENGINE: &str = "did:web:kb.example:agents:ollama:gemma3%3A27b";

    const RESOURCE: &str = "a-resource";
    const OTHER: &str = "another-resource";

    /// What is told of a member that names another than the event's sender and who asked.
    const OTHERWISE: &str = "is not as who sent it and who asked for it are recorded";

    /// Every event that makes something.
    const MAKING: [&str; 3] = [YieldCreated::NAME, YieldCloned::NAME, MarkAdded::NAME];

    /// A knowledge base in a temporary directory, removed when the test ends.
    struct Kb {
        root: PathBuf,
    }

    impl Kb {
        /// One whose log holds the streams of these resources, each a file.
        fn of(streams: &[(&str, &str)]) -> Kb {
            let name = format!("xynolog-convert-{}", uuid::Uuid::new_v4());
            let kb = Kb {
                root: std::env::temp_dir().join(name),
            };
            for (resource, held) in streams {
                put(&kb.file(resource), held.as_bytes());
            }
            kb
        }

        fn file(&self, resource: &str) -> PathBuf {
            Log::new(&self.root)
                .stream_dir(&stream_of(resource))
                .join(archivist_layout_event_file_name(1))
        }

        fn folder(&self) -> PathBuf {
            self.root.join(&LAYOUT.folder)
        }

        fn resources(&self) -> PathBuf {
            self.folder().join(resources())
        }

        fn holds(&self, resource: &str) -> String {
            std::fs::read_to_string(self.file(resource)).expect("the stream's file is read")
        }
    }

    impl Drop for Kb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn stream_of(resource: &str) -> StreamName {
        StreamName::Resource(ResourceId::new(resource).expect("an id"))
    }

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().expect("a file is in a directory"))
            .expect("its directory is made");
        std::fs::write(path, bytes).expect("the file is written");
    }

    /// Every file under `dir`, by its path from there.
    fn files_under(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut found = BTreeMap::new();
        let mut dirs = vec![dir.to_path_buf()];
        while let Some(next) = dirs.pop() {
            for entry in std::fs::read_dir(&next).expect("the directory is listed") {
                let path = entry.expect("the directory is listed").path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    let bytes = std::fs::read(&path).expect("the file is read");
                    let from_there = path.strip_prefix(dir).expect("it is under there");
                    found.insert(from_there.to_path_buf(), bytes);
                }
            }
        }
        found
    }

    fn person(did: &str) -> Value {
        json!({ "@type": "Person", "@id": did })
    }

    fn software(did: &str) -> Value {
        json!({ "@type": "Software", "@id": did })
    }

    /// `thing`, with `more` after its own members.
    fn with(mut thing: Value, more: &Value) -> Value {
        let more = more.as_object().expect("what is added is an object");
        thing
            .as_object_mut()
            .expect("it is added to an object")
            .extend(more.clone());
        thing
    }

    /// The line of a stored event of `kind` that makes something. `instrument` is its member of that
    /// name as the line spells it, or nothing, and `who` the members that say who made the thing.
    fn stored(kind: &str, sender: &str, instrument: &str, who: &Value) -> String {
        let payload = if kind == MarkAdded::NAME {
            let annotation = json!({
                "@context": "http://www.w3.org/ns/anno.jsonld",
                "type": "Annotation",
                "id": "an-annotation",
                "motivation": "highlighting",
                "target": {
                    "source": RESOURCE,
                    "selector": [{ "type": "TextPositionSelector", "start": 0, "end": 3 }],
                },
                "created": "2026-10-06T00:22:25.688Z",
            });
            json!({ "annotation": with(annotation, who) })
        } else {
            let mut resource = json!({
                "name": "A sketch",
                "format": "text/plain",
                "contentChecksum": "ab12",
                "contentByteSize": 4,
                "storageUri": "file://a-sketch.txt",
            });
            if kind == YieldCloned::NAME {
                resource["parentResourceId"] = json!("its-source");
            }
            with(resource, who)
        };
        line(kind, sender, instrument, &payload)
    }

    fn line(kind: &str, sender: &str, instrument: &str, payload: &Value) -> String {
        format!(
            r#"{{"type":"{kind}","resourceId":"{RESOURCE}","userId":"{sender}",{instrument}"version":1,"payload":{payload},"id":"an-event","timestamp":"2026-10-06T00:22:25.688Z","metadata":{{"sequenceNumber":1}}}}"#
        )
    }

    /// The line of an annotation a person made, in the old shape.
    fn convertible() -> String {
        let who = json!({ "creator": person(ADA), "wasAttributedTo": [person(ADA)] });
        stored(MarkAdded::NAME, ADA, "", &who)
    }

    /// A line that says `before` of who made something is converted to one that has `instrument` and
    /// says `after`, and that one stays as it is.
    #[track_caller]
    fn becomes(kind: &str, sender: &str, before: &Value, instrument: &str, after: &Value) {
        let kb = Kb::of(&[(RESOURCE, &stored(kind, sender, "", before))]);
        for (changes, outcome) in [(1, "Written."), (0, "Nothing has to change.")] {
            let found = convert(&kb.root, true).expect("the log is converted");
            assert_eq!(found.refused, Vec::<String>::new());
            assert_eq!(found.changed.len(), changes);
            assert!(report(&found, true).ends_with(outcome), "{changes}");
            assert_eq!(kb.holds(RESOURCE), stored(kind, sender, instrument, after));
        }
    }

    /// Nothing is written of a log that holds `line` after one that could be converted. The report
    /// says where `line` is and `why`, and gives no value of it: each it must not give is `unsaid`.
    #[track_caller]
    fn stops(line: &str, why: &str) {
        let log = format!("{}\n{line}\n", convertible());
        let kb = Kb::of(&[(RESOURCE, &log)]);
        let found = convert(&kb.root, true).expect("the log is read");

        let event = event_in(line.as_bytes()).expect("the line is an event");
        let file = kb.file(RESOURCE);
        let first = format!(
            "{} line 2: {} \"an-event\": {why}",
            file.display(),
            event["type"]
        );
        assert!(
            found.refused.iter().any(|told| told.starts_with(&first)),
            "{first}\nis not in\n{:?}",
            found.refused
        );
        assert!(!report(&found, true).contains("unsaid"), "{line}");
        assert_eq!(found.changed.len(), 1);
        let held = file.strip_prefix(&kb.root).expect("it is under the root");
        assert_eq!(
            files_under(&kb.root),
            BTreeMap::from([(held.to_path_buf(), log.into_bytes())])
        );
    }

    /// Where the shards of the resources' streams are in a knowledge base's folder.
    fn resources() -> PathBuf {
        let shards = PathBuf::from(archivist_layout_streams_resource_directory("", ""));
        let within = shards.strip_prefix(&LAYOUT.folder);
        within
            .expect("they are in the folder")
            .components()
            .collect()
    }

    /// Protocol's own log, which a person wrote. Without its generators it is the old shape of it.
    #[test]
    fn protocols_log_is_converted_to_what_protocol_holds() {
        const GENERATOR: &str =
            r#""generator":{"@type":"Person","@id":"did:web:example.org:test-kb:users:ada"},"#;
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
        let fixture = "conformance/ocaml/archivist/fixtures/typescript-tree/folder";
        let held = files_under(&protocol.join(fixture).join(resources()));
        let kb = Kb::of(&[]);
        let events = kb.resources();
        let mut taken_out = 0;
        for (path, bytes) in &held {
            let text = str::from_utf8(bytes).expect("a log is text");
            taken_out += text.matches(GENERATOR).count();
            let old = text.replace(GENERATOR, "");
            put(&events.join(path), old.as_bytes());
        }
        let found = convert(&kb.root, true).expect("the log is converted");

        assert!(taken_out > 0, "Protocol's log names no generator");
        assert_eq!(found.refused, Vec::<String>::new());
        let changed: usize = found.changed.iter().map(|file| file.events).sum();
        assert_eq!(changed, taken_out);
        assert_eq!(files_under(&events), held);
    }

    #[test]
    fn what_a_worker_ran_becomes_the_instrument_of_what_it_did() {
        let ran = json!({ "provider": "ollama", "model": "gemma3:27b" });
        let old = with(software(WORKER), &ran);
        becomes(
            MarkAdded::NAME,
            WORKER,
            &json!({
                "generator": old,
                "creator": person(ADA),
                "wasAttributedTo": [person(ADA), old],
            }),
            r#""instrument":[{"name":"gemma3:27b","provider":"ollama"}],"#,
            &json!({
                "generator": software(WORKER),
                "creator": person(ADA),
                "wasAttributedTo": [person(ADA), software(WORKER)],
            }),
        );
    }

    #[test]
    fn an_agent_named_by_its_model_keeps_its_did_wherever_it_stands() {
        let old = json!({
            "name": "ollama gemma3:27b",
            "@type": "Software",
            "@id": ENGINE,
            "provider": "ollama",
            "model": "gemma3:27b",
        });
        becomes(
            YieldCreated::NAME,
            ENGINE,
            &json!({ "generator": old, "creator": old, "wasAttributedTo": [old] }),
            r#""instrument":[{"name":"gemma3:27b","provider":"ollama"}],"#,
            &json!({
                "generator": software(ENGINE),
                "creator": software(ENGINE),
                "wasAttributedTo": [software(ENGINE)],
            }),
        );
    }

    /// A copy of the sender's agent that says nothing of what it ran does not disagree with one that
    /// does.
    #[test]
    fn parameters_become_settings_in_the_order_and_the_numbers_they_were_written_in() {
        let ran = json!({
            "model": "gemma3:27b",
            "parameters": { "temperature": 0.7, "maxTokens": 4096, "stop": "", "echo": false },
        });
        becomes(
            YieldCreated::NAME,
            WORKER,
            &json!({
                "generator": with(software(WORKER), &ran),
                "creator": software(WORKER),
                "wasAttributedTo": [with(software(WORKER), &ran)],
            }),
            r#""instrument":[{"name":"gemma3:27b","settings":{"temperature":0.7,"maxTokens":4096,"stop":"","echo":false}}],"#,
            &json!({
                "generator": software(WORKER),
                "creator": software(WORKER),
                "wasAttributedTo": [software(WORKER)],
            }),
        );
    }

    #[test]
    fn what_a_person_made_and_named_nobody_for_names_them() {
        let resource = json!({
            "generator": person(ADA),
            "creator": person(ADA),
            "wasAttributedTo": [person(ADA)],
        });
        let annotation = json!({
            "creator": person(ADA),
            "generator": person(ADA),
            "wasAttributedTo": [person(ADA)],
        });
        for kind in MAKING {
            let after = if kind == MarkAdded::NAME {
                &annotation
            } else {
                &resource
            };
            becomes(kind, ADA, &json!({}), "", after);
        }
    }

    /// As the Archivist recorded what a person made for another, when it stated no person's `generator`.
    #[test]
    fn what_a_person_made_for_another_who_asked_names_both() {
        let (ada, bob) = (person(ADA), person(BOB));
        let before = json!({ "creator": bob, "wasAttributedTo": [bob, ada] });
        becomes(
            YieldCreated::NAME,
            ADA,
            &before,
            "",
            &json!({ "generator": ada, "creator": bob, "wasAttributedTo": [bob, ada] }),
        );
        becomes(
            MarkAdded::NAME,
            ADA,
            &before,
            "",
            &json!({ "creator": bob, "generator": ada, "wasAttributedTo": [bob, ada] }),
        );
        let without_the_sender = json!({ "creator": bob, "wasAttributedTo": [bob] });
        stops(
            &stored(MarkAdded::NAME, ADA, "", &without_the_sender),
            &format!("/payload/annotation/wasAttributedTo {OTHERWISE}"),
        );
    }

    /// The annotation of a person's own event, whose `generator` is the software they used, and `more`.
    fn made_with(more: &Value) -> Value {
        let used = json!({
            "@type": "Software",
            "@id": "did:web:unsaid.example:agents:unsaid",
            "name": "unsaid",
            "worker": "unsaid",
            "provider": "ollama",
            "model": "gemma3:27b",
        });
        json!({ "creator": person(ADA), "generator": with(used, more) })
    }

    #[test]
    fn what_a_person_made_with_software_named_as_its_maker_is_theirs() {
        let annotation = json!({
            "creator": person(ADA),
            "generator": person(ADA),
            "wasAttributedTo": [person(ADA)],
        });
        becomes(
            MarkAdded::NAME,
            ADA,
            &made_with(&json!({})),
            r#""instrument":[{"name":"gemma3:27b","provider":"ollama"}],"#,
            &annotation,
        );
        // One that no DID was ever given to names nobody, and is as little the maker.
        let mut nameless = made_with(&json!({ "parameters": { "temperature": 0.7 } }));
        let generator = nameless["generator"].as_object_mut();
        generator.expect("it is an agent").shift_remove("@id");
        becomes(
            MarkAdded::NAME,
            ADA,
            &nameless,
            r#""instrument":[{"name":"gemma3:27b","provider":"ollama","settings":{"temperature":0.7}}],"#,
            &annotation,
        );
        // Nothing says what this one ran, and nothing is made up for it.
        let who = json!({ "creator": person(ADA), "generator": software(CURATOR) });
        becomes(MarkAdded::NAME, ADA, &who, "", &annotation);
    }

    /// Whoever runs it is told who each such event is given to and what they used, before it is written
    /// and after.
    #[test]
    fn who_made_what_software_was_named_for_is_told_with_what_they_used() {
        let sent_by = |did: &str, used: Value| {
            let who = json!({ "creator": person(did), "generator": used });
            stored(MarkAdded::NAME, did, "", &who)
        };
        let used = made_with(&json!({}))["generator"].clone();
        let of_no_provider = with(software(CURATOR), &json!({ "model": "a-model" }));
        let its_own = json!({
            "creator": person(ADA),
            "generator": with(software(WORKER), &json!({ "model": "gemma3:27b" })),
        });
        let log = [
            convertible(),
            sent_by(ADA, used.clone()),
            sent_by(BOB, of_no_provider),
            sent_by(ADA, used),
            sent_by(ADA, software(CURATOR)),
            stored(MarkAdded::NAME, WORKER, "", &its_own),
        ]
        .join("\n");
        let kb = Kb::of(&[(RESOURCE, &log)]);
        let file = kb.file(RESOURCE).display().to_string();
        let ada = format!(r#"{ADA} with "gemma3:27b" of "ollama""#);
        let bob = format!(r#"{BOB} with "a-model""#);
        let unnamed = format!("{ADA} with no model named");
        let sent = |line: u8, whose: &str| {
            format!(r#"Its sender made it: {file} line {line}: "mark:added" "an-event": {whose}"#)
        };
        for (confirmed, outcome) in [
            (false, "Nothing is written without --confirm."),
            (true, "Written."),
        ] {
            let found = convert(&kb.root, confirmed).expect("the log is read");
            let told = [
                sent(2, &ada),
                sent(3, &bob),
                sent(4, &ada),
                sent(5, &unnamed),
                format!("Changes {file}: 6"),
                format!("Made by {ada}: 2"),
                format!("Made by {unnamed}: 1"),
                format!("Made by {bob}: 1"),
                format!("Events that change: 6 of 6. Files: 1. {outcome}"),
            ];
            assert_eq!(report(&found, confirmed), told.join("\n"));
        }
        let again = convert(&kb.root, true).expect("the log is read");
        assert_eq!(
            report(&again, true),
            "Events that change: 0 of 6. Files: 0. Nothing has to change."
        );
    }

    #[test]
    fn software_named_as_the_maker_in_any_other_way_stops_it() {
        let used = made_with(&json!({}));
        let by = |creator: Value| json!({ "creator": creator, "generator": used["generator"] });
        let made_by = |generator: Value| json!({ "creator": person(ADA), "generator": generator });
        let attributed = |to: Value| with(used.clone(), &json!({ "wasAttributedTo": to }));
        let with_its_own = json!({ "instrument": [{ "name": "unsaid" }] });
        let model = json!({ "model": "unsaid" });
        let mut no_model = used.clone();
        let generator = no_model["generator"].as_object_mut();
        generator.expect("it is an agent").shift_remove("model");

        let another = "says what it ran, and is not the sender";
        let not_an_agent = "is not as Annotation has it: ";
        for (sender, who, why) in [
            (WORKER, by(person(ADA)), another),
            (WORKER, by(software(WORKER)), another),
            (ADA, by(person(BOB)), another),
            (ADA, by(software(WORKER)), another),
            (ADA, json!({ "generator": used["generator"] }), another),
            (ADA, made_by(json!([used["generator"]])), another),
            (ADA, made_by(with(software(BOB), &model)), another),
            (ADA, made_by(with(software("unsaid"), &model)), another),
            (ADA, made_by(with(person(BOB), &model)), not_an_agent),
            (ADA, with(used.clone(), &with_its_own), another),
            (ADA, attributed(json!([person(ADA)])), another),
            (
                ADA,
                attributed(json!([person(ADA), software(CURATOR)])),
                another,
            ),
            (
                ADA,
                made_with(&json!({ "seed": "unsaid" })),
                "has a member no rule covers: seed",
            ),
            (
                ADA,
                made_with(&json!({ "worker": { "seed": "unsaid" } })),
                "has a member no rule covers: worker",
            ),
            (
                ADA,
                no_model,
                "says what it ran, which makes no instrument: ",
            ),
        ] {
            stops(
                &stored(MarkAdded::NAME, sender, "", &who),
                &format!("/payload/annotation/generator {why}"),
            );
        }
        let already = r#""instrument":[{"name":"unsaid"}],"#;
        for (who, why) in [(&used, another), (&made_by(software(CURATOR)), OTHERWISE)] {
            stops(
                &stored(MarkAdded::NAME, ADA, already, who),
                &format!("/payload/annotation/generator {why}"),
            );
        }
        let beside_an_annotation = with(used.clone(), &json!({ "annotation": used }));
        for kind in [YieldCreated::NAME, YieldCloned::NAME] {
            for who in [&used, &beside_an_annotation] {
                stops(
                    &stored(kind, ADA, "", who),
                    &format!("/payload/generator {another}"),
                );
            }
        }
    }

    #[test]
    fn what_software_made_for_a_creator_it_named_names_both() {
        becomes(
            MarkAdded::NAME,
            WORKER,
            &json!({ "creator": person(ADA) }),
            "",
            &json!({
                "creator": person(ADA),
                "generator": software(WORKER),
                "wasAttributedTo": [person(ADA), software(WORKER)],
            }),
        );
    }

    #[test]
    fn the_name_of_an_agent_goes_a_persons_and_softwares_alike() {
        let named = |agent: &Value| with(json!({ "name": "A name" }), agent);
        let worker = named(&software(WORKER));
        for asked in [software(CURATOR), person(ADA)] {
            becomes(
                YieldCreated::NAME,
                WORKER,
                &json!({
                    "generator": worker,
                    "creator": named(&asked),
                    "wasAttributedTo": [named(&asked), worker],
                }),
                "",
                &json!({
                    "generator": software(WORKER),
                    "creator": asked,
                    "wasAttributedTo": [asked, software(WORKER)],
                }),
            );
        }
    }

    #[test]
    fn what_was_run_and_makes_no_instrument_stops_it() {
        for ran in [
            json!({ "provider": "unsaid" }),
            json!({ "parameters": { "temperature": "unsaid" } }),
            json!({ "model": "", "provider": "unsaid" }),
            json!({ "model": "unsaid", "parameters": {} }),
            json!({ "model": "unsaid", "parameters": { "options": { "seed": "unsaid" } } }),
            json!({ "model": "unsaid", "parameters": { "stop": "unsaid".repeat(50) } }),
            json!({ "model": "unsaid", "parameters": { "apiKey": "unsaid" } }),
        ] {
            let who = json!({
                "creator": person(ADA),
                "generator": with(software(WORKER), &ran),
                "wasAttributedTo": [person(ADA), software(WORKER)],
            });
            stops(
                &stored(MarkAdded::NAME, WORKER, "", &who),
                "/payload/annotation/generator says what it ran, which makes no instrument: ",
            );
        }
    }

    #[test]
    fn what_was_run_and_is_said_twice_or_of_another_stops_it() {
        let ran = |model: &str| with(software(WORKER), &json!({ "model": model }));
        let copies = json!({
            "generator": ran("unsaid"),
            "creator": person(ADA),
            "wasAttributedTo": [person(ADA), ran("unsaid too")],
        });
        stops(
            &stored(YieldCreated::NAME, WORKER, "", &copies),
            "/payload/wasAttributedTo says it ran other than /payload/generator says",
        );

        let another = with(software(CURATOR), &json!({ "model": "unsaid" }));
        let anothers = json!({
            "generator": software(WORKER),
            "creator": another,
            "wasAttributedTo": [software(CURATOR), software(WORKER)],
        });
        stops(
            &stored(YieldCreated::NAME, WORKER, "", &anothers),
            "/payload/creator says what it ran, and is not the sender",
        );

        let once = json!({
            "generator": ran("unsaid"),
            "creator": software(WORKER),
            "wasAttributedTo": [software(WORKER)],
        });
        let already = r#""instrument":[{"name":"unsaid"}],"#;
        stops(
            &stored(YieldCreated::NAME, WORKER, already, &once),
            "/payload/generator says what it ran, and the event has an instrument already",
        );

        let item = json!({ "type": "TextualBody", "value": "unsaid", "creator": ran("unsaid") });
        let bound = json!({
            "annotationId": "an-annotation",
            "operations": [{ "op": "add", "item": item }],
        });
        stops(
            &line(MarkBodyUpdated::NAME, WORKER, "", &bound),
            "/payload/operations/0/item/creator says what it ran, and no rule covers it there",
        );
    }

    #[test]
    fn an_agent_the_schema_refuses_stops_it() {
        let ada = |more: Value| with(person(ADA), &more);
        for creator in [
            json!({ "@type": "Organization", "@id": "did:web:unsaid" }),
            json!({ "@type": "Person", "name": "unsaid" }),
            json!([person(ADA)]),
            ada(json!({ "nickname": "unsaid" })),
            ada(json!({ "email": "unsaid" })),
            ada(json!({ "email_sha1": "unsaid" })),
            ada(json!({ "homepage": "unsaid" })),
            ada(json!({ "model": "unsaid" })),
        ] {
            let who = json!({ "creator": creator, "wasAttributedTo": [person(ADA)] });
            stops(
                &stored(MarkAdded::NAME, ADA, "", &who),
                "/payload/annotation/creator is not as Annotation has it: ",
            );
        }
        for kind in [YieldCreated::NAME, YieldCloned::NAME] {
            let who = json!({ "generator": [software(WORKER)], "creator": person(ADA) });
            stops(
                &stored(kind, WORKER, "", &who),
                "/payload/generator is not as Resource",
            );
        }
    }

    #[test]
    fn an_event_that_does_not_say_who_made_it_or_who_asked_stops_it() {
        for kind in MAKING {
            let at = if kind == MarkAdded::NAME {
                "/payload/annotation"
            } else {
                "/payload"
            };
            // Nobody asks for a copy: who sent it is who it is for.
            let copy = kind == YieldCloned::NAME;
            if !copy {
                stops(
                    &stored(kind, WORKER, "", &json!({ "generator": software(WORKER) })),
                    &format!("{at}/creator is missing, and software sent the event"),
                );
            }
            stops(
                &stored(kind, ADA, "", &json!({ "creator": person(BOB) })),
                &if copy {
                    format!("{at}/creator {OTHERWISE}")
                } else {
                    format!("{at}/creator is not the person who sent it")
                },
            );
        }
        stops(
            &line(MarkAdded::NAME, ADA, "", &json!({ "annotation": "unsaid" })),
            "/payload/annotation is no object",
        );
    }

    #[test]
    fn an_event_that_says_otherwise_than_its_sender_and_who_asked_stops_it() {
        let (ada, worker) = (person(ADA), software(WORKER));
        // One DID, and the other kind of agent.
        let (no_person, no_software) = (software(ADA), person(WORKER));
        for (kind, generator, creator, attributed, wrong) in [
            (
                YieldCreated::NAME,
                &software(CURATOR),
                &ada,
                [&ada, &worker],
                "generator",
            ),
            (
                YieldCreated::NAME,
                &worker,
                &ada,
                [&worker, &ada],
                "wasAttributedTo",
            ),
            (
                YieldCreated::NAME,
                &no_software,
                &ada,
                [&ada, &worker],
                "generator",
            ),
            (
                YieldCreated::NAME,
                &worker,
                &no_person,
                [&ada, &worker],
                "creator",
            ),
            (
                YieldCreated::NAME,
                &worker,
                &ada,
                [&ada, &no_software],
                "wasAttributedTo",
            ),
            (YieldCloned::NAME, &worker, &ada, [&ada, &worker], "creator"),
        ] {
            let who = json!({
                "generator": generator,
                "creator": creator,
                "wasAttributedTo": attributed,
            });
            stops(
                &stored(kind, WORKER, "", &who),
                &format!("/payload/{wrong} {OTHERWISE}"),
            );
        }
        let ran = with(no_person, &json!({ "model": "unsaid" }));
        let who = json!({ "generator": ran, "creator": ada });
        stops(
            &stored(YieldCreated::NAME, ADA, "", &who),
            &format!("/payload/generator {OTHERWISE}"),
        );
    }

    #[test]
    fn a_copy_software_made_is_for_the_software_that_sent_it() {
        let who = json!({
            "generator": software(WORKER),
            "creator": software(WORKER),
            "wasAttributedTo": [software(WORKER)],
        });
        becomes(YieldCloned::NAME, WORKER, &json!({}), "", &who);
    }

    #[test]
    fn a_root_that_is_no_knowledge_bases_is_refused() {
        let kb = Kb::of(&[(RESOURCE, &convertible())]);
        for wrong in [kb.folder(), kb.root.join("mistyped")] {
            for confirmed in [false, true] {
                let refused = convert(&wrong, confirmed).expect_err("it has no log");
                let named = wrong.display().to_string();
                assert!(refused.to_string().starts_with(&named), "{refused}");
            }
        }
        assert_eq!(kb.holds(RESOURCE), convertible());
    }

    /// Written again, a line that says a member twice would say it once, and a spaced one would change
    /// throughout.
    #[test]
    fn a_line_that_must_change_and_is_not_spelled_as_the_log_spells_one_stops_it() {
        for respelled in [r#","version":0,"version":1"#, r#", "version": 1"#] {
            stops(
                &convertible().replace(r#","version":1"#, respelled),
                "the line is not the compact JSON the log writes",
            );
        }
    }

    /// Each line but the first is spelled as the log spells none, so one written again would differ.
    #[test]
    fn a_line_that_needs_no_change_stays_byte_for_byte() {
        let present = json!({
            "creator": person(BOB),
            "generator": person(ADA),
            "wasAttributedTo": [person(BOB), person(ADA)],
        });
        let mut kept = vec![
            stored(
                MarkAdded::NAME,
                ADA,
                r#""instrument": [{"name":"a pen"}], "#,
                &present,
            ),
            String::new(),
            " \t".to_owned(),
        ];
        for kind in PERSISTED_EVENT_TYPES {
            if !MAKING.contains(kind) {
                kept.push(format!(
                    r#"{{ "type": "{kind}", "userId": "{ADA}", "version": 1, "payload": {{ "n": 1.50 }}, "id": "an-event", "timestamp": "2026-10-06T00:22:25.688Z", "metadata": {{ "sequenceNumber": 1 }} }}"#
                ));
            }
        }
        // Neither is an event: one says nobody sent it, and one is cut short.
        kept.push(stored(MarkAdded::NAME, "nobody", "", &json!({})));
        kept.push(r#"{"type":"mark:add"#.to_owned());
        let kept = kept.join("\n");
        let kb = Kb::of(&[(RESOURCE, &format!("{}\n{kept}", convertible()))]);
        let no_shard = kb.resources().join("no-shard");
        put(
            &no_shard.join(archivist_layout_event_file_name(1)),
            b"its own",
        );
        let found = convert(&kb.root, true).expect("the log is converted");

        assert_eq!(found.refused, Vec::<String>::new());
        let held = kb.holds(RESOURCE);
        let (first, rest) = held.split_once('\n').expect("the log has its lines");
        assert_ne!(first, convertible());
        assert_eq!(rest, kept);
        let last = held.split('\n').count();
        let file = kb.file(RESOURCE).display().to_string();
        let told = report(&found, true);
        let no_event = |line: usize| {
            archivist_messages_logged_not_an_event_fields_what(&file, &line.to_string())
        };
        for note in [
            no_event(last - 1),
            no_event(last),
            no_shard.display().to_string(),
        ] {
            assert!(told.contains(&format!("Left as it is: {note}")), "{told}");
        }
        let foreign = files_under(&no_shard);
        assert_eq!(foreign.into_values().collect::<Vec<_>>(), [b"its own"]);
    }

    #[test]
    fn only_a_file_that_changes_is_written_and_it_keeps_its_owner_and_mode() {
        let archived = line(MarkArchived::NAME, ADA, "", &json!({}));
        let kb = Kb::of(&[(RESOURCE, &convertible()), (OTHER, &archived)]);
        let there = |stream| std::fs::metadata(kb.file(stream)).expect("the file is there");
        let mode = std::fs::Permissions::from_mode(0o640);
        std::fs::set_permissions(kb.file(RESOURCE), mode).expect("its mode is set");
        // Only root may give a file away. Run by anybody else, this one is the runner's own.
        let _ = chown(kb.file(RESOURCE), Some(1001), Some(1002));
        let owner = (there(RESOURCE).uid(), there(RESOURCE).gid());
        let before = (there(RESOURCE).ino(), there(OTHER).ino());
        convert(&kb.root, true).expect("the log is converted");

        assert_ne!(there(RESOURCE).ino(), before.0);
        assert_eq!(there(RESOURCE).mode() & 0o777, 0o640);
        assert_eq!((there(RESOURCE).uid(), there(RESOURCE).gid()), owner);
        assert_eq!(there(OTHER).ino(), before.1);
    }

    #[test]
    fn without_a_confirmation_it_says_how_much_would_change_and_writes_nothing() {
        let archived = line(MarkArchived::NAME, ADA, "", &json!({}));
        let two_of_three = [convertible(), archived.clone(), convertible()].join("\n");
        let kb = Kb::of(&[(RESOURCE, &two_of_three), (OTHER, &archived)]);
        let before = files_under(&kb.root);
        let found = convert(&kb.root, false).expect("the log is read");

        assert_eq!(files_under(&kb.root), before);
        let changes = format!("Changes {}: 2\n", kb.file(RESOURCE).display());
        let total = "Events that change: 2 of 4. Files: 1. Nothing is written without --confirm.";
        assert_eq!(report(&found, false), changes + total);
    }

    /// As an Archivist that still runs appends to a stream, whether or not a file of it changes.
    #[test]
    fn a_log_that_is_still_written_to_is_left_as_it_is() {
        let archived = line(MarkArchived::NAME, ADA, "", &json!({}));
        for appended_to in [RESOURCE, OTHER] {
            let kb = Kb::of(&[(RESOURCE, &convertible()), (OTHER, &archived)]);
            let found = read(&kb.root).expect("the log is read");
            let event = event_in(archived.as_bytes()).expect("the line is an event");
            Log::new(&kb.root)
                .append(&stream_of(appended_to), vec![event])
                .expect("the event is appended");
            let before = files_under(&kb.root);
            let written = write(&kb.root, &found);

            assert!(written.is_err(), "{appended_to}");
            assert_eq!(files_under(&kb.root), before, "{appended_to}");
        }
    }

    #[test]
    fn a_run_that_was_cut_short_is_finished_by_the_next() {
        let kb = Kb::of(&[(RESOURCE, &convertible()), (OTHER, &convertible())]);
        let found = convert(&kb.root, true).expect("the log is converted");
        let after = files_under(&kb.root);
        // As one stopped before its last file took its place leaves the log.
        let last = found.changed.last().expect("both files change");
        put(&last.path, convertible().as_bytes());
        put(&last.beside(), b"what it is to ho");
        convert(&kb.root, true).expect("the log is converted");

        assert_eq!(files_under(&kb.root), after);
    }

    #[test]
    fn the_views_of_a_converted_log_are_built_and_show_what_each_thing_was_made_with() {
        let ran = json!({ "provider": "ollama", "model": "gemma3:27b" });
        let who = json!({
            "generator": with(software(WORKER), &ran),
            "creator": person(ADA),
            "wasAttributedTo": [person(ADA), with(software(WORKER), &ran)],
        });
        let events = [YieldCreated::NAME, MarkAdded::NAME].map(|k| stored(k, WORKER, "", &who));
        let kb = Kb::of(&[(RESOURCE, &events.join("\n"))]);
        convert(&kb.root, true).expect("the log is converted");
        let mut record = Record::new(&kb.root, &kb.root.join("state"));
        let rebuilt = record.rebuild().expect("the views are rebuilt");

        assert_eq!((rebuilt.views, rebuilt.unread.failed), (1, vec![]));
        let view = record.views.get(RESOURCE).expect("the view is read");
        let view = Value::Object(view.expect("the resource has a view"));
        let view: ResourceView = xynolog::read_as(view).expect("the view is as its schema has it");
        let [annotation] = view.annotations.annotations.as_slice() else {
            panic!("the view holds the one annotation");
        };
        let instrument = json!([{ "name": "gemma3:27b", "provider": "ollama" }]);
        for (generator, made_with) in [
            (&view.resource.generator, &view.resource.instrument),
            (&annotation.generator, &annotation.instrument),
        ] {
            assert_eq!(json!(generator), software(WORKER));
            assert_eq!(json!(made_with), instrument);
        }
    }
}
