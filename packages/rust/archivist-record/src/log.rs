//! The event log: a stream of files for each resource, one for the
//! vocabulary, one for each principal and one for each conversation, each line
//! a stored event.

use crate::ahead::{LARGEST_AHEAD, ahead, small};
use crate::shard::{hashed, shard_path};
use crate::{LAYOUT, Object, RecordError, disk, failed};
use jsonschema::Validator;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs::{DirEntry, File};
use std::io::{BufRead, BufReader, Cursor, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use xynolog::service_texts::{
    archivist_layout_event_file_name, archivist_layout_files_given_text_path,
    archivist_layout_streams_conversation_directory, archivist_layout_streams_principal_directory,
    archivist_layout_streams_resource_directory,
    archivist_messages_logged_not_an_event_fields_what,
};
use xynolog::types::{ConversationId, PrincipalDid, ResourceId};
use xynolog_core::spec::spec;
use xynolog_core::streams::StreamName;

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
#[derive(Debug, Default)]
pub struct Appended {
    /// The stored events: each as given, then its id, timestamp and sequence
    /// number.
    pub events: Vec<Object>,
    /// The files appended to, which are to be staged. Never their directory: a
    /// resource's holds its anchored texts too, and a conversation's its
    /// messages, and one may be half written.
    pub changed: Vec<PathBuf>,
}

/// Why events were not appended.
#[derive(Debug)]
pub enum NotAppended {
    /// They are refused, and the process goes on.
    Refused(RecordError),
    /// The log may hold some that the disk does not. The process is to end, and
    /// to read nothing more of the log before it does.
    Unsure(RecordError),
}

impl From<RecordError> for NotAppended {
    fn from(why: RecordError) -> NotAppended {
        NotAppended::Refused(why)
    }
}

/// The lines an append has for one file.
struct Part {
    path: PathBuf,
    /// Whether the file is this append's to make.
    begun: bool,
    lines: Vec<u8>,
}

/// A file being appended to.
struct Written {
    path: PathBuf,
    file: File,
    /// How long it was before.
    held: u64,
}

impl Written {
    fn open(path: &Path) -> Result<Written, RecordError> {
        let opened = std::fs::OpenOptions::new()
            .append(true)
            .open(path)
            .and_then(|file| Ok((file.metadata()?.len(), file)));
        let (held, file) = opened.map_err(|e| failed("cannot append to", path, e))?;
        Ok(Written {
            path: path.to_path_buf(),
            file,
            held,
        })
    }

    /// Take out again what was appended, and say whether no event of it is
    /// left. Part of a line may be: the next append ends it.
    fn taken_back(&self) -> bool {
        self.file.set_len(self.held).is_ok() || self.appended().is_ok_and(|left| !left)
    }

    /// Whether an event is in the file after what it held.
    fn appended(&self) -> std::io::Result<bool> {
        let left = self.file.metadata()?.len().saturating_sub(self.held);
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.held))?;
        let mut lines = Vec::new();
        file.take(left).read_to_end(&mut lines)?;
        Ok(lines
            .split(|byte| *byte == b'\n')
            .any(|line| event_in(line).is_some()))
    }
}

fn cannot_flush(path: &Path, error: std::io::Error) -> RecordError {
    failed("cannot flush", path, error)
}

/// How many files a start flushes at once. A flush is a wait for the disk, even
/// where the file has nothing to write, so this has nothing to do with how many
/// processors there are.
const FLUSHED_AT_ONCE: usize = 32;

/// Flush each of `paths` that is a file and can be opened. Answers once every
/// flush has ended.
fn flush_files(paths: &[PathBuf]) -> Result<(), RecordError> {
    let flush = |path: &PathBuf| {
        if path.is_file()
            && let Ok(file) = File::open(path)
        {
            file.sync_data().map_err(|e| cannot_flush(path, e))?;
        }
        Ok(())
    };
    let share = paths.len().div_ceil(FLUSHED_AT_ONCE).max(1);
    std::thread::scope(|threads| {
        let flushing: Vec<_> = paths
            .chunks(share)
            .map(|share| threads.spawn(move || share.iter().try_for_each(flush)))
            .collect();
        flushing
            .into_iter()
            .try_for_each(|share| share.join().expect("a flush does not panic"))
    })
}

/// The events of a stream, oldest first, each read when it is asked for: one is
/// in memory at a time, however many there are. After a failure there are none.
#[derive(Default)]
pub struct Events {
    /// The files not begun, each with what came of reading it ahead.
    files: std::vec::IntoIter<(PathBuf, Ahead)>,
    begun: Option<Begun>,
    /// A note for each line come to so far that is not an event (`event_in`).
    pub(crate) unread: Vec<String>,
}

/// What a file holds, or why it cannot be read: none for one that is read when its
/// turn comes.
type Ahead = std::io::Result<Option<Vec<u8>>>;

/// A file whose events are being read.
struct Begun {
    path: PathBuf,
    lines: Box<dyn BufRead + Send>,
    /// The line come to, and which of the file's it is, from 1.
    line: Vec<u8>,
    number: usize,
}

impl Events {
    fn of(files: Vec<(PathBuf, Ahead)>) -> Events {
        Events {
            files: files.into_iter(),
            ..Events::default()
        }
    }

    fn in_files(paths: Vec<PathBuf>) -> Events {
        Events::of(paths.into_iter().map(|path| (path, Ok(None))).collect())
    }

    /// Whether it is known before any is read that they end in a failure.
    pub(crate) fn are_cut_short(&self) -> bool {
        self.files.as_slice().iter().any(|(_, held)| held.is_err())
    }

    /// The first of them. Nothing is read after it.
    pub fn first(&mut self) -> Result<Option<Object>, RecordError> {
        self.next().transpose()
    }

    /// Those that are `asked` for, and a failure to read any.
    pub fn those(
        &mut self,
        mut asked: impl FnMut(&Object) -> bool,
    ) -> impl Iterator<Item = Result<Object, RecordError>> {
        self.filter(move |event| event.as_ref().map_or(true, &mut asked))
    }

    fn fails(&mut self, path: &Path, error: std::io::Error) -> RecordError {
        self.files = Vec::new().into_iter();
        self.begun = None;
        failed("failed to read event log entry", path, error)
    }
}

impl Iterator for Events {
    type Item = Result<Object, RecordError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let Some(begun) = &mut self.begun else {
                let (path, held) = self.files.next()?;
                let lines = held.and_then(|held| -> std::io::Result<Box<dyn BufRead + Send>> {
                    Ok(match held {
                        Some(held) => Box::new(Cursor::new(held)),
                        None => Box::new(BufReader::new(File::open(&path)?)),
                    })
                });
                match lines {
                    Ok(lines) => {
                        self.begun = Some(Begun {
                            path,
                            lines,
                            line: Vec::new(),
                            number: 0,
                        });
                    }
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => return Some(Err(self.fails(&path, error))),
                }
                continue;
            };
            begun.line.clear();
            match begun.lines.read_until(b'\n', &mut begun.line) {
                Ok(0) => {
                    self.begun = None;
                    continue;
                }
                Ok(_) => begun.number += 1,
                Err(error) => {
                    let path = std::mem::take(&mut begun.path);
                    return Some(Err(self.fails(&path, error)));
                }
            }
            if begun.line.trim_ascii().is_empty() {
                continue;
            }
            match event_in(&begun.line) {
                Some(event) => return Some(Ok(event)),
                None => self
                    .unread
                    .push(archivist_messages_logged_not_an_event_fields_what(
                        &begun.path.display().to_string(),
                        &begun.number.to_string(),
                    )),
            }
        }
    }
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

/// What a line states that is an event: each member a stored event must have,
/// and what it must be.
static STATED: LazyLock<Vec<(&str, Arc<Validator>)>> =
    LazyLock::new(|| spec().required("StoredEventResponse"));

