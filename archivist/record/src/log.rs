//! The event log: a stream of files for each resource, one for the
//! vocabulary and one for each principal, each line a stored event.

use crate::shard::{hashed, shard_path};
use crate::{Object, RecordError, failed};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{DirEntry, File};
use std::io::{BufRead, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use xynolog::service_tables;
use xynolog::service_texts::{
    archivist_layout_event_file_name, archivist_layout_streams_principal_path,
    archivist_layout_streams_resource_path, archivist_messages_logged_not_an_event_fields_what,
};
use xynolog::types::{ArchivistLayout, PrincipalDid, ResourceId};
use xynolog_core::streams::StreamName;

static LAYOUT: LazyLock<ArchivistLayout> = LazyLock::new(|| {
    service_tables::archivist_layout()
        .expect("the SDK embeds the Archivist's layout, and it reads as its type")
});

/// How many lines a file of a stream holds.
static EVENTS_PER_FILE: LazyLock<u64> = LazyLock::new(|| LAYOUT.event_file.max_events);

/// Where a stream stands: its last sequence number, and the file being
/// appended to with how many lines it holds.
struct Position {
    sequence: u64,
    file: u64,
    lines: u64,
}

pub struct Log {
    root: PathBuf,
    positions: HashMap<StreamName, Position>,
}

/// What an append wrote.
pub struct Appended {
    /// The stored event: the event as given, then its id, timestamp and
    /// sequence number.
    pub event: Object,
    /// What is to be staged: the stream's directory when it is new, and the
    /// file appended to.
    pub changed: Vec<PathBuf>,
}

/// A stream as read: its events, oldest first, and a note for each line that
/// was not an event. An event is a JSON object that states its `type`.
pub struct Stream {
    pub events: Vec<Object>,
    pub unread: Vec<String>,
}

/// The streams of the log, as its directories say.
pub struct Streams {
    pub names: Vec<StreamName>,
    /// A note for each directory among them that is none, which is passed
    /// over.
    pub notes: Vec<String>,
    /// Each directory where a principal's stream would be whose events could
    /// not be read, so that whose it is cannot be told, and why.
    pub unread: Vec<(PathBuf, RecordError)>,
}

/// The event a line of the log is, or none.
pub fn event_in(line: &[u8]) -> Option<Object> {
    match serde_json::from_slice(line) {
        Ok(Value::Object(event)) if event.get("type").is_some_and(Value::is_string) => Some(event),
        _ => None,
    }
}

/// The number of the event file named `name`: its digits, when the layout
/// names that number's file so.
fn file_number(name: &str) -> Option<u64> {
    let digits: String = name.chars().filter(char::is_ascii_digit).collect();
    let number = digits.parse().ok()?;
    (archivist_layout_event_file_name(number) == name).then_some(number)
}

/// The principal whose stream begins with `event`: its sender.
fn principal_of(event: &Object) -> Option<StreamName> {
    let did = event.get("userId")?.as_str()?;
    PrincipalDid::new(did).ok().map(StreamName::Principal)
}

fn is_hex(name: &str, digits: usize) -> bool {
    name.len() == digits && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_shard(name: &str) -> bool {
    is_hex(name, 2)
}

/// What a directory holds, and nothing where there is none. A listing that
/// fails part-way is a failure: it never passes for all there is.
fn listed(dir: &Path) -> Result<Vec<DirEntry>, RecordError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(failed("cannot list", dir, error)),
    };
    entries
        .collect::<Result<_, _>>()
        .map_err(|error| failed("cannot list", dir, error))
}

/// Write `line` at the end of the file at `path`, or leave the file as it was.
fn append_line(path: &Path, line: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
    let held = file.metadata()?.len();
    file.write_all(line).inspect_err(|_| {
        // Where this fails too, part of the line is there. The next append
        // ends it.
        let _ = file.set_len(held);
    })
}

/// The time an event is appended: UTC, to the millisecond.
pub fn now() -> String {
    format!("{:.3}", jiff::Timestamp::now())
}

fn sequence_of(event: &Object) -> Option<u64> {
    event.get("metadata")?.get("sequenceNumber")?.as_u64()
}

impl Log {
    pub fn new(root: &Path) -> Log {
        Log {
            root: root.to_path_buf(),
            positions: HashMap::new(),
        }
    }