/// The event a line of the log is, or none. Whoever reads an event may count on
/// what every stored event has. What it may also have, its `instrument` say, is
/// not looked at here.
pub fn event_in(line: &[u8]) -> Option<Object> {
    let Ok(Value::Object(event)) = serde_json::from_slice(line) else {
        return None;
    };
    is_whole(&event).then_some(event)
}

fn is_whole(event: &Object) -> bool {
    STATED
        .iter()
        .all(|(member, shape)| event.get(*member).is_some_and(|said| shape.is_valid(said)))
}

/// Whether an event written as `line` can be read again: as a line of the log,
/// and within the page of events that a reader of its stream is answered with,
/// which has it two levels deeper.
fn is_read_again(line: &[u8]) -> bool {
    let page = [&b"{\"events\":["[..], line, b"]}"].concat();
    serde_json::from_slice::<Value>(&page)
        .is_ok_and(|page| page["events"][0].as_object().is_some_and(is_whole))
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
pub(crate) fn listed(dir: &Path) -> Result<Vec<DirEntry>, RecordError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(failed("cannot list", dir, error)),
    };
    entries
        .collect::<Result<_, _>>()
        .map_err(|error| failed("cannot list", dir, error))
}

/// The time an event is appended: UTC, to the millisecond.
pub fn now() -> String {
    format!("{:.3}", jiff::Timestamp::now())
}

/// The sequence number of a stored event.
pub(crate) fn sequence_of(event: &Object) -> Option<u64> {
    event.get("metadata")?.get("sequenceNumber")?.as_u64()
}

impl Log {
    pub fn new(root: &Path) -> Log {
        Log {
            root: root.to_path_buf(),
            positions: HashMap::new(),
        }
    }

    /// A stream's directory: a resource's and a conversation's are filed by
    /// the shard of its id, and a principal's by its DID's.
    pub fn stream_dir(&self, stream: &StreamName) -> PathBuf {
        self.root.join(match stream {
            StreamName::Resource(id) => {
                archivist_layout_streams_resource_directory(&shard_path(id), id)
            }
            StreamName::Vocabulary => LAYOUT.streams.vocabulary.directory.clone(),
            StreamName::Principal(did) => {
                archivist_layout_streams_principal_directory(&shard_path(did), &hashed(did))
            }
            StreamName::Conversation(id) => {
                archivist_layout_streams_conversation_directory(&shard_path(id), id)
            }
        })
    }

    /// Where the shards of the resources' streams are, or the principals' or
    /// the conversations', from the path of one with neither a shard nor a name.
    fn shards(&self, path: String) -> PathBuf {
        self.root.join(path).components().collect()
    }

    fn resources(&self) -> PathBuf {
        self.shards(archivist_layout_streams_resource_directory("", ""))
    }

    fn principals(&self) -> PathBuf {
        self.shards(archivist_layout_streams_principal_directory("", ""))
    }

    fn conversations(&self) -> PathBuf {
        self.shards(archivist_layout_streams_conversation_directory("", ""))
    }