    /// A stream's directory: a resource's is filed by the shard of its id,
    /// and a principal's by its DID's.
    pub fn stream_dir(&self, stream: &StreamName) -> PathBuf {
        self.root.join(match stream {
            StreamName::Resource(id) => archivist_layout_streams_resource_path(&shard_path(id), id),
            StreamName::Vocabulary => LAYOUT.streams.vocabulary.path.clone(),
            StreamName::Principal(did) => {
                archivist_layout_streams_principal_path(&shard_path(did), &hashed(did))
            }
        })
    }

    /// Where the shards of the resources' streams are, or the principals',
    /// from the path of one with neither a shard nor a name.
    fn shards(&self, path: String) -> PathBuf {
        self.root.join(path).components().collect()
    }

    fn resources(&self) -> PathBuf {
        self.shards(archivist_layout_streams_resource_path("", ""))
    }

    fn principals(&self) -> PathBuf {
        self.shards(archivist_layout_streams_principal_path("", ""))
    }

    /// The files of the stream in `dir`, by number.
    pub fn files(&self, dir: &Path) -> Result<Vec<u64>, RecordError> {
        let mut numbers: Vec<u64> = listed(dir)?
            .iter()
            .filter_map(|entry| file_number(&entry.file_name().to_string_lossy()))
            .collect();
        numbers.sort_unstable();
        Ok(numbers)
    }