    /// Where the texts given to models are, beside the conversations' shards.
    fn given_texts(&self) -> PathBuf {
        self.shards(archivist_layout_files_given_text_path(""))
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

    /// The files of the stream in `dir`, in their order.
    fn paths(&self, dir: &Path) -> Result<Vec<PathBuf>, RecordError> {
        let numbers = self.files(dir)?.into_iter();
        Ok(numbers
            .map(|number| dir.join(archivist_layout_event_file_name(number)))
            .collect())
    }

    /// Every event of a stream, file by file in file order.
    pub fn events(&self, stream: &StreamName) -> Result<Events, RecordError> {
        self.events_in(&self.stream_dir(stream))
    }

    /// Every event of the stream in `dir`.
    fn events_in(&self, dir: &Path) -> Result<Events, RecordError> {
        Ok(Events::in_files(self.paths(dir)?))
    }

    /// Every event of a stream, as [`Log::events`] has them, with its files read
    /// ahead. One that is larger than is read ahead is read when its turn comes.
    pub(crate) fn fetch(&self, stream: &StreamName) -> Result<Events, RecordError> {
        let mut left = LARGEST_AHEAD;
        let mut files = Vec::new();
        for path in self.paths(&self.stream_dir(stream))? {
            let held = small(&path, left);
            if let Ok(Some(held)) = &held {
                left = left.saturating_sub(held.len() as u64);
            }
            files.push((path, held));
        }
        Ok(Events::of(files))
    }

    /// What `ask` makes of the events of a stream, for an append that hangs on
    /// them. Where they cannot be read there is no append, and the next one looks
    /// where the stream stands, as after an append that failed.
    pub fn ask_to_append<T>(
        &mut self,
        stream: &StreamName,
        ask: impl FnOnce(&mut Events) -> Result<T, RecordError>,
    ) -> Result<T, RecordError> {
        let answer = self.events(stream).and_then(|mut events| ask(&mut events));
        if answer.is_err() {
            self.positions.remove(stream);
        }
        answer
    }

    /// The directories two shards below `base`, where streams would be. One
    /// that is no shard is noted, and not looked in.
    fn sharded(&self, base: &Path, notes: &mut Vec<String>) -> Result<Vec<PathBuf>, RecordError> {
        let given_texts = self.given_texts();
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
                let others = others.iter().filter(|(_, other)| *other != given_texts);
                notes.extend(others.map(|(_, other)| {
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

    /// The conversation whose stream's directory `dir` is, by the name it has.
    fn conversation_at(&self, dir: &Path) -> Option<StreamName> {
        let id = ConversationId::new(dir.file_name()?.to_str()?).ok()?;
        Some(StreamName::Conversation(id)).filter(|stream| self.stream_dir(stream) == dir)
    }

    /// The principal whose stream's directory `dir` is, by the first event in
    /// it: its name is a hash, which says nobody's DID.
    fn principal_at(&self, dir: &Path) -> Result<Option<StreamName>, RecordError> {
        let first = self.events_in(dir)?.first()?;
        Ok(first
            .as_ref()
            .and_then(principal_of)
            .filter(|stream| self.stream_dir(stream) == dir))
    }

    /// Every stream of the log: the vocabulary's, whether or not it is
    /// begun, and that of each resource, principal and conversation that has
    /// one.
    pub fn streams(&self) -> Result<Streams, RecordError> {
        let mut streams = Streams {
            names: vec![StreamName::Vocabulary],
            notes: Vec::new(),
            unread: Vec::new(),
        };
        let none = |dir: &Path| format!("{} is not a stream of the event log", dir.display());
        for dir in self.sharded(&self.resources(), &mut streams.notes)? {
            match self.resource_at(&dir) {
                Some(stream) => streams.names.push(stream),
                None => streams.notes.push(none(&dir)),
            }
        }
        for dir in self.sharded(&self.conversations(), &mut streams.notes)? {
            match self.conversation_at(&dir) {
                Some(stream) => streams.names.push(stream),
                None => streams.notes.push(none(&dir)),
            }
        }
        for dir in self.sharded(&self.principals(), &mut streams.notes)? {
            match self.principal_at(&dir) {
                Ok(Some(stream)) => streams.names.push(stream),
                Ok(None) => streams.notes.push(none(&dir)),
                Err(error) => streams.unread.push((dir, error)),
            }
        }
        Ok(streams)
    }

    /// Whether `dir` is where a stream is: the vocabulary's, a resource's, a
    /// conversation's or a principal's. In a directory that is filed as a principal's and holds
    /// no event that can be read, nothing says that it is not one: an append
    /// that began the stream, and was cut short, leaves it so.
    fn is_a_streams(&self, dir: &Path) -> bool {
        if dir == self.stream_dir(&StreamName::Vocabulary)
            || self.resource_at(dir).is_some()
            || self.conversation_at(dir).is_some()
        {
            return true;
        }
        match self.events_in(dir).and_then(|mut events| events.first()) {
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

    /// An event file somewhere in the knowledge base's folder where no stream
    /// is, by its path in the working tree. Its events are in no view and in
    /// no read. Of several, it is any one of them. A link to a directory is
    /// not followed: what it leads to is not in the tree.
    pub fn misplaced(&self) -> Result<Option<String>, RecordError> {
        // The streams' first shards are two below. A thread keeps to what is in
        // one of them, so that a disk that reads one block at a time finds what
        // it reads next to what it has just read.
        let mut parts = vec![PathBuf::from(&LAYOUT.folder)];
        for _ in 0..2 {
            let mut below = Vec::new();
            for path in &parts {
                let (directories, misplaced) = self.looked_in(path)?;
                if misplaced.is_some() {
                    return Ok(misplaced);
                }
                below.extend(directories);
            }
            parts = below;
        }
        let searched = ahead(
            &parts,
            |part| self.misplaced_in(part),
            |_, found| match found {
                Ok(None) => Ok(()),
                ends_it => Err(ends_it),
            },
        );
        searched.err().unwrap_or(Ok(None))
    }

    /// [`Log::misplaced`], of the directory at `part` and what is below it.
    fn misplaced_in(&self, part: &Path) -> Result<Option<String>, RecordError> {
        let mut pending = vec![part.to_path_buf()];
        while let Some(path) = pending.pop() {
            let (directories, misplaced) = self.looked_in(&path)?;
            if misplaced.is_some() {
                return Ok(misplaced);
            }
            pending.extend(directories);
        }
        Ok(None)
    }

    /// The directories in the one at `path`, below the root, and an event file
    /// in it that is misplaced there.
    fn looked_in(&self, path: &Path) -> Result<(Vec<PathBuf>, Option<String>), RecordError> {
        let dir = self.root.join(path);
        let entries = match listed(&dir) {
            Ok(entries) => entries,
            // Reading the stream says why.
            Err(_) if self.is_a_streams(&dir) => return Ok((Vec::new(), None)),
            Err(error) => return Err(error),
        };
        let (mut directories, mut held) = (Vec::new(), None);
        for entry in entries {
            let within = path.join(entry.file_name());
            let kind = entry
                .file_type()
                .map_err(|error| failed("cannot look at", &entry.path(), error))?;
            if kind.is_dir() {
                directories.push(within);
            } else if file_number(&entry.file_name().to_string_lossy()).is_some() {
                held = Some(within);
            }
        }
        let misplaced = held
            .filter(|_| !self.is_a_streams(&dir))
            .map(|file| file.display().to_string());
        Ok((directories, misplaced))
    }

    /// A stream's events from sequence `from` on, in log order, and at most
    /// `at_most` of them. The files before the one that holds `from` are not
    /// read: of each, only the first event is.
    pub fn read_from(
        &self,
        stream: &StreamName,
        from: u64,
        at_most: usize,
    ) -> Result<Vec<Object>, RecordError> {
        let mut paths = self.paths(&self.stream_dir(stream))?;
        let mut start = 0;
        for (index, path) in paths.iter().enumerate() {
            let first = Events::in_files(vec![path.clone()]).first()?;
            match first.as_ref().and_then(sequence_of) {
                Some(first) if first <= from => start = index,
                Some(_) => break,
                None => {}
            }
        }
        Events::in_files(paths.split_off(start))
            .those(|event| sequence_of(event).is_some_and(|sequence| sequence >= from))
            .take(at_most)
            .collect()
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
        for path in self.paths(dir)?.into_iter().rev() {
            let mut last = None;
            for event in Events::in_files(vec![path]) {
                last = last.max(sequence_of(&event?));
            }
            if let Some(last) = last {
                return Ok(last);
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

    /// Append `events` to `stream`: give each an id, the time and the stream's
    /// next sequence number, and write it as one line. They are on the disk
    /// when this returns them.
    pub fn append(
        &mut self,
        stream: &StreamName,
        events: Vec<Object>,
    ) -> Result<Appended, NotAppended> {
        if events.is_empty() {
            return Ok(Appended::default());
        }
        let dir = self.stream_dir(stream);
        // Put back once the events are there: after an append that failed, the
        // next one looks where the stream stands.
        let found = match self.positions.remove(stream) {
            Some(position) => Some(position),
            None => self.position(&dir)?,
        };
        let begun = found.is_none();
        let mut position = found.unwrap_or(Position {
            sequence: 0,
            file: 1,
            lines: 0,
        });
        let part = |file: u64, begun: bool| Part {
            path: dir.join(archivist_layout_event_file_name(file)),
            begun,
            lines: Vec::new(),
        };
        let mut parts = Vec::new();
        let mut current = part(position.file, begun);
        let mut stored = Vec::with_capacity(events.len());
        for mut event in events {
            if position.lines >= *EVENTS_PER_FILE {
                position.file += 1;
                position.lines = 0;
                parts.push(std::mem::replace(&mut current, part(position.file, true)));
            }
            position.sequence += 1;
            position.lines += 1;
            event.insert("id".into(), json!(uuid::Uuid::new_v4().to_string()));
            event.insert("timestamp".into(), json!(now()));
            event.insert(
                "metadata".into(),
                json!({ "sequenceNumber": position.sequence }),
            );
            let line = serde_json::to_vec(&event).expect("a JSON object serializes");
            // One nested too deeply to be read again would be lost once written.
            if !is_read_again(&line) {
                let why = "the event could not be read back";
                return Err(failed("cannot append to", &current.path, why).into());
            }
            current.lines.extend(line);
            current.lines.push(b'\n');
            stored.push(event);
        }
        parts.push(current);
        parts.retain(|part| !part.lines.is_empty());

        self.write(&dir, &parts)?;
        self.positions.insert(stream.clone(), position);
        Ok(Appended {
            events: stored,
            changed: parts.into_iter().map(|part| part.path).collect(),
        })
    }

    /// Write `parts` of the stream in `dir`, one after another, and flush them,
    /// or take them out again.
    fn write(&self, dir: &Path, parts: &[Part]) -> Result<(), NotAppended> {
        let mut written = Vec::with_capacity(parts.len());
        let outcome = parts
            .iter()
            .try_for_each(|part| {
                if part.begun {
                    std::fs::create_dir_all(dir).map_err(|e| failed("cannot create", dir, e))?;
                    File::create_new(&part.path)
                        .map_err(|e| failed("cannot create", &part.path, e))?;
                    disk::flush_name(&self.root, &part.path)
                        .map_err(|e| NotAppended::Unsure(cannot_flush(&part.path, e)))?;
                }
                written.push(Written::open(&part.path)?);
                let mut file = &written.last().expect("it was just opened").file;
                file.write_all(&part.lines)
                    .map_err(|e| failed("cannot append to", &part.path, e).into())
            })
            .and_then(|()| {
                written.iter().try_for_each(|part| {
                    part.file
                        .sync_data()
                        .map_err(|e| NotAppended::Unsure(cannot_flush(&part.path, e)))
                })
            });
        outcome.map_err(|why| {
            let left = written.iter().filter(|part| !part.taken_back()).count();
            match why {
                NotAppended::Refused(why) if left > 0 => NotAppended::Unsure(why),
                why => why,
            }
        })
    }

    /// Flush what there is of the log: its files, and the directories they are
    /// in from the root on. A directory of which nothing says whose stream it
    /// is counts too: an append may have begun it and gone no further, and the
    /// next one goes on with the file it finds. What is in a file's place and
    /// is no file is passed over, and so is what cannot be opened: reading it
    /// says why.
    pub fn flush(&self) -> Result<(), RecordError> {
        let mut streams = vec![self.stream_dir(&StreamName::Vocabulary)];
        for base in [self.resources(), self.principals(), self.conversations()] {
            streams.extend(self.sharded(&base, &mut Vec::new())?);
        }
        let mut files = Vec::new();
        let mut directories = BTreeSet::from([self.root.clone()]);
        for dir in streams {
            let Ok(numbers) = self.files(&dir) else {
                continue;
            };
            files.extend(
                numbers
                    .into_iter()
                    .map(|number| dir.join(archivist_layout_event_file_name(number))),
            );
            directories.extend(
                dir.ancestors()
                    .take_while(|directory| *directory != self.root)
                    .filter(|directory| directory.is_dir())
                    .map(Path::to_path_buf),
            );
        }
        flush_files(&files)?;
        directories.iter().try_for_each(|directory| {
            disk::flush_directory(directory).map_err(|e| cannot_flush(directory, e))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{EVENTS_PER_FILE, Events, Log, NotAppended, StreamName};
    use crate::LAYOUT;
    use crate::agents::a_text_made_by;
    use crate::ahead::{LARGEST_AHEAD, READ_AT_ONCE};
    use crate::record::Record;
    use crate::shard::shard_path;
    use crate::traced::{self, Seen};
    use crate::{Object, RecordError};
    use serde_json::{Value, json};
    use std::collections::BTreeSet;
    use std::fs::File;
    use std::ops::RangeInclusive;
    use std::path::{Path, PathBuf};
    use xynolog::channels::{Channel, MarkArchived, PrincipalProfiled, YieldCreated};
    use xynolog::service_tables::archivist_messages;
    use xynolog::service_texts::{
        archivist_layout_event_file_name, archivist_layout_files_anchored_text_path,
        archivist_layout_files_given_text_path, archivist_messages_logged_not_an_event_fields_what,
    };
    use xynolog::types::{ConversationId, PrincipalDid, ResourceId};

    const SOMEBODY: &str = "did:web:example.org:users:somebody";

    /// Where a test's log is, until the test takes it away.
    fn a_place() -> PathBuf {
        std::env::temp_dir().join(format!("xynolog-log-{}", uuid::Uuid::new_v4()))
    }

    /// The events of `stream`, and a note for each line of it that is none.
    fn read(log: &Log, stream: &StreamName) -> Result<(Vec<Object>, Vec<String>), RecordError> {
        read_all(log.events(stream)?)
    }

    fn read_all(mut read: Events) -> Result<(Vec<Object>, Vec<String>), RecordError> {
        let events = read.by_ref().collect::<Result<_, _>>()?;
        Ok((events, read.unread))
    }

    /// The stream of the resource `id`.
    fn of(id: &str) -> StreamName {
        StreamName::Resource(ResourceId::new(id).expect("an id"))
    }

    /// An event `kind` of `sender`'s, as one is appended.
    fn sent(kind: &str, sender: &str) -> Object {
        let event = json!({ "type": kind, "userId": sender, "version": 1, "payload": {} });
        event.as_object().expect("an event is an object").clone()
    }

    fn an_event() -> Object {
        sent(MarkArchived::NAME, SOMEBODY)
    }

    /// `event` as the log holds it under the sequence number `n`.
    fn stored(mut event: Object, n: u64) -> Object {
        event.insert("id".into(), json!(uuid::Uuid::new_v4().to_string()));
        event.insert("timestamp".into(), json!(super::now()));
        event.insert("metadata".into(), json!({ "sequenceNumber": n }));
        event
    }

    /// The line `event` is in the log.
    fn line_of(event: Object) -> String {
        Value::Object(event).to_string() + "\n"
    }

    /// The lines of a file that holds the events of these sequence numbers.
    fn lines(sequences: RangeInclusive<u64>) -> String {
        sequences.map(|n| line_of(stored(an_event(), n))).collect()
    }

    /// The members are those Protocol's schema of a stored event requires.
    #[test]
    fn a_line_is_an_event_only_when_it_states_what_every_event_does() {
        let whole = stored(an_event(), 1);
        let without = |member: &str| {
            let mut event = stored(an_event(), 9);
            event.shift_remove(member).expect("an event has it");
            line_of(event)
        };
        let otherwise = |member: &str, said: Value| {
            let mut event = stored(an_event(), 9);
            event
                .insert(member.to_owned(), said)
                .expect("an event has it");
            line_of(event)
        };
        let mut none = vec![
            "this line is not JSON\n".to_owned(),
            "[1]\n".to_owned(),
            json!({ "event": stored(an_event(), 9), "metadata": { "sequenceNumber": 9 } })
                .to_string()
                + "\n",
        ];
        none.extend(whole.keys().map(|member| without(member)));
        none.extend(whole.keys().map(|member| otherwise(member, Value::Null)));
        none.extend([
            otherwise("type", json!(7)),
            otherwise("payload", json!("text")),
            otherwise("userId", json!("somebody")),
            otherwise("metadata", json!({})),
            otherwise("metadata", json!({ "sequenceNumber": 0 })),
        ]);

        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-stream");
        let dir = log.stream_dir(stream);
        std::fs::create_dir_all(&dir).expect("the stream's directory is made");
        let path = dir.join(archivist_layout_event_file_name(1));
        // What it may also have is not looked at.
        let mut second = stored(an_event(), 2);
        second.insert("instrument".into(), json!("a pencil"));
        let held = [
            line_of(whole.clone()),
            "\n".to_owned(),
            line_of(second.clone()),
        ];
        std::fs::write(&path, held.concat() + &none.concat()).expect("the file is written");

        let (read, notes) = read(&log, stream).expect("the stream is read");
        let appended = log.append(stream, vec![an_event()]);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert_eq!(read, [whole, second]);
        let expected = (4..4 + none.len()).map(|line| {
            archivist_messages_logged_not_an_event_fields_what(
                &path.display().to_string(),
                &line.to_string(),
            )
        });
        assert!(expected.eq(notes), "a line is passed over and not noted");
        // A line that is not an event gives the stream no sequence number:
        // the next event follows the last one read.
        assert_eq!(
            appended.expect("the event is appended").events[0]["metadata"],
            json!({ "sequenceNumber": 3 })
        );
    }

    /// The lines of each file are counted from its own first. The last file has
    /// no newline at its end, and one of those between is gone.
    #[test]
    fn a_stream_read_ahead_is_what_it_is_read_file_by_file() {
        let root = a_place();
        let log = Log::new(&root);
        for (id, larger) in [("a-small-stream", false), ("a-large-stream", true)] {
            let stream = &of(id);
            let dir = log.stream_dir(stream);
            std::fs::create_dir_all(&dir).expect("the stream's directory is made");
            let file = |number: u64| dir.join(archivist_layout_event_file_name(number));
            let mut long = stored(an_event(), 4);
            let length = if larger { LARGEST_AHEAD as usize } else { 1 };
            long.insert("note".into(), json!("x".repeat(length)));
            let second = format!("\n{}no event\n{}", line_of(long), lines(5..=5));
            std::fs::write(file(1), lines(1..=3) + "nor this").expect("the first is written");
            std::fs::write(file(2), second).expect("the second is written");
            std::fs::write(file(4), lines(6..=6).trim_end()).expect("the last is written");

            let ahead = read_all(log.fetch(stream).expect("the stream is found"));
            let (events, notes) = ahead.expect("the stream is read");
            let sequences = events.iter().filter_map(super::sequence_of);
            assert!(sequences.eq(1..=6), "{id}");
            let expected = [(1, "4"), (2, "3")].map(|(number, line)| {
                let path = file(number).display().to_string();
                archivist_messages_logged_not_an_event_fields_what(&path, line)
            });
            assert_eq!(notes, expected, "{id}");
            let read = read(&log, stream).expect("the stream is read");
            assert_eq!(read, (events, notes), "{id}");
        }
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");
    }

    /// What is asked for comes before what cannot be read, and that is said once.
    #[test]
    fn a_stream_is_read_no_further_than_it_is_asked_for() {
        let root = a_place();
        let log = Log::new(&root);
        let stream = &of("a-stream");
        let dir = log.stream_dir(stream);
        std::fs::create_dir_all(&dir).expect("the stream's directory is made");
        let file = |number: u64| dir.join(archivist_layout_event_file_name(number));
        std::fs::write(file(1), lines(1..=2)).expect("the first file is written");
        std::fs::write(file(2), lines(3..=3)).expect("the second file is written");
        std::os::unix::fs::symlink(file(3), file(3)).expect("a link to itself is made");
        std::fs::write(file(4), lines(4..=4)).expect("the last file is written");

        let page = |at_most: usize| log.read_from(stream, 1, at_most).map(|page| page.len());
        let pages = [1, 3, 4].map(page);
        let mut events = log.events(stream).expect("the stream is found");
        let first = events.first();
        let rest: Vec<_> = events.collect();
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        let [one, all_there_are, more] = pages;
        assert_eq!((one.ok(), all_there_are.ok()), (Some(1), Some(3)));
        assert!(more.is_err());
        let first = first.expect("it is read").expect("there is one");
        assert_eq!(super::sequence_of(&first), Some(1));
        let [Ok(_), Ok(_), Err(why)] = &rest[..] else {
            panic!("two more, and why there are none after them: {rest:?}");
        };
        assert!(
            why.to_string().contains(&dir.display().to_string()),
            "{why}"
        );
    }

    #[test]
    fn a_file_that_is_gone_when_its_turn_comes_has_no_events() {
        let root = a_place();
        let log = Log::new(&root);
        let stream = &of("a-stream");
        let dir = log.stream_dir(stream);
        std::fs::create_dir_all(&dir).expect("the stream's directory is made");
        let file = |number: u64| dir.join(archivist_layout_event_file_name(number));
        for number in 1..=3 {
            std::fs::write(file(number), lines(number..=number)).expect("a file is written");
        }
        let events = log.events(stream).expect("the stream is found");
        std::fs::remove_file(file(2)).expect("a file is taken away");
        let read = read_all(events);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");
        let (events, notes) = read.expect("the others are read");
        assert!(events.iter().filter_map(super::sequence_of).eq([1, 3]));
        assert_eq!(notes, Vec::<String>::new());
    }

    /// Each of its files is small enough, and all together are not.
    #[test]
    fn no_more_of_a_stream_is_read_ahead_than_of_one_file() {
        let root = a_place();
        let log = Log::new(&root);
        let stream = &of("a-stream");
        let dir = log.stream_dir(stream);
        std::fs::create_dir_all(&dir).expect("the stream's directory is made");
        for number in 1..=3 {
            let file = dir.join(archivist_layout_event_file_name(number));
            let blank = "\n".repeat(LARGEST_AHEAD as usize * 2 / 5);
            std::fs::write(file, blank).expect("a file is written");
        }
        let events = log.fetch(stream).expect("the stream is found");
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");
        let ahead = events.files.map(|(_, held)| matches!(held, Ok(Some(_))));
        assert_eq!(ahead.collect::<Vec<_>>(), [true, true, false]);
    }

    #[test]
    fn a_stream_stands_at_its_highest_number_wherever_that_is_in_its_last_file() {
        let root = a_place();
        let log = Log::new(&root);
        let stream = &of("a-stream");
        let dir = log.stream_dir(stream);
        std::fs::create_dir_all(&dir).expect("the stream's directory is made");
        let file = dir.join(archivist_layout_event_file_name(1));
        std::fs::write(file, lines(4..=5) + &lines(1..=3)).expect("the file is written");
        let last = log.last_sequence(stream);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");
        assert_eq!(last.expect("the stream stands somewhere"), 5);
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
                log.append(stream, vec![event.clone()])
                    .expect("it is appended");
                let dir = log.stream_dir(stream);
                let path = dir.join(archivist_layout_event_file_name(1));
                let whole = std::fs::read(&path).expect("the file is read");
                let text = str::from_utf8(&whole).expect("the line is text");
                let cut = text.find('書').expect("the note is in it") + letters_first_bytes;

                // As when the file cannot be cut back, or the process is killed
                // while it writes: part of the line is there.
                std::fs::remove_file(&path).expect("the file is moved away");
                std::os::unix::fs::symlink("/dev/full", &path).expect("a full disk is there");
                let failed = log.append(stream, vec![event.clone()]).is_err();
                std::fs::remove_file(&path).expect("the full disk is removed");
                std::fs::write(&path, [&whole, &whole[..cut]].concat()).expect("it is put back");
                if restarted {
                    log = Log::new(&root);
                }
                let appended = log.append(stream, vec![event.clone()]);
                let read = read(&log, stream);
                std::fs::remove_dir_all(&root).expect("the test's directory is removed");

                let what = format!("{what}, restarted: {restarted}");
                assert!(failed, "{what}");
                assert!(appended.is_ok(), "{what}");
                let (events, notes) = read.expect("the stream is read");
                let sequences: Vec<_> = events.iter().map(super::sequence_of).collect();
                assert_eq!(sequences, [Some(1), Some(2)], "{what}");
                assert_eq!(notes.len(), 1, "{what}");
            }
        }
    }

    /// A process whose files may grow to a few KiB and no more: a write past
    /// that ends part-way and fails, as on a disk that fills.
    #[test]
    fn a_line_that_cannot_be_written_whole_leaves_the_file_as_it_was() {
        let small_files = ["sh", "-c", r#"trap '' XFSZ; ulimit -f 8; exec "$0" "$@""#];
        let test = "log::tests::a_line_that_cannot_be_written_whole_leaves_the_file_as_it_was";
        if traced::passed_again(test, &small_files) {
            return;
        }
        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-stream");
        log.append(stream, vec![an_event()])
            .expect("it is appended");
        let dir = log.stream_dir(stream);
        let path = dir.join(archivist_layout_event_file_name(1));
        let held = std::fs::read(&path).expect("the file is read");
        let mut long = an_event();
        long.insert("note".into(), json!("x".repeat(10_000)));
        let refused = log.append(stream, vec![an_event(), long]);
        let left = std::fs::read(&path);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert!(
            matches!(refused, Err(NotAppended::Refused(_))),
            "{refused:?}"
        );
        assert_eq!(left.expect("the file is read"), held);
    }

    /// A link to `/dev/null` takes every write, and cannot be flushed.
    #[test]
    fn a_file_that_cannot_be_flushed_leaves_the_log_unsure() {
        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-stream");
        log.append(stream, vec![an_event()])
            .expect("it is appended");
        let dir = log.stream_dir(stream);
        let path = dir.join(archivist_layout_event_file_name(1));
        std::fs::remove_file(&path).expect("the file is taken away");
        std::os::unix::fs::symlink("/dev/null", &path).expect("a link is put there");
        let unsure = log.append(stream, vec![an_event()]);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert!(matches!(unsure, Err(NotAppended::Unsure(_))), "{unsure:?}");
    }

    /// The second of two files is the one whose flush fails.
    #[test]
    fn events_whose_flush_fails_are_taken_out_of_every_file_and_can_be_appended_again() {
        let failing = [
            "strace",
            "-f",
            "-qq",
            "-o",
            "/dev/null",
            "-e",
            "trace=fdatasync",
            "-e",
            "inject=fdatasync:error=EIO:when=2",
        ];
        let test = "log::tests::events_whose_flush_fails_are_taken_out_of_every_file_and_can_be_appended_again";
        if traced::passed_again(test, &failing) {
            return;
        }
        let most = *EVENTS_PER_FILE;
        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-full-stream");
        let dir = log.stream_dir(stream);
        std::fs::create_dir_all(&dir).expect("the stream's directory is made");
        let file = |number: u64| dir.join(archivist_layout_event_file_name(number));
        let held = lines(1..=most - 1);
        std::fs::write(file(1), &held).expect("the first file is written");
        let unsure = log.append(stream, vec![an_event(); 3]);
        let left = [1, 2].map(|number| std::fs::read_to_string(file(number)));
        let again = Log::new(&root).append(stream, vec![an_event(); 3]);
        let read = read(&log, stream);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert!(matches!(unsure, Err(NotAppended::Unsure(_))), "{unsure:?}");
        let left = left.map(|held| held.expect("the file is read"));
        assert!(left == [held, String::new()]);
        assert_eq!(again.expect("they are appended").events.len(), 3);
        let (events, _) = read.expect("the stream is read");
        let sequences = events.iter().filter_map(super::sequence_of);
        assert!(sequences.eq(1..=most + 2));
    }

    /// As VirtualBox's shared folders and AFS are. A start flushes the root
    /// first, so that is the directory logged, and no other is.
    #[test]
    fn storage_that_cannot_flush_a_directory_refuses_nothing_and_is_logged_once() {
        let refusing = [
            "strace",
            "-f",
            "-qq",
            "-o",
            "/dev/null",
            "-e",
            "trace=fsync",
            "-e",
            "inject=fsync:error=EINVAL",
        ];
        let test =
            "log::tests::storage_that_cannot_flush_a_directory_refuses_nothing_and_is_logged_once";
        let root = a_place();
        std::fs::create_dir_all(&root).expect("the test's directory is made");
        let Some(ran) = traced::again(test, &refusing, &root) else {
            xynolog_logging::testing::logging();
            let mut log = Log::new(&std::env::temp_dir());
            log.flush().expect("the log is flushed");
            log.append(&of("a-stream"), vec![an_event()])
                .expect("it is appended");
            return;
        };
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        let printed = String::from_utf8_lossy(&ran.stdout);
        assert!(ran.status.success(), "{printed}");
        let mut lines = printed.lines().filter(|line| line.starts_with('{'));
        let line: Object = serde_json::from_str(lines.next().expect("a line is logged"))
            .expect("a line logged as JSON is an object");
        assert_eq!(lines.next(), None);
        let messages = archivist_messages().expect("the table reads");
        let row = messages
            .logged
            .iter()
            .find(|row| row.name == "directory-not-flushed")
            .expect("the table has the row");
        assert_eq!(line["level"], row.level.as_str());
        assert_eq!(line["message"], row.message);
        assert_eq!(line["directory"], json!(root));
    }

    #[test]
    fn a_directory_whose_flush_fails_otherwise_leaves_the_log_unsure() {
        let failing = [
            "strace",
            "-f",
            "-qq",
            "-o",
            "/dev/null",
            "-e",
            "trace=fsync",
            "-e",
            "inject=fsync:error=EIO",
        ];
        let test = "log::tests::a_directory_whose_flush_fails_otherwise_leaves_the_log_unsure";
        if traced::passed_again(test, &failing) {
            return;
        }
        let root = a_place();
        let mut log = Log::new(&root);
        let unsure = log.append(&of("a-stream"), vec![an_event()]);
        let read = read(&log, &of("a-stream"));
        let flushed = log.flush();
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert!(matches!(unsure, Err(NotAppended::Unsure(_))), "{unsure:?}");
        assert_eq!(read.expect("the stream is read").0, Vec::<Object>::new());
        assert!(flushed.is_err());
    }

    /// The events of one append are written once and flushed once, with the
    /// names of what was made for them, before the append answers. A start
    /// flushes them all again, though nothing in these events says whose the
    /// principal's stream is.
    #[test]
    fn an_append_answers_once_its_events_and_the_names_of_their_files_are_on_the_disk() {
        let test = "log::tests::an_append_answers_once_its_events_and_the_names_of_their_files_are_on_the_disk";
        let somebodys = StreamName::Principal(PrincipalDid::new(SOMEBODY).expect("a DID"));
        let streams = [
            StreamName::Vocabulary,
            of("a-stream"),
            somebodys,
            of_a_conversation("c-1"),
        ];
        let root = a_place();
        std::fs::create_dir_all(&root).expect("the test's directory is made");
        let Some(seen) = traced::seen(test, &root) else {
            let mut log = Log::new(&std::env::temp_dir());
            for stream in &streams {
                for appended in ["first", "second"] {
                    log.append(stream, vec![an_event(); 3])
                        .expect("they are appended");
                    traced::say(appended);
                }
            }
            log.flush().expect("it is flushed");
            return;
        };
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        let on = |name: &str, path: &Path| {
            let path = path.to_str().expect("a path of letters");
            traced::call(name, path.trim_end_matches('/'))
        };
        let mut expected = Vec::new();
        let mut files = Vec::new();
        let mut directories = BTreeSet::new();
        for stream in &streams {
            let dir = Log::new(Path::new("/")).stream_dir(stream);
            let file = dir.join(archivist_layout_event_file_name(1));
            expected.extend(dir.ancestors().map(|name| on("fsync", name)));
            for appended in ["first", "second"] {
                expected.extend([on("write", &file), on("fdatasync", &file)]);
                expected.push(Seen::Said(appended.to_owned()));
            }
            directories.extend(dir.ancestors().map(Path::to_path_buf));
            files.push(file);
        }
        let (appends, start) = seen.split_at(expected.len());
        assert_eq!(appends, expected);
        let (flushed, named) = start.split_at(files.len());
        for file in &files {
            assert!(flushed.contains(&on("fdatasync", file)), "{flushed:?}");
        }
        let directories: Vec<_> = directories.iter().map(|name| on("fsync", name)).collect();
        assert_eq!(named, directories);
    }

    /// The files of `count` streams of the log at `root`, each written and
    /// not flushed.
    fn written(root: &Path, count: usize) -> Vec<PathBuf> {
        let log = Log::new(root);
        let write = |n| {
            let dir = log.stream_dir(&of(&format!("stream-{n}")));
            std::fs::create_dir_all(&dir).expect("the stream's directory is made");
            let file = dir.join(archivist_layout_event_file_name(1));
            std::fs::write(&file, lines(1..=1)).expect("the file is written");
            file
        };
        (0..count).map(write).collect()
    }

    /// Each flush is held up, so that the next one begins before it has ended
    /// unless it waits for it.
    #[test]
    fn a_start_flushes_several_files_at_once() {
        let test = "log::tests::a_start_flushes_several_files_at_once";
        let root = a_place();
        let trace = root.with_extension("trace");
        let slow = [
            "strace",
            "-f",
            "-qq",
            "-o",
            trace.to_str().expect("a path of letters"),
            "-e",
            "trace=fdatasync",
            "-e",
            "inject=fdatasync:delay_enter=500000",
        ];
        std::fs::create_dir_all(&root).expect("the test's directory is made");
        let Some(ran) = traced::again(test, &slow, &root) else {
            let root = std::env::temp_dir();
            written(&root, 4);
            Log::new(&root).flush().expect("the log is flushed");
            return;
        };
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");
        let calls = std::fs::read_to_string(&trace).expect("the trace is read");
        std::fs::remove_file(&trace).expect("the trace is removed");

        assert!(ran.status.success(), "{ran:?}");
        let begun = calls
            .lines()
            .take_while(|line| line.ends_with("<unfinished ...>"));
        assert!(begun.count() > 1, "{calls}");
    }

    /// The pipe is held open here: opening it would otherwise wait for somebody
    /// to write to it, and it can't be flushed.
    #[test]
    fn a_start_passes_over_a_pipe_in_the_place_of_a_file() {
        let root = a_place();
        let file = written(&root, 1).remove(0);
        std::fs::remove_file(&file).expect("the file is taken away");
        let made = std::process::Command::new("mkfifo").arg(&file).status();
        assert!(made.expect("mkfifo runs").success());
        let held = File::options().read(true).write(true).open(&file);
        let flushed = Log::new(&root).flush();
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        held.expect("the pipe is held open");
        flushed.expect("the rest is flushed");
    }

    #[test]
    fn a_start_whose_flush_of_one_file_fails_says_which() {
        let test = "log::tests::a_start_whose_flush_of_one_file_fails_says_which";
        let root = a_place();
        std::fs::create_dir_all(&root).expect("the test's directory is made");
        let files = written(&root, 100);
        let one = files[70].to_str().expect("a path of letters");
        let failing = [
            "strace",
            "-f",
            "-qq",
            "-o",
            "/dev/null",
            "-P",
            one,
            "-e",
            "trace=fdatasync",
            "-e",
            "inject=fdatasync:error=EIO",
        ];
        let Some(ran) = traced::again(test, &failing, &root) else {
            let flushed = Log::new(&std::env::temp_dir()).flush();
            println!("{}", flushed.expect_err("one file is not flushed"));
            return;
        };
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        let printed = String::from_utf8_lossy(&ran.stdout);
        assert!(ran.status.success(), "{printed}");
        assert!(
            printed.contains(&format!("cannot flush {one}")),
            "{printed}"
        );
    }

    #[test]
    fn events_appended_together_go_on_in_the_next_file() {
        let most = *EVENTS_PER_FILE;
        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-full-stream");
        let dir = log.stream_dir(stream);
        std::fs::create_dir_all(&dir).expect("the stream's directory is made");
        let file = |number: u64| dir.join(archivist_layout_event_file_name(number));
        std::fs::write(file(1), lines(1..=most - 1)).expect("the first file is written");
        let appended = log.append(stream, vec![an_event(); 3]);
        let nothing = log.append(&of("no-such-stream"), Vec::new());
        let held = [1, 2].map(|number| std::fs::read_to_string(file(number)));
        let begun = log.stream_dir(&of("no-such-stream")).exists();
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        let appended = appended.expect("they are appended");
        let sequences: Vec<_> = appended
            .events
            .iter()
            .filter_map(super::sequence_of)
            .collect();
        assert_eq!(sequences, [most, most + 1, most + 2]);
        assert_eq!(appended.changed, [file(1), file(2)]);
        let counted = held.map(|held| held.expect("the file is read").lines().count() as u64);
        assert_eq!(counted, [most, 2]);
        assert_eq!(
            nothing.expect("nothing is appended").changed,
            Vec::<PathBuf>::new()
        );
        assert!(!begun);
    }

    #[test]
    fn an_append_whose_file_is_gone_is_refused_and_does_not_begin_it_again() {
        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-stream");
        log.append(stream, vec![an_event()])
            .expect("it is appended");
        let dir = log.stream_dir(stream);
        let path = dir.join(archivist_layout_event_file_name(1));
        std::fs::remove_file(&path).expect("the file is taken away");
        let refused = log.append(stream, vec![an_event()]).is_err();
        let begun = path.exists();
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert!(refused);
        assert!(!begun);
    }

    /// A reader of the stream is answered with a page of events, in which each
    /// is nested two levels deeper than in the log.
    #[test]
    fn an_event_that_could_not_be_read_back_in_a_page_of_events_is_refused() {
        let root = a_place();
        let mut log = Log::new(&root);
        let stream = &of("a-stream");
        let nested = |levels: usize| {
            let mut event = an_event();
            let nested = (0..levels).fold(json!(1), |inner, _| json!([inner]));
            event.insert("payload".into(), json!({ "nested": nested }));
            event
        };
        let deepest_read = 123;
        let refused = [deepest_read + 1, deepest_read + 3]
            .map(|levels| log.append(stream, vec![nested(levels)]).is_err());
        let appended = log.append(stream, vec![nested(deepest_read)]);
        let read = read(&log, stream);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert_eq!(refused, [true, true]);
        assert_eq!(
            appended.expect("it is appended").events[0]["metadata"],
            json!({ "sequenceNumber": 1 })
        );
        let (events, notes) = read.expect("the stream is read");
        assert_eq!((events.len(), notes.len()), (1, 0));
        let page = json!({ "events": events }).to_string();
        serde_json::from_str::<serde_json::Value>(&page).expect("a page of it is read");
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
                log.append(stream, vec![an_event()])
                    .expect("it is appended");
            }
            let count = |path: &Path| {
                let held = std::fs::read_to_string(path).expect("the file is read");
                held.lines().count() as u64
            };
            let (in_the_first, in_the_second) = (count(&first), count(&second));
            let last = log
                .last_sequence(stream)
                .expect("the stream stands somewhere");
            let (events, _) = read(&log, stream).expect("the stream is read");
            std::fs::remove_dir_all(&root).expect("the test's directory is removed");

            assert_eq!(in_the_first, most, "cut: {cut}");
            assert_eq!(in_the_second, if cut { 3 } else { 2 }, "cut: {cut}");
            assert_eq!(last, most + 2, "cut: {cut}");
            let sequences = events.iter().filter_map(super::sequence_of);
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
            let appended = log.append(stream, vec![an_event()]);
            let a_third = file(3).exists();
            std::fs::remove_dir_all(&root).expect("the test's directory is removed");

            assert_eq!(last.expect("the stream stands somewhere"), most, "{begun}");
            assert_eq!(
                appended.expect("it is appended").events[0]["metadata"],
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
        log.append(stream, vec![an_event()])
            .expect("it fills the file");
        // The log now takes the first file for the last, and it is full.
        let theirs = lines(most + 1..=most + 1);
        std::fs::write(file(2), &theirs).expect("another file is put there");

        let refused = log.append(stream, vec![an_event()]).is_err();
        let kept = std::fs::read_to_string(file(2)).expect("the file is read");
        let appended = log.append(stream, vec![an_event()]);
        let read = read(&log, stream);
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert!(refused);
        assert_eq!(kept, theirs);
        assert!(appended.is_ok());
        let (events, _) = read.expect("the stream is read");
        let sequences = events.iter().filter_map(super::sequence_of);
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
            record
                .append(vec![created.clone()])
                .expect("it is appended");
        }
        let looped = record.log.stream_dir(&of("other"));
        std::fs::remove_dir_all(&looped).expect("its directory is taken away");
        std::os::unix::fs::symlink(&looped, &looped).expect("a link to itself is made");
        let rebuilt = record.rebuild();
        let kept = record.views.get("other");
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        let rebuilt = rebuilt.expect("the views are rebuilt");
        assert_eq!(rebuilt.views, 1);
        let failed: Vec<_> = rebuilt
            .unread
            .failed
            .iter()
            .map(|(stream, _)| stream)
            .collect();
        assert_eq!(failed, ["resources/other"]);
        assert!(kept.expect("its view is read").is_some());
    }

    fn of_a_conversation(id: &str) -> StreamName {
        StreamName::Conversation(ConversationId::new(id).expect("an id"))
    }

    fn of_somebody() -> StreamName {
        StreamName::Principal(PrincipalDid::new(SOMEBODY).expect("a DID"))
    }

    /// Its directory may hold a file that is still being written.
    #[test]
    fn what_is_staged_of_a_stream_is_its_file_and_not_its_directory() {
        let root = a_place();
        let mut log = Log::new(&root);
        for stream in [
            of("res-1"),
            StreamName::Vocabulary,
            of_somebody(),
            of_a_conversation("c-1"),
        ] {
            let dir = log.stream_dir(&stream);
            let file = dir.join(archivist_layout_event_file_name(1));
            for nth in ["first", "second"] {
                let appended = log.append(&stream, vec![an_event()]);
                let staged = appended.expect("it is appended").changed;
                assert_eq!(staged, [file.as_path()], "the {nth} event of {stream}");
            }
        }
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");
    }

    /// The texts given to models are beside the conversations' shards. A message
    /// is beside its conversation's events, and an anchored text beside its
    /// resource's. None of them is a stream.
    #[test]
    fn streams_are_listed_and_the_files_kept_with_them_are_none() {
        let root = a_place();
        let mut log = Log::new(&root);
        let (resource, conversation) = (of("res-1"), of_a_conversation("c-1"));
        for stream in [&resource, &conversation] {
            log.append(stream, vec![an_event()])
                .expect("it is appended");
        }
        let beside = |path: PathBuf| {
            std::fs::create_dir_all(path.parent().expect("it is in a directory"))
                .expect("the directory is made");
            std::fs::write(path, "Hello").expect("the file is written");
        };
        beside(root.join(archivist_layout_files_given_text_path("ab12")));
        beside(
            log.stream_dir(&conversation)
                .join("167a862cf334a87ab0f9742e837dfef8"),
        );
        beside(root.join(archivist_layout_files_anchored_text_path(
            &shard_path("res-1"),
            "res-1",
            "ab12",
        )));
        beside(log.stream_dir(&resource).join(".half-written.tmp"));
        let stray = log.conversations().join("notes");
        std::fs::create_dir(&stray).expect("a directory that is no shard is made");

        let listed = log.streams();
        let misplaced = log.misplaced();
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");
        let listed = listed.expect("the streams are listed");
        let streams = [StreamName::Vocabulary, resource, conversation];
        assert_eq!(listed.names, streams);
        assert_eq!(listed.notes.len(), 1, "{:?}", listed.notes);
        assert!(listed.notes[0].contains(&stray.display().to_string()));
        assert_eq!(misplaced.expect("the tree is looked through"), None);
    }

    /// The line of an event `did` sent.
    fn sent_by(did: &str) -> String {
        line_of(stored(sent(PrincipalProfiled::NAME, did), 1))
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
        let log = Log::new(Path::new(""));
        let at = |stream: &StreamName| log.stream_dir(stream).display().to_string();
        let (one, other, somebodys) = (at(&of("one")), at(&of("other")), at(&of_somebody()));
        let conversation = at(&of_a_conversation("c-1"));
        let another = at(&of_a_conversation("c-2"));
        let anothers = sent_by("did:web:example.org:users:another");
        let theirs = sent_by(SOMEBODY);
        let first = &archivist_layout_event_file_name(1);
        let second = &archivist_layout_event_file_name(2);
        for (dir, held) in [
            (&one, &anothers),
            (&conversation, &anothers),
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
        let shard_of_another = another.strip_suffix("/c-2").expect("its id is its name");
        let empty = String::new();
        let folder = &LAYOUT.folder;
        let [resources, principals, conversations, given_texts] = [
            log.resources(),
            log.principals(),
            log.conversations(),
            log.given_texts(),
        ]
        .map(|dir| dir.display().to_string());
        for (dir, held) in [
            (&somebodys, &anothers),
            (&format!("{shard_of_other}/one"), &theirs),
            (&format!("{one}/one"), &empty),
            (&format!("{shard_of_another}/c-1"), &empty),
            (&format!("{shard_of_another}/C-2"), &empty),
            (&conversations, &empty),
            (&given_texts, &empty),
            (&format!("{conversations}/c-1"), &empty),
            (&format!("{}/words", at(&StreamName::Vocabulary)), &empty),
            (&resources, &empty),
            (&format!("{resources}/words"), &empty),
            (&format!("{principals}/ab/cd/ada"), &empty),
            (&format!("{folder}/logs"), &empty),
            (folder, &empty),
        ] {
            assert!(is_misplaced(dir, first, held), "{dir}: {held}");
            assert!(is_misplaced(dir, second, held), "{dir}: {held}");
        }
        let logs = &format!("{folder}/logs");
        for (dir, file) in [
            (folder.as_str(), "notes.jsonl"),
            (logs, "events.jsonl"),
            (logs, "events-1.jsonl"),
            ("", first),
            ("exports", first),
        ] {
            assert!(!is_misplaced(dir, file, "kept\n"), "{dir}/{file}");
        }
        let nowhere = Log::new(&a_place()).misplaced();
        assert_eq!(nowhere.expect("there is nothing to look through"), None);
    }

    /// The directories of so many resources' streams below `root`, each with a
    /// file in it and none in the first shard of another.
    fn streams_apart(root: &Path, count: usize) -> Vec<PathBuf> {
        let log = Log::new(root);
        let mut firsts = BTreeSet::new();
        let dirs = (0..).map(|n| log.stream_dir(&of(&format!("text-{n}"))));
        let apart = dirs.filter(|dir| firsts.insert(dir.ancestors().nth(2).map(Path::to_path_buf)));
        let streams: Vec<PathBuf> = apart.take(count).collect();
        for dir in &streams {
            std::fs::create_dir_all(dir).expect("the stream's directory is made");
            std::fs::write(dir.join(archivist_layout_event_file_name(1)), lines(1..=1))
                .expect("its file is written");
        }
        streams
    }

    #[test]
    fn a_misplaced_event_file_is_found_wherever_it_is_among_many_streams() {
        let root = a_place();
        let streams = streams_apart(&root, 3 * READ_AT_ONCE + 1);
        let log = Log::new(&root);
        let found = || log.misplaced().expect("the tree is looked through");
        let nowhere = found();
        let misplaced: Vec<PathBuf> = streams
            .iter()
            .map(|stream| {
                let below = stream.join("below");
                std::fs::create_dir(&below).expect("the directory is made");
                below.join(archivist_layout_event_file_name(1))
            })
            .collect();
        let named: Vec<Option<String>> = misplaced
            .iter()
            .map(|file| {
                std::fs::write(file, "").expect("the file is written");
                let named = found();
                std::fs::remove_file(file).expect("the file is removed");
                named
            })
            .collect();
        for file in &misplaced {
            std::fs::write(file, "").expect("the file is written");
        }
        let one_of_them = found();
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");

        assert_eq!(nowhere, None);
        let within = |file: &PathBuf| {
            let within = file.strip_prefix(&root).expect("it is below the root");
            Some(within.display().to_string())
        };
        let expected: Vec<Option<String>> = misplaced.iter().map(within).collect();
        assert_eq!(named, expected);
        assert!(expected.contains(&one_of_them), "{one_of_them:?}");
    }

    /// What is in one that is no stream's cannot be told, and might be events.
    #[test]
    fn a_directory_that_cannot_be_listed_ends_the_search_unless_it_is_a_streams() {
        let test =
            "log::tests::a_directory_that_cannot_be_listed_ends_the_search_unless_it_is_a_streams";
        let root = a_place();
        let streams = streams_apart(&root, 2 * READ_AT_ONCE);
        let stream = &streams[READ_AT_ONCE + 7];
        let shard = stream.parent().expect("it is in a shard");
        for (unlisted, said) in [
            (stream.as_path(), "looked through: None".to_owned()),
            (shard, format!("cannot list {}", shard.display())),
        ] {
            let failing = [
                "strace",
                "-f",
                "-qq",
                "-o",
                "/dev/null",
                "-P",
                unlisted.to_str().expect("a path of letters"),
                "-e",
                "trace=getdents64",
                "-e",
                "inject=getdents64:error=EIO",
            ];
            let Some(ran) = traced::again(test, &failing, &root) else {
                match Log::new(&std::env::temp_dir()).misplaced() {
                    Ok(misplaced) => println!("looked through: {misplaced:?}"),
                    Err(error) => println!("{error}"),
                }
                return;
            };
            let printed = String::from_utf8_lossy(&ran.stdout);
            assert!(ran.status.success() && printed.contains(&said), "{printed}");
        }
        std::fs::remove_dir_all(&root).expect("the test's directory is removed");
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