    /// The events of one file, and a note for each line that is not one.
    fn read_file(path: &Path, into: &mut Stream) -> Result<(), RecordError> {
        let held = match std::fs::read(path) {
            Ok(held) => held,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(failed("failed to read event log entry", path, error));
            }
        };
        for (index, line) in held.split(|byte| *byte == b'\n').enumerate() {
            if line.trim_ascii().is_empty() {
                continue;
            }
            match event_in(line) {
                Some(event) => into.events.push(event),
                None => into
                    .unread
                    .push(archivist_messages_logged_not_an_event_fields_what(
                        &path.display().to_string(),
                        &(index + 1).to_string(),
                    )),
            }
        }
        Ok(())
    }

    /// Every event of a stream, file by file in file order.
    pub fn read(&self, stream: &StreamName) -> Result<Stream, RecordError> {
        let dir = self.stream_dir(stream);
        let mut read = Stream {
            events: Vec::new(),
            unread: Vec::new(),
        };
        for number in self.files(&dir)? {
            Log::read_file(
                &dir.join(archivist_layout_event_file_name(number)),
                &mut read,
            )?;
        }
        Ok(read)
    }

    /// Every event of a stream, for an append that hangs on them. Where they
    /// cannot be read there is no append, and the next one looks where the
    /// stream stands, as after an append that failed.
    pub fn read_to_append(&mut self, stream: &StreamName) -> Result<Stream, RecordError> {
        let read = self.read(stream);
        if read.is_err() {
            self.positions.remove(stream);
        }
        read
    }

    /// The directories two shards below `base`, where streams would be. One
    /// that is no shard is noted, and not looked in.
    fn sharded(base: &Path, notes: &mut Vec<String>) -> Result<Vec<PathBuf>, RecordError> {
        let dirs = |dir: &Path| -> Result<Vec<(String, PathBuf)>, RecordError> {
            let mut found = Vec::new();
            for entry in listed(dir)? {
                let path = entry.path();
                match std::fs::metadata(&path) {
                    Ok(is) if !is.is_dir() => {}
                    // A link to nothing.
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    // One that cannot be looked at is listed too: reading it
                    // says why.
                    _ => found.push((entry.file_name().to_string_lossy().into_owned(), path)),
                }
            }
            found.sort();
            Ok(found)
        };
        let mut shards =
            |dir: &Path| -> Result<Vec<PathBuf>, RecordError> {
                let (shards, others): (Vec<_>, Vec<_>) =
                    dirs(dir)?.into_iter().partition(|(name, _)| is_shard(name));
                notes.extend(others.iter().map(|(_, other)| {
                    format!("{} is not a shard of the event log", other.display())
                }));
                Ok(shards.into_iter().map(|(_, shard)| shard).collect())
            };
        let mut found = Vec::new();
        for ab in shards(base)? {
            for cd in shards(&ab)? {
                found.extend(dirs(&cd)?.into_iter().map(|(_, dir)| dir));
            }
        }
        Ok(found)
    }

    /// The resource whose stream's directory `dir` is, by the name it has.
    fn resource_at(&self, dir: &Path) -> Option<StreamName> {
        let id = ResourceId::new(dir.file_name()?.to_str()?).ok()?;
        Some(StreamName::Resource(id)).filter(|stream| self.stream_dir(stream) == dir)
    }

    /// The principal whose stream's directory `dir` is, by the first event in
    /// it: its name is a hash, which says nobody's DID.
    fn principal_at(&self, dir: &Path) -> Result<Option<StreamName>, RecordError> {
        let first = self.first_event(dir)?;
        Ok(first
            .as_ref()
            .and_then(principal_of)
            .filter(|stream| self.stream_dir(stream) == dir))
    }

    /// Every stream of the log: the vocabulary's, whether or not it is
    /// begun, and that of each resource and each principal that has one.
    pub fn streams(&self) -> Result<Streams, RecordError> {
        let mut streams = Streams {
            names: vec![StreamName::Vocabulary],
            notes: Vec::new(),
            unread: Vec::new(),
        };
        let none = |dir: &Path| format!("{} is not a stream of the event log", dir.display());
        for dir in Log::sharded(&self.resources(), &mut streams.notes)? {
            match self.resource_at(&dir) {
                Some(stream) => streams.names.push(stream),
                None => streams.notes.push(none(&dir)),
            }
        }
        for dir in Log::sharded(&self.principals(), &mut streams.notes)? {
            match self.principal_at(&dir) {
                Ok(Some(stream)) => streams.names.push(stream),
                Ok(None) => streams.notes.push(none(&dir)),
                Err(error) => streams.unread.push((dir, error)),
            }
        }
        Ok(streams)
    }

    /// Whether `dir` is where a stream is: the vocabulary's, a resource's or
    /// a principal's. In a directory that is filed as a principal's and holds
    /// no event that can be read, nothing says that it is not one: an append
    /// that began the stream, and was cut short, leaves it so.
    fn is_a_streams(&self, dir: &Path) -> bool {
        if dir == self.stream_dir(&StreamName::Vocabulary) || self.resource_at(dir).is_some() {
            return true;
        }
        match self.first_event(dir) {
            Ok(Some(event)) => {
                principal_of(&event).is_some_and(|stream| self.stream_dir(&stream) == dir)
            }
            Ok(None) | Err(_) => {
                let filed: Option<Vec<&str>> = dir
                    .strip_prefix(self.principals())
                    .ok()
                    .and_then(|under| under.iter().map(OsStr::to_str).collect());
                matches!(filed.as_deref(), Some(&[ab, cd, hash])
                    if is_shard(ab) && is_shard(cd) && is_hex(hash, hashed("").len()))
            }
        }
    }

    /// An event file somewhere under `.xynolog/` where no stream is, by its
    /// path in the working tree. Its events are in no view and in no read.
    /// Of several, the first come upon. A link to a directory is not
    /// followed: what it leads to is not in the tree.
    pub fn misplaced(&self) -> Result<Option<String>, RecordError> {
        let mut pending = vec![PathBuf::from(".xynolog")];
        while let Some(path) = pending.pop() {
            let dir = self.root.join(&path);
            let entries = match listed(&dir) {
                Ok(entries) => entries,
                // Reading the stream says why.
                Err(_) if self.is_a_streams(&dir) => continue,
                Err(error) => return Err(error),
            };
            let mut held = None;
            for entry in entries {
                let within = path.join(entry.file_name());
                let kind = entry
                    .file_type()
                    .map_err(|error| failed("cannot look at", &entry.path(), error))?;
                if kind.is_dir() {
                    pending.push(within);
                } else if file_number(&entry.file_name().to_string_lossy()).is_some() {
                    held = Some(within);
                }
            }
            if let Some(file) = held
                && !self.is_a_streams(&dir)
            {
                return Ok(Some(file.display().to_string()));
            }
        }
        Ok(None)
    }

    /// A stream's events from sequence `from` on, in log order, and at most
    /// `at_most` of them. The files before the one that holds `from` are not
    /// read: of each, only the first event is.
    pub fn read_from(
        &self,
        stream: &StreamName,
        from: u64,
        at_most: usize,
    ) -> Result<Stream, RecordError> {
        let dir = self.stream_dir(stream);
        let files = self.files(&dir)?;
        let mut start = 0;
        for (index, &number) in files.iter().enumerate() {
            let first = Log::first_event_of(&dir.join(archivist_layout_event_file_name(number)))?;
            match first.as_ref().and_then(sequence_of) {
                Some(first) if first <= from => start = index,
                Some(_) => break,
                None => {}
            }
        }
        let mut read = Stream {
            events: Vec::new(),
            unread: Vec::new(),
        };
        for &number in &files[start..] {
            Log::read_file(
                &dir.join(archivist_layout_event_file_name(number)),
                &mut read,
            )?;
            read.events
                .retain(|event| sequence_of(event).is_some_and(|sequence| sequence >= from));
            if read.events.len() >= at_most {
                break;
            }
        }
        read.events.truncate(at_most);
        Ok(read)
    }

    /// The first event of the stream in `dir`. None for a stream with none.
    fn first_event(&self, dir: &Path) -> Result<Option<Object>, RecordError> {
        for number in self.files(dir)? {
            let path = dir.join(archivist_layout_event_file_name(number));
            if let Some(event) = Log::first_event_of(&path)? {
                return Ok(Some(event));
            }
        }
        Ok(None)
    }

    /// A file's first event, read no further than that event. None for a
    /// file that holds none.
    fn first_event_of(path: &Path) -> Result<Option<Object>, RecordError> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed("failed to read event log entry", path, error)),
        };
        for line in std::io::BufReader::new(file).split(b'\n') {
            let line =
                line.map_err(|error| failed("failed to read event log entry", path, error))?;
            if let Some(event) = event_in(&line) {
                return Ok(Some(event));
            }
        }
        Ok(None)
    }

    /// The sequence number of a stream's last event: 0 for a stream with none.
    pub fn last_sequence(&self, stream: &StreamName) -> Result<u64, RecordError> {
        if let Some(position) = self.positions.get(stream) {
            return Ok(position.sequence);
        }
        self.last_on_disk(&self.stream_dir(stream))
    }

    /// The last sequence number a stream's files hold: read from its last
    /// file back to the first that holds an event. 0 for none.
    fn last_on_disk(&self, dir: &Path) -> Result<u64, RecordError> {
        for number in self.files(dir)?.into_iter().rev() {
            let mut read = Stream {
                events: Vec::new(),
                unread: Vec::new(),
            };
            Log::read_file(
                &dir.join(archivist_layout_event_file_name(number)),
                &mut read,
            )?;
            if let Some(found) = read.events.iter().filter_map(sequence_of).max() {
                return Ok(found);
            }
        }
        Ok(0)
    }

    /// Where a stream stands on disk: its last event's sequence number, its
    /// last file, and that file's lines. A last file that does not end with
    /// a newline is ended with one, so the next event is a line of its own.
    fn position(&self, dir: &Path) -> Result<Option<Position>, RecordError> {
        let files = self.files(dir)?;
        let Some(&last) = files.last() else {
            return Ok(None);
        };
        let sequence = self.last_on_disk(dir)?;
        let path = dir.join(archivist_layout_event_file_name(last));
        let held =
            std::fs::read(&path).map_err(|e| failed("failed to read event log entry", &path, e))?;
        if !held.is_empty() && !held.ends_with(b"\n") {
            std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .and_then(|mut file| file.write_all(b"\n"))
                .map_err(|e| failed("cannot write", &path, e))?;
        }
        let lines = held
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.trim_ascii().is_empty())
            .count() as u64;
        Ok(Some(Position {
            sequence,
            file: last,
            lines,
        }))
    }

    /// Append `event` to `stream`: give it an id, the time and the stream's
    /// next sequence number, and write it as one line.
    pub fn append(&mut self, stream: &StreamName, event: Object) -> Result<Appended, RecordError> {
        let dir = self.stream_dir(stream);
        let mut changed = Vec::new();
        // Put back once the event is there: after an append that failed, the
        // next one looks where the stream stands.
        let mut position = match self.positions.remove(stream) {
            Some(position) => position,
            None => match self.position(&dir)? {
                Some(found) => found,
                None => {
                    let fresh = !dir.exists();
                    std::fs::create_dir_all(&dir).map_err(|e| failed("cannot create", &dir, e))?;
                    let first = dir.join(archivist_layout_event_file_name(1));
                    File::create_new(&first).map_err(|e| failed("cannot create", &first, e))?;
                    if fresh {
                        changed.push(dir.clone());
                    }
                    Position {
                        sequence: 0,
                        file: 1,
                        lines: 0,
                    }
                }
            },
        };
        if position.lines >= *EVENTS_PER_FILE {
            let next = dir.join(archivist_layout_event_file_name(position.file + 1));
            File::create_new(&next).map_err(|e| failed("cannot create", &next, e))?;
            position.file += 1;
            position.lines = 0;
        }

        let mut stored = event;
        stored.insert("id".into(), json!(uuid::Uuid::new_v4().to_string()));
        stored.insert("timestamp".into(), json!(now()));
        stored.insert(
            "metadata".into(),
            json!({ "sequenceNumber": position.sequence + 1 }),
        );
        let mut line = serde_json::to_string(&stored).expect("a JSON object serializes");
        let path = dir.join(archivist_layout_event_file_name(position.file));
        // One nested too deeply to be read again would be lost once written.
        if event_in(line.as_bytes()).is_none() {
            return Err(failed(
                "cannot append to",
                &path,
                "the event could not be read back",
            ));
        }
        line.push('\n');
        append_line(&path, line.as_bytes()).map_err(|e| failed("cannot append to", &path, e))?;
        position.sequence += 1;
        position.lines += 1;
        self.positions.insert(stream.clone(), position);
        changed.push(path);
        Ok(Appended {
            event: stored,
            changed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{EVENTS_PER_FILE, Log, StreamName, append_line};
    use crate::Object;
    use crate::agents::a_text_made_by;
    use crate::record::Record;
    use serde_json::{Map, json};
    use std::ops::RangeInclusive;
    use std::path::{Path, PathBuf};
    use xynolog::channels::{
        Channel, MarkArchived, MarkUnarchived, PrincipalProfiled, YieldCreated,
    };
    use xynolog::service_texts::{
        archivist_layout_event_file_name, archivist_messages_logged_not_an_event_fields_what,
    };
    use xynolog::types::{PrincipalDid, ResourceId};

    const SOMEBODY: &str = "did:web:example.org:users:somebody";

    /// Where a test's log is, until the test takes it away.
    fn a_place() -> PathBuf {
        std::env::temp_dir().join(format!("xynolog-log-{}", uuid::Uuid::new_v4()))
    }

    /// The stream of the resource `id`.
    fn of(id: &str) -> StreamName {
        StreamName::Resource(ResourceId::new(id).expect("an id"))
    }

    /// An event that says its type and no more.
    fn an_event() -> Object {
        Map::from_iter([("type".to_owned(), json!(MarkArchived::NAME))])
    }

    /// The lines of a file that holds the events of these sequence numbers.
    fn lines(sequences: RangeInclusive<u64>) -> String {
        sequences
            .map(|n| {
                json!({ "type": MarkArchived::NAME, "metadata": { "sequenceNumber": n } })
                    .to_string()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn a_line_is_an_event_only_when_it_states_its_type() {
        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-stream");
        let dir = log.stream_dir(stream);
        std::fs::create_dir_all(&dir).expect("the stream's directory is made");
        let path = dir.join(archivist_layout_event_file_name(1));
        let lines = [
            json!({ "type": MarkArchived::NAME, "metadata": { "sequenceNumber": 1 } }).to_string(),
            String::new(),
            "this line is not JSON".to_owned(),
            json!({ "event": { "type": MarkUnarchived::NAME }, "metadata": { "sequenceNumber": 7 } })
                .to_string(),
            "[1]".to_owned(),
            json!({ "type": 7, "metadata": { "sequenceNumber": 9 } }).to_string(),
        ];
        std::fs::write(&path, lines.join("\n") + "\n").expect("the stream's file is written");

        let read = log.read(stream).expect("the stream is read");
        let mut next = Map::new();
        next.insert("type".into(), json!(MarkUnarchived::NAME));
        let appended = log.append(stream, next);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        let types: Vec<_> = read
            .events
            .iter()
            .map(|event| event["type"].clone())
            .collect();
        assert_eq!(types, [json!(MarkArchived::NAME)]);
        let note = |line: u32| {
            archivist_messages_logged_not_an_event_fields_what(
                &path.display().to_string(),
                &line.to_string(),
            )
        };
        assert_eq!(read.unread, [note(3), note(4), note(5), note(6)]);
        // A line that is not an event gives the stream no sequence number:
        // the next event follows the last one read.
        assert_eq!(
            appended.expect("the event is appended").event["metadata"],
            json!({ "sequenceNumber": 2 })
        );
    }

    #[test]
    fn a_line_cut_short_is_ended_before_the_next_and_costs_no_other() {
        let mut event = an_event();
        event.insert("note".into(), json!("下書き"));
        for (what, letters_first_bytes) in [("between two letters", 0), ("inside a letter", 1)] {
            for restarted in [false, true] {
                let root = a_place();
                let mut log = Log::new(&root);
                let stream = &of("a-stream");
                log.append(stream, event.clone()).expect("it is appended");
                let dir = log.stream_dir(stream);
                let path = dir.join(archivist_layout_event_file_name(1));
                let whole = std::fs::read(&path).expect("the file is read");
                let text = str::from_utf8(&whole).expect("the line is text");
                let cut = text.find('書').expect("the note is in it") + letters_first_bytes;

                // As when the file cannot be cut back, or the process is killed
                // while it writes: part of the line is there.
                std::fs::remove_file(&path).expect("the file is moved away");
                std::os::unix::fs::symlink("/dev/full", &path).expect("a full disk is there");
                let failed = log.append(stream, event.clone()).is_err();
                std::fs::remove_file(&path).expect("the full disk is removed");
                std::fs::write(&path, [&whole, &whole[..cut]].concat()).expect("it is put back");
                if restarted {
                    log = Log::new(&root);
                }
                let appended = log.append(stream, event.clone());
                let read = log.read(stream);
                std::fs::remove_dir_all(&root).expect("the test's directory is removed");

                let what = format!("{what}, restarted: {restarted}");
                assert!(failed, "{what}");
                assert!(appended.is_ok(), "{what}");
                let read = read.expect("the stream is read");
                let sequences: Vec<_> = read.events.iter().map(super::sequence_of).collect();
                assert_eq!(sequences, [Some(1), Some(2)], "{what}");
                assert_eq!(read.unread.len(), 1, "{what}");
            }
        }
    }

    /// Run again in a process whose files may grow to a few KiB and no more: a
    /// write past that ends part-way and fails, as on a disk that fills.
    #[test]
    fn a_line_that_cannot_be_written_whole_leaves_the_file_as_it_was() {
        const AGAIN: &str = "in-a-process-of-small-files";
        if !std::env::args().any(|argument| argument == AGAIN) {
            let ran = std::process::Command::new("sh")
                .args(["-c", r#"trap '' XFSZ; ulimit -f 8; exec "$0" "$@""#])
                .arg(std::env::current_exe().expect("this program"))
                .args([
                    "--exact",
                    "log::tests::a_line_that_cannot_be_written_whole_leaves_the_file_as_it_was",
                    AGAIN,
                ])
                .output()
                .expect("this program runs");
            let wrote = String::from_utf8_lossy(&ran.stdout);
            assert!(
                ran.status.success() && wrote.contains("1 passed"),
                "{wrote}"
            );
            return;
        }
        let path = a_place();
        std::fs::write(&path, "held\n").expect("the file is written");
        let wrote = append_line(&path, &[b'x'; 10_000]);
        let left = std::fs::read(&path);
        std::fs::remove_file(&path).expect("the test's file is removed");

        assert!(wrote.is_err(), "the file grew past what it may");
        assert_eq!(left.expect("the file is read"), b"held\n");
    }

    #[test]
    fn an_append_whose_file_is_gone_is_refused_and_does_not_begin_it_again() {
        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-stream");
        log.append(stream, an_event()).expect("it is appended");
        let dir = log.stream_dir(stream);
        let path = dir.join(archivist_layout_event_file_name(1));
        std::fs::remove_file(&path).expect("the file is taken away");
        let refused = log.append(stream, an_event()).is_err();
        let begun = path.exists();
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert!(refused);
        assert!(!begun);
    }

    #[test]
    fn an_event_that_could_not_be_read_back_is_refused() {
        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-stream");
        let mut deep = an_event();
        let nested = (0..127).fold(json!(1), |inner, _| json!([inner]));
        deep.insert("payload".into(), nested);
        let refused = log.append(stream, deep).is_err();
        let appended = log.append(stream, an_event());
        let read = log.read(stream);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert!(refused);
        assert_eq!(
            appended.expect("it is appended").event["metadata"],
            json!({ "sequenceNumber": 1 })
        );
        let read = read.expect("the stream is read");
        assert_eq!((read.events.len(), read.unread.len()), (1, 0));
    }

    #[test]
    fn a_full_file_is_followed_by_the_next_whatever_its_last_line_is() {
        let most = *EVENTS_PER_FILE;
        for cut in [false, true] {
            let root = a_place();
            let mut log = Log::new(&root);
            let stream = &of("a-full-stream");
            let dir = log.stream_dir(stream);
            std::fs::create_dir_all(&dir).expect("the stream's directory is made");
            let first = dir.join(archivist_layout_event_file_name(1));
            let second = dir.join(archivist_layout_event_file_name(2));
            let last = if cut { r#"{"type":"mark:arc"# } else { "" };
            std::fs::write(&first, lines(1..=most - 1) + last).expect("the first file is written");

            for _ in 0..3 {
                log.append(stream, an_event()).expect("it is appended");
            }
            let count = |path: &Path| {
                let held = std::fs::read_to_string(path).expect("the file is read");
                held.lines().count() as u64
            };
            let (in_the_first, in_the_second) = (count(&first), count(&second));
            let last = log
                .last_sequence(stream)
                .expect("the stream stands somewhere");
            let read = log.read(stream).expect("the stream is read");
            std::fs::remove_dir_all(&root).expect("the test's directory is removed");

            assert_eq!(in_the_first, most, "cut: {cut}");
            assert_eq!(in_the_second, if cut { 3 } else { 2 }, "cut: {cut}");
            assert_eq!(last, most + 2, "cut: {cut}");
            let sequences = read.events.iter().filter_map(super::sequence_of);
            assert!(sequences.eq(1..=most + 2), "cut: {cut}");
        }
    }

    /// As a next file is left when its first line cannot be written.
    #[test]
    fn a_last_file_that_holds_no_event_is_gone_on_with() {
        let most = *EVENTS_PER_FILE;
        for begun in ["", r#"{"type":"mark:arc"#] {
            let root = a_place();
            let mut log = Log::new(&root);
            let stream = &of("a-full-stream");
            let dir = log.stream_dir(stream);
            std::fs::create_dir_all(&dir).expect("the stream's directory is made");
            let file = |number: u64| dir.join(archivist_layout_event_file_name(number));
            std::fs::write(file(1), lines(1..=most)).expect("the first file is written");
            std::fs::write(file(2), begun).expect("the second file is begun");

            let last = log.last_sequence(stream);
            let appended = log.append(stream, an_event());
            let a_third = file(3).exists();
            std::fs::remove_dir_all(&root).expect("the test's directory is removed");

            assert_eq!(last.expect("the stream stands somewhere"), most, "{begun}");
            assert_eq!(
                appended.expect("it is appended").event["metadata"],
                json!({ "sequenceNumber": most + 1 }),
                "{begun}"
            );
            assert!(!a_third, "{begun}");
        }
    }

    #[test]
    fn a_next_file_that_is_there_is_kept_and_gone_on_after() {
        let most = *EVENTS_PER_FILE;
        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-full-stream");
        let dir = log.stream_dir(stream);
        std::fs::create_dir_all(&dir).expect("the stream's directory is made");
        let file = |number: u64| dir.join(archivist_layout_event_file_name(number));
        std::fs::write(file(1), lines(1..=most - 1)).expect("the first file is written");
        log.append(stream, an_event()).expect("it fills the file");
        // The log now takes the first file for the last, and it is full.
        let theirs = lines(most + 1..=most + 1);
        std::fs::write(file(2), &theirs).expect("another file is put there");

        let refused = log.append(stream, an_event()).is_err();
        let kept = std::fs::read_to_string(file(2)).expect("the file is read");
        let appended = log.append(stream, an_event());
        let read = log.read(stream);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert!(refused);
        assert_eq!(kept, theirs);
        assert!(appended.is_ok());
        let read = read.expect("the stream is read");
        let sequences = read.events.iter().filter_map(super::sequence_of);
        assert!(sequences.eq(1..=most + 2));
    }

    #[test]
    fn a_stream_that_cannot_be_looked_at_costs_no_view() {
        let root = a_place();
        let mut record = Record::new(&root, &root.join("state"));
        for resource in ["one", "other"] {
            let created = json!({
                "type": YieldCreated::NAME,
                "resourceId": resource,
                "userId": SOMEBODY,
                "version": 1,
                "payload": a_text_made_by(SOMEBODY, resource),
            });
            let created = created.as_object().expect("an event is an object");
            record.append(created.clone()).expect("it is appended");
        }
        let looped = record.log.stream_dir(&of("other"));
        std::fs::remove_dir_all(&looped).expect("its directory is taken away");
        std::os::unix::fs::symlink(&looped, &looped).expect("a link to itself is made");
        let rebuilt = record.rebuild();
        let kept = record.views.get("other");
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        let rebuilt = rebuilt.expect("the views are rebuilt");
        assert_eq!(rebuilt.views, 1);
        let failed: Vec<_> = rebuilt.failed.iter().map(|(stream, _)| stream).collect();
        assert_eq!(failed, ["resources/other"]);
        assert!(kept.expect("its view is read").is_some());
    }

    /// The line of an event `did` sent.
    fn sent_by(did: &str) -> String {
        json!({ "type": PrincipalProfiled::NAME, "userId": did }).to_string() + "\n"
    }

    /// Whether an event file that holds `held` is misplaced in `dir`.
    fn is_misplaced(dir: &str, file: &str, held: &str) -> bool {
        let root = a_place();
        let path = root.join(dir).join(file);
        std::fs::create_dir_all(root.join(dir)).expect("the directory is made");
        std::fs::write(&path, held).expect("the file is written");
        let misplaced = Log::new(&root).misplaced();
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");
        let misplaced = misplaced.expect("the tree is looked through");
        if let Some(named) = &misplaced {
            assert_eq!(named, &format!("{dir}/{file}"));
        }
        misplaced.is_some()
    }

    #[test]
    fn an_event_file_is_misplaced_where_no_stream_is() {
        let of_somebody = StreamName::Principal(PrincipalDid::new(SOMEBODY).expect("a DID"));
        let at = |stream: &StreamName| {
            let dir = Log::new(Path::new("")).stream_dir(stream);
            dir.display().to_string()
        };
        let (one, other, somebodys) = (at(&of("one")), at(&of("other")), at(&of_somebody));
        let anothers = sent_by("did:web:example.org:users:another");
        let theirs = sent_by(SOMEBODY);
        let first = &archivist_layout_event_file_name(1);
        let second = &archivist_layout_event_file_name(2);
        for (dir, held) in [
            (&one, &anothers),
            (&at(&StreamName::Vocabulary), &anothers),
            (&somebodys, &theirs),
            // Begun, and its first line not written, or not whole.
            (&somebodys, &String::new()),
            (&somebodys, &theirs[..20].to_owned()),
        ] {
            assert!(!is_misplaced(dir, first, held), "{dir}: {held}");
            assert!(!is_misplaced(dir, second, held), "{dir}: {held}");
        }
        let shard_of_other = other.strip_suffix("/other").expect("its id is its name");
        let empty = String::new();
        for (dir, held) in [
            (&somebodys, &anothers),
            (&format!("{shard_of_other}/one"), &theirs),
            (&format!("{one}/one"), &empty),
            (&format!("{}/words", at(&StreamName::Vocabulary)), &empty),
            (&".xynolog/events/__system__".to_owned(), &empty),
            (&".xynolog/events".to_owned(), &empty),
            (&".xynolog/principals/ab/cd/ada".to_owned(), &empty),
            (&".xynolog/logs".to_owned(), &empty),
            (&".xynolog".to_owned(), &empty),
        ] {
            assert!(is_misplaced(dir, first, held), "{dir}: {held}");
            assert!(is_misplaced(dir, second, held), "{dir}: {held}");
        }
        for (dir, file) in [
            (".xynolog", "notes.jsonl"),
            (".xynolog/logs", "events.jsonl"),
            (".xynolog/logs", "events-1.jsonl"),
            ("", first.as_str()),
            ("exports", first.as_str()),
        ] {
            assert!(!is_misplaced(dir, file, "kept\n"), "{dir}/{file}");
        }
        let nowhere = Log::new(&a_place()).misplaced();
        assert_eq!(nowhere.expect("there is nothing to look through"), None);
    }

    #[test]
    fn a_stream_is_read_from_a_sequence_across_its_files_and_stands_at_its_last_event() {
        let root = a_place();
        let log = Log::new(&root);
        let stream = &of("a-long-stream");
        let dir = log.stream_dir(stream);
        std::fs::create_dir_all(&dir).expect("the stream's directory is made");
        // A first file that begins with a line that is not even text, and two
        // more.
        std::fs::write(
            dir.join(archivist_layout_event_file_name(1)),
            [b"\xe6\n", lines(1..=3).as_bytes()].concat(),
        )
        .expect("the first file is written");
        std::fs::write(dir.join(archivist_layout_event_file_name(2)), lines(4..=6))
            .expect("the second file is written");
        std::fs::write(dir.join(archivist_layout_event_file_name(3)), lines(7..=7))
            .expect("the third file is written");

        let read = |from: u64, at_most: usize| -> Vec<u64> {
            log.read_from(stream, from, at_most)
                .expect("the stream is read")
                .events
                .iter()
                .filter_map(super::sequence_of)
                .collect()
        };
        let last = log.last_sequence(stream);
        let nowhere = log.last_sequence(&of("no-such-stream"));
        let (from_the_first, across, to_the_end, past_the_end) =
            (read(1, 2), read(3, 3), read(5, 10), read(8, 10));
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert_eq!(from_the_first, [1, 2]);
        assert_eq!(across, [3, 4, 5]);
        assert_eq!(to_the_end, [5, 6, 7]);
        assert_eq!(past_the_end, Vec::<u64>::new());
        assert_eq!(last.expect("the stream stands somewhere"), 7);
        assert_eq!(
            nowhere.expect("a stream that is not there stands at none"),
            0
        );
    }
}
