//! Uploads whose files have other names. Some cross, in the middle of one that is
//! refused, with what reaches its file by another; some have two files for one
//! place, or one for a place a resource holds. A linked directory gives a file a
//! second name on every disk; one that ignores case gives it more.

mod anchored_text;
mod conversations;
mod fields;
mod held_once;
mod instrument;
mod jobs;
mod listed;
mod media_type;
mod unread;

use super::{Sent, added, recorded};
use crate::archivist::{Archivist, locked, representations, text};
use crate::content::tests::a_directory_none_is_written_in;
use crate::{bus, content};
use axum::body::Body;
use axum::extract::Request;
use axum::http::{StatusCode, header};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::spawn_blocking;
use xynolog::bus::operation;
use xynolog::channels::{
    Channel, MarkArchive, MarkUnarchive, YieldCloneCreate, YieldClonePersist,
    YieldCloneTokenRequested, YieldCreate, YieldUpdate,
};
use xynolog::service_texts::archivist_derived_files_storage_uri_path;
use xynolog_archivist_record::index::UriIndex;
use xynolog_archivist_record::kb::Committed;
use xynolog_archivist_record::names::Ways;
use xynolog_archivist_record::record::Record;
use xynolog_archivist_record::shard::shard_path;
use xynolog_archivist_record::{LAYOUT, Object};
use xynolog_archivist_staging::{Bounds, staging_for};
use xynolog_core::streams::StreamName;

const PERSON: &str = "did:web:kb.example:users:alice%40kb.example";
const DRAWING: &str = "application/vnd.apple.drawing";
const PDF: &str = "application/pdf";
const STROKES: &[u8] = b"a sketch, as its strokes";
const PICTURE: &[u8] = b"a sketch, as a picture";
const PLACE: &str = "file://sketches/a.drawing";
const OTHER_NAME: &str = "file://linked/a.drawing";

fn object(value: Value) -> Object {
    let Value::Object(object) = value else {
        unreachable!("it is written as an object")
    };
    object
}

/// An Archivist on a temporary working tree, removed when the test ends, in
/// which the directory `sketches` is `Sketches` too, on any disk, `linked` is a
/// link to it, and `later` is one to a directory that is not there.
struct Kb {
    base: PathBuf,
    archivist: Archivist,
    _facts: UnboundedReceiver<Object>,
}

/// An Archivist on the working tree in `base`, and the facts it publishes.
fn started(base: &Path) -> (Archivist, UnboundedReceiver<Object>) {
    let (root, state) = (base.join("kb"), base.join("state"));
    let config = serde_json::from_value(json!({
        "gatewayUrl": "http://gateway.test",
        "identity": { "issuer": "http://issuer.test" },
        "root": root,
        "stateHome": state,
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
    let (facts, published) = tokio::sync::mpsc::unbounded_channel();
    let archivist = Archivist::new(config, root, committed, record, staging, facts, usize::MAX);
    (archivist, published)
}

impl Kb {
    fn new() -> Kb {
        let base = std::env::temp_dir().join(format!("xynolog-surface-{}", uuid::Uuid::new_v4()));
        let (root, state) = (base.join("kb"), base.join("state"));
        for directory in [&root.join("sketches"), &state] {
            std::fs::create_dir_all(directory).expect("the directory is made");
        }
        for (directory, link) in [
            ("sketches", "linked"),
            ("./sketches", "dotted"),
            ("sketches", "Sketches"),
            ("drawings", "later"),
        ] {
            match symlink(directory, root.join(link)) {
                Ok(()) => {}
                // The disk ignores case, and has the name already.
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => panic!("{link}: {error}"),
            }
        }
        let (archivist, facts) = started(&base);
        Kb {
            base,
            archivist,
            _facts: facts,
        }
    }

    /// Another Archivist on the same working tree, which has read its
    /// conversations.
    fn restart(&mut self) {
        (self.archivist, self._facts) = started(&self.base);
        let unread = self.archivist.record().read_conversations();
        assert!(unread.expect("they are read").failed.is_empty());
    }

    /// Every event of a resource, oldest first.
    fn events_of(&self, resource: &str) -> Vec<Object> {
        let events = self.archivist.events(resource, |events| events.collect());
        events.expect("its events are read")
    }

    fn path(&self, uri: &str) -> PathBuf {
        self.archivist
            .content
            .resolve(uri)
            .expect("the URI names a place")
    }

    /// Send a command, and answer whether it was done.
    async fn done(&self, channel: &str, command: Value) -> bool {
        let reply = bus::handle(&self.archivist, channel, &object(command))
            .await
            .expect("the command is answered");
        reply.channel == operation(channel).expect("it is an operation").result
    }

    /// A token to clone `resource` with.
    async fn token(&self, resource: &str) -> String {
        let command = object(json!({ "resourceId": resource }));
        let reply = bus::handle(&self.archivist, YieldCloneTokenRequested::NAME, &command)
            .await
            .expect("the command is answered");
        let token = reply.payload["response"]["token"].as_str();
        token.expect("it is given one").to_owned()
    }

    /// A resource whose display is a picture, `bytes` at `uri`, by its id.
    async fn resource(&self, uri: &str, bytes: &[u8]) -> String {
        self.shown_as("image/png", uri, bytes).await
    }

    /// A resource whose display is of the media type `format`, `bytes` at `uri`,
    /// by its id.
    async fn shown_as(&self, format: &str, uri: &str, bytes: &[u8]) -> String {
        let (key, fields) = (uri, [("storageUri", uri), ("format", format)]);
        let answer = recorded(&self.archivist, upload(key, &fields, bytes, &[])).await;
        assert_eq!(answer.status(), StatusCode::OK);
        super::keyed_id(PERSON, key).to_string()
    }

    /// The storage URI of each file the record holds, in a resource that is not
    /// archived, that is not in the working tree with the bytes recorded.
    fn lost(&self) -> Vec<String> {
        let streams = self.archivist.streams().expect("the streams are listed");
        let mut lost = Vec::new();
        for (stream, _) in streams {
            let StreamName::Resource(id) = stream else {
                continue;
            };
            let view = self
                .archivist
                .held_view(&id)
                .expect("the view is read")
                .expect("a resource has a view");
            if view["resource"]["archived"] == json!(true) {
                continue;
            }
            for held in representations(&view) {
                let uri = text(held, "storageUri").expect("it is a file");
                let there = std::fs::read(self.path(uri)).ok();
                if there.as_deref().map(content::checksum).as_deref() != text(held, "checksum") {
                    lost.push(uri.to_owned());
                }
            }
        }
        lost
    }

    /// The storage URIs of the files `resource_id` holds.
    fn held(&self, resource_id: &str) -> Vec<String> {
        let view = self
            .archivist
            .held_view(resource_id)
            .expect("the view is read")
            .expect("the resource has a view");
        representations(&view)
            .filter_map(|held| text(held, "storageUri"))
            .map(str::to_owned)
            .collect()
    }
}

impl Drop for Kb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// An upload whose body is `fields` and `files`, sent under `key`.
fn sent(key: &str, fields: &[(&str, &str)], files: &[(&str, &[u8])]) -> Sent {
    Sent {
        principal: PERSON.to_owned(),
        key: key.to_owned(),
        request: multipart(fields, files),
    }
}

/// A request whose multipart body is `fields` and `files`.
fn multipart(fields: &[(&str, &str)], files: &[(&str, &[u8])]) -> Request {
    let mut body = Vec::new();
    let mut part = |disposition: String, bytes: &[u8]| {
        body.extend_from_slice(
            format!("--parts\r\nContent-Disposition: form-data; {disposition}\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    };
    for (name, value) in fields {
        part(format!("name=\"{name}\""), value.as_bytes());
    }
    for (name, bytes) in files {
        part(format!("name=\"{name}\"; filename=\"sent\""), bytes);
    }
    body.extend_from_slice(b"--parts--\r\n");
    Request::builder()
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=parts")
        .body(Body::from(body))
        .expect("the request is made")
}

/// An upload of a resource whose display holds `bytes`, and which brings
/// `STROKES` to each of `further`.
fn upload(key: &str, fields: &[(&str, &str)], bytes: &[u8], further: &[&str]) -> Sent {
    let further: Vec<(&str, &[u8])> = further.iter().map(|uri| (*uri, STROKES)).collect();
    upload_of(key, fields, bytes, &further)
}

/// An upload of a resource whose display holds `bytes`, and which brings to
/// each URI of `further` the bytes beside it.
fn upload_of(key: &str, fields: &[(&str, &str)], bytes: &[u8], further: &[(&str, &[u8])]) -> Sent {
    let described: Vec<Value> = further
        .iter()
        .map(|(uri, _)| json!({ "format": DRAWING, "rel": "source", "storageUri": uri }))
        .collect();
    let described = Value::Array(described).to_string();
    let mut fields = [&[("name", key)], fields].concat();
    let mut files = vec![("file", bytes)];
    if !further.is_empty() {
        fields.push(("representationFields", &described));
        files.extend(further.iter().map(|(_, bytes)| ("representation", *bytes)));
    }
    sent(key, &fields, &files)
}

/// `STROKES`, to add to a resource at `uri`.
fn addition(uri: &str) -> Sent {
    let fields = [("storageUri", uri), ("format", DRAWING), ("rel", "source")];
    sent("an addition", &fields, &[("file", STROKES)])
}

/// Run a test where file operations are done one at a time, in the order they
/// are begun.
fn by_hand(test: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("the runtime is built")
        .block_on(test);
}

#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

enum Went<T> {
    Done(T),
    On,
    /// It waits for something that is no file operation: for another's hold.
    Waits,
}

/// Go on with `work` as far as the next file operation it begins, which is over
/// when this answers. The one thread that does them is kept busy until `work`
/// has gone as far as it can without it.
async fn go_on<T>(work: Pin<&mut impl Future<Output = T>>) -> Went<T> {
    let (free, busy) = std::sync::mpsc::channel::<()>();
    let kept = spawn_blocking(move || busy.recv());
    let woken = Arc::new(Woken::default());
    let went = work.poll(&mut Context::from_waker(&Waker::from(Arc::clone(&woken))));
    drop(free);
    let _ = kept.await.expect("the thread is let go");
    spawn_blocking(|| ()).await.expect("what was begun is over");
    match went {
        Poll::Ready(answer) => Went::Done(answer),
        Poll::Pending if woken.0.load(Ordering::SeqCst) => Went::On,
        Poll::Pending => Went::Waits,
    }
}

/// Go on with `work` to its end, or until it waits for another's hold.
async fn as_far_as_it_goes<T>(mut work: Pin<&mut impl Future<Output = T>>) -> Option<T> {
    loop {
        match go_on(work.as_mut()).await {
            Went::Done(answer) => return Some(answer),
            Went::On => {}
            Went::Waits => return None,
        }
    }
}

/// Go on with `work`, which does not end meanwhile, until `there` is so.
async fn until<T>(mut work: Pin<&mut impl Future<Output = T>>, there: impl Fn() -> bool) {
    while !there() {
        assert!(matches!(go_on(work.as_mut()).await, Went::On), "it goes on");
    }
}

/// What `other` answers when it crosses an upload that is refused: begun once
/// the upload has put a file at `PLACE`, gone on with as far as it goes before
/// the upload is refused, and to its end after. And whether it waited.
async fn crossed<T>(kb: &Kb, other: impl Future<Output = T>) -> (T, bool) {
    let shown = "file://refused.png";
    let fields = [("storageUri", shown), ("format", "image/png")];
    // Its directory is not there, so only storing a file there shows that its
    // name is too long.
    let unstorable = format!("file://not-there/{}", "x".repeat(300));
    let further = [(PLACE, STROKES), (&unstorable, b"others")];
    let upload = upload_of("refused", &fields, PICTURE, &further);
    let mut upload = pin!(recorded(&kb.archivist, upload));
    until(upload.as_mut(), || kb.path(PLACE).exists()).await;
    let mut other = pin!(other);
    let answer = as_far_as_it_goes(other.as_mut()).await;
    let refused = as_far_as_it_goes(upload)
        .await
        .expect("the upload waits for nobody");
    assert_eq!(refused.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!kb.path(shown).exists(), "its display is taken out too");
    match answer {
        Some(answer) => (answer, false),
        None => {
            let answer = as_far_as_it_goes(other).await;
            (answer.expect("it waits for nobody but the upload"), true)
        }
    }
}

#[test]
fn a_refused_upload_takes_out_no_file_added_to_a_resource_by_its_other_name() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource("file://a.png", PICTURE).await;
        let added = added(&kb.archivist, &resource, addition(OTHER_NAME));
        let (answer, _) = crossed(&kb, added).await;
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(kb.held(&resource), ["file://a.png", OTHER_NAME]);
        assert_eq!(kb.lost(), [""; 0]);
    });
}

#[test]
fn a_refused_upload_takes_out_no_file_another_upload_brought_by_its_other_name() {
    for (what, display, further) in [
        ("as its display", OTHER_NAME, [].as_slice()),
        ("beside its display", "file://a.png", &[OTHER_NAME]),
    ] {
        by_hand(async {
            let kb = Kb::new();
            let fields = [("storageUri", display), ("format", "image/png")];
            let other = recorded(&kb.archivist, upload("recorded", &fields, PICTURE, further));
            let (answer, _) = crossed(&kb, other).await;
            assert_eq!(answer.status(), StatusCode::OK, "{what}");
            let resource = super::keyed_id(PERSON, "recorded");
            assert_eq!(kb.held(&resource), [&[display], further].concat(), "{what}");
            assert_eq!(kb.lost(), [""; 0], "{what}");
        });
    }
}

/// An upload that makes a copy with `token`, at `uri`.
fn copy(token: &str, uri: &str) -> Sent {
    let fields = [
        ("storageUri", uri),
        ("format", "image/png"),
        ("cloneToken", token),
    ];
    upload(uri, &fields, PICTURE, &[])
}

#[test]
fn a_copy_whose_token_another_spends_meanwhile_leaves_no_file() {
    by_hand(async {
        let kb = Kb::new();
        let source = kb.resource("file://a.png", PICTURE).await;
        let token = kb.token(&source).await;
        let (one, other) = ("file://one.png", "file://other.png");
        let mut first = pin!(recorded(&kb.archivist, copy(&token, one)));
        until(first.as_mut(), || kb.path(one).exists()).await;
        let mut second = pin!(recorded(&kb.archivist, copy(&token, other)));
        assert!(as_far_as_it_goes(second.as_mut()).await.is_none());
        let first = as_far_as_it_goes(first).await.expect("it is answered");
        assert_eq!(first.status(), StatusCode::OK);
        let second = as_far_as_it_goes(second).await.expect("it is answered");
        assert_eq!(second.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!kb.path(other).exists());
    });
}

#[test]
fn a_copy_whose_token_runs_out_as_its_file_is_stored_leaves_no_file() {
    by_hand(async {
        let kb = Kb::new();
        let source = kb.resource("file://a.png", PICTURE).await;
        let token = kb.token(&source).await;
        let place = "file://one.png";
        let mut upload = pin!(recorded(&kb.archivist, copy(&token, place)));
        until(upload.as_mut(), || kb.path(place).exists()).await;
        locked(&kb.archivist.tokens)
            .get_mut(&token)
            .expect("it is not spent yet")
            .expires_at = jiff::Timestamp::UNIX_EPOCH;
        let refused = as_far_as_it_goes(upload).await.expect("it is answered");
        assert_eq!(refused.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!kb.path(place).exists());
    });
}

/// What follows the event that records it fails. Sent again, it records the
/// file it left.
#[test]
fn an_upload_takes_nothing_out_once_the_log_has_its_resource() {
    by_hand(async {
        let kb = Kb::new();
        let shown = "file://a.png";
        let entry = archivist_derived_files_storage_uri_path(
            &shard_path(shown),
            &content::checksum(shown.as_bytes()),
        );
        // Nothing is read there, and nothing can be written.
        let entries = kb.base.join("state").join(entry);
        let entries = entries.parent().expect("an entry is in a directory");
        let index = entries.parent().expect("that is in another");
        std::fs::create_dir_all(index).expect("the index's directory is made");
        symlink("nothing-is-here", entries).expect("the link is made");
        let fields = [("storageUri", shown), ("format", "image/png")];
        let made = super::keyed_id(PERSON, "half recorded").to_string();
        for (answer, held) in [
            (StatusCode::INTERNAL_SERVER_ERROR, [shown].as_slice()),
            (StatusCode::OK, &[shown, PLACE]),
        ] {
            let sent = upload("half recorded", &fields, PICTURE, &[PLACE]);
            assert_eq!(recorded(&kb.archivist, sent).await.status(), answer);
            assert_eq!(kb.held(&made), held);
            let there = std::fs::read(kb.path(PLACE)).expect("the further file is there");
            assert_eq!(there, STROKES);
        }
    });
}

/// The file is the refused upload's, so once it is taken out there is none to
/// record.
#[test]
fn a_command_does_not_take_a_refused_uploads_file_into_the_record_by_its_other_name() {
    let of_the_file = json!({
        "_userId": PERSON,
        "name": "A sketch",
        "format": DRAWING,
        "storageUri": OTHER_NAME,
        "contentChecksum": content::checksum(STROKES),
        "byteSize": STROKES.len(),
    });
    for channel in [YieldCreate::NAME, YieldClonePersist::NAME] {
        by_hand(async {
            let kb = Kb::new();
            let resource = kb.resource("file://a.png", PICTURE).await;
            let mut command = of_the_file.clone();
            command["resourceId"] = json!(resource);
            command["parentResourceId"] = json!(resource);
            let before = kb.archivist.streams().expect("the streams are listed");
            let (done, _) = crossed(&kb, kb.done(channel, command)).await;
            assert!(!done, "{channel}");
            let after = kb.archivist.streams().expect("the streams are listed");
            assert_eq!(after, before, "{channel} records nothing");
        });
    }
}

#[test]
fn files_that_are_not_taken_out_again_are_stored_beside_each_other() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource("file://a.png", PICTURE).await;
        let mut first = pin!(added(&kb.archivist, &resource, addition(PLACE)));
        until(first.as_mut(), || kb.path(PLACE).exists()).await;
        let fields = [("storageUri", "file://b.png"), ("format", "image/png")];
        let second = recorded(&kb.archivist, upload("b", &fields, PICTURE, &[]));
        let second = as_far_as_it_goes(pin!(second)).await;
        assert_eq!(
            second.expect("it does not wait for the first").status(),
            StatusCode::OK
        );
        let first = as_far_as_it_goes(first).await;
        assert_eq!(
            first.expect("nor the first for it").status(),
            StatusCode::OK
        );
        assert_eq!(kb.lost(), [""; 0]);
    });
}

#[test]
fn a_command_that_takes_no_file_into_the_record_does_not_wait_for_an_upload() {
    for channel in [MarkArchive::NAME, MarkUnarchive::NAME] {
        by_hand(async {
            let kb = Kb::new();
            let resource = kb.resource("file://a.png", PICTURE).await;
            let command = json!({ "_userId": PERSON, "resourceId": resource });
            let (done, waited) = crossed(&kb, kb.done(channel, command)).await;
            assert!(done, "{channel}");
            assert!(!waited, "{channel}");
        });
    }
}

/// A disk may have names for the upload's files that we do not know them by, so
/// it is waited for whatever the place.
#[test]
fn what_takes_a_file_into_the_record_waits_for_an_upload_with_further_files_wherever_it_goes() {
    let (shown, elsewhere) = ("file://a.png", "file://elsewhere.png");
    for channel in [
        YieldCreate::NAME,
        YieldClonePersist::NAME,
        YieldUpdate::NAME,
        YieldCloneCreate::NAME,
    ] {
        by_hand(async {
            let kb = Kb::new();
            let resource = kb.resource(shown, PICTURE).await;
            let command = json!({ "_userId": PERSON, "resourceId": resource, "storageUri": shown });
            let (_, waited) = crossed(&kb, kb.done(channel, command)).await;
            assert!(waited, "{channel}");
        });
    }
    let fields = [("storageUri", elsewhere), ("format", "image/png")];
    for (what, further) in [
        ("an upload", [].as_slice()),
        ("one with further files", &["file://further.drawing"]),
    ] {
        by_hand(async {
            let kb = Kb::new();
            let sent = upload("elsewhere", &fields, PICTURE, further);
            let (answer, waited) = crossed(&kb, recorded(&kb.archivist, sent)).await;
            assert_eq!((answer.status(), waited), (StatusCode::OK, true), "{what}");
        });
    }
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource(shown, PICTURE).await;
        let added = added(&kb.archivist, &resource, addition(elsewhere));
        let (answer, waited) = crossed(&kb, added).await;
        assert_eq!((answer.status(), waited), (StatusCode::OK, true));
    });
}

/// What `other` answers, and whether an upload with further files, begun once
/// that is at work, waits until it is over.
async fn waited_for<T>(kb: &Kb, other: impl Future<Output = T>) -> (T, bool) {
    let mut other = pin!(other);
    assert!(
        matches!(go_on(other.as_mut()).await, Went::On),
        "it is at work"
    );
    let fields = [("storageUri", "file://b.png"), ("format", "image/png")];
    let sent = upload("b", &fields, PICTURE, &["file://further.drawing"]);
    let mut upload = pin!(recorded(&kb.archivist, sent));
    let at_once = as_far_as_it_goes(upload.as_mut()).await;
    let over = as_far_as_it_goes(other).await;
    let over = over.expect("it does not wait for the upload");
    let waited = at_once.is_none();
    let answer = match at_once {
        Some(answer) => answer,
        None => {
            let answer = as_far_as_it_goes(upload).await;
            answer.expect("it waits for nobody else")
        }
    };
    assert_eq!(answer.status(), StatusCode::OK);
    (over, waited)
}

/// The place the other takes may have a name we do not know it by, so it looks
/// for no place and puts no file at one meanwhile.
#[test]
fn an_upload_with_further_files_waits_for_what_is_taking_a_file_into_the_record() {
    let (shown, elsewhere) = ("file://a.png", "file://elsewhere.png");
    for channel in [
        YieldCreate::NAME,
        YieldClonePersist::NAME,
        YieldUpdate::NAME,
        YieldCloneCreate::NAME,
    ] {
        by_hand(async {
            let kb = Kb::new();
            let resource = kb.resource(shown, PICTURE).await;
            std::fs::write(kb.path(elsewhere), PICTURE).expect("a file is there");
            let named = if channel == YieldUpdate::NAME {
                shown
            } else {
                elsewhere
            };
            let command = json!({
                "_userId": PERSON,
                "resourceId": resource,
                "parentResourceId": resource,
                "token": kb.token(&resource).await,
                "name": "A picture",
                "format": "image/png",
                "storageUri": named,
                "contentChecksum": content::checksum(PICTURE),
                "byteSize": PICTURE.len(),
            });
            let (done, waited) = waited_for(&kb, kb.done(channel, command)).await;
            assert!(done, "{channel}");
            assert!(waited, "{channel}");
        });
    }
    let fields = [("storageUri", elsewhere), ("format", "image/png")];
    for (what, further) in [
        ("an upload", [].as_slice()),
        ("one with further files", &["file://elsewhere.drawing"]),
    ] {
        by_hand(async {
            let kb = Kb::new();
            let sent = upload("elsewhere", &fields, PICTURE, further);
            let (answer, waited) = waited_for(&kb, recorded(&kb.archivist, sent)).await;
            assert_eq!((answer.status(), waited), (StatusCode::OK, true), "{what}");
        });
    }
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource(shown, PICTURE).await;
        let added = added(&kb.archivist, &resource, addition(elsewhere));
        let (answer, waited) = waited_for(&kb, added).await;
        assert_eq!((answer.status(), waited), (StatusCode::OK, true));
    });
}

/// Its further files are read through once more to be recorded, and it takes
/// none of them out by then.
#[test]
fn an_upload_with_further_files_is_waited_for_until_its_resource_is_recorded() {
    by_hand(async {
        let kb = Kb::new();
        let other = kb.resource("file://a.png", PICTURE).await;
        let fields = [("storageUri", "file://b.png"), ("format", "image/png")];
        let upload = upload("b", &fields, PICTURE, &[PLACE]);
        let mut upload = pin!(recorded(&kb.archivist, upload));
        let resource = super::keyed_id(PERSON, "b");
        let view = || kb.archivist.held_view(&resource).expect("the view is read");
        until(upload.as_mut(), || view().is_some()).await;
        let addition = added(&kb.archivist, &other, addition("file://beside.drawing"));
        let answer = as_far_as_it_goes(pin!(addition)).await;
        assert_eq!(
            answer.expect("it does not wait for the upload").status(),
            StatusCode::OK
        );
        let answer = as_far_as_it_goes(upload).await;
        assert_eq!(
            answer.expect("the upload waits for nobody").status(),
            StatusCode::OK
        );
        assert_eq!(kb.held(&resource), ["file://b.png", PLACE]);
        assert_eq!(kb.lost(), [""; 0]);
    });
}

#[test]
fn an_upload_sent_again_finds_its_files_though_its_view_is_gone() {
    by_hand(async {
        let kb = Kb::new();
        let fields = [("storageUri", "file://b.png"), ("format", "image/png")];
        let sent = || upload("b", &fields, PICTURE, &[PLACE]);
        let answer = recorded(&kb.archivist, sent()).await;
        assert_eq!(answer.status(), StatusCode::OK);
        let resource = super::keyed_id(PERSON, "b");
        let events = || kb.events_of(&resource);
        let before = events();

        let view = kb.archivist.record().views.path(&resource);
        std::fs::remove_file(view.expect("a view has a path")).expect("the view is removed");
        let answer = recorded(&kb.archivist, sent()).await;
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(events(), before);
    });
}

#[test]
fn an_upload_that_brings_a_further_file_is_held_to_the_origin_it_was_first_sent_with() {
    by_hand(async {
        let kb = Kb::new();
        let origin = |address: &str| json!({ "address": address, "learned": "given" });
        let first = origin("https://example.org/first");
        let second = origin("https://example.org/second");
        let send = async |origin: &Value, further: (&str, &[u8])| {
            let origin = origin.to_string();
            let fields = [
                ("storageUri", "file://b.png"),
                ("format", "image/png"),
                ("originatedFrom", &origin),
            ];
            let sent = upload_of("b", &fields, PICTURE, &[further]);
            recorded(&kb.archivist, sent).await.status()
        };
        assert_eq!(send(&first, (PLACE, STROKES)).await, StatusCode::OK);
        let resource = super::keyed_id(PERSON, "b");
        let events = || kb.events_of(&resource);
        let before = events();
        assert_eq!(before[0]["payload"]["originatedFrom"], first);
        let view = kb.archivist.held_view(&resource).expect("the view is read");
        let view = view.expect("the resource has a view");
        assert_eq!(view["resource"]["originatedFrom"], first);
        assert_eq!(kb.held(&resource), ["file://b.png", PLACE]);

        assert_eq!(send(&first, (PLACE, STROKES)).await, StatusCode::OK);
        let beside = "file://beside.drawing";
        let refused = send(&second, (beside, b"another sketch")).await;
        assert_eq!(refused, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(events(), before);
        assert!(!kb.path(beside).exists());
    });
}

/// Two names in a directory that are one to the disk only if it ignores case or
/// how a letter is written.
type Alike = (&'static str, &'static str);

/// Places by two names, each beside another it is the same as, is inside of, or
/// is around, and what in them only some disks take for one.
const BY_TWO_NAMES: [(&str, &str, &str, Option<Alike>); 14] = [
    (
        "one place, through a link",
        "file://linked/a",
        "file://sketches/a",
        None,
    ),
    (
        "one place, through a link to `./` and it",
        "file://dotted/a",
        "file://sketches/a",
        None,
    ),
    (
        "one place, in a directory in capitals",
        "file://Sketches/a",
        "file://sketches/a",
        None,
    ),
    (
        "one place, through a link to nothing yet",
        "file://later/a",
        "file://drawings/a",
        None,
    ),
    (
        "one place, through two links",
        "file://linked/a",
        "file://Sketches/a",
        None,
    ),
    (
        "around, a link on the way",
        "file://linked",
        "file://linked/a",
        None,
    ),
    (
        "inside, through a link",
        "file://linked/a/b",
        "file://sketches/a",
        None,
    ),
    (
        "around, through a link",
        "file://linked/a",
        "file://sketches/a/b",
        None,
    ),
    (
        "one place, in capitals",
        "file://sketches/a",
        "file://sketches/A",
        Some(("a", "A")),
    ),
    (
        "inside, in capitals",
        "file://sketches/a/b",
        "file://sketches/A",
        Some(("a", "A")),
    ),
    (
        "around, in capitals",
        "file://sketches/a",
        "file://sketches/A/b",
        Some(("a", "A")),
    ),
    (
        "in a new directory, in capitals",
        "file://new/a",
        "file://NEW/a",
        Some(("new", "NEW")),
    ),
    (
        "one place, by a letter and its accent",
        "file://sketches/\u{e9}",
        "file://sketches/e\u{301}",
        Some(("\u{e9}", "e\u{301}")),
    ),
    (
        "both, through a link",
        "file://linked/a",
        "file://sketches/A",
        Some(("a", "A")),
    ),
];

impl Kb {
    /// Whether two names in a directory are one to the disk the tree is on.
    fn takes_for_one(&self, names: Option<Alike>) -> bool {
        let Some((one, other)) = names else {
            return true;
        };
        let asked = self.base.join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&asked).expect("the directory is made");
        std::fs::write(asked.join(one), "").expect("the file is written");
        asked.join(other).exists()
    }

    /// Every file and directory of the working tree but the record's own.
    fn tree(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut pending = vec![self.base.join("kb")];
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(directory).expect("the directory is listed") {
                let entry = entry.expect("the entry is read");
                if entry.file_name() == LAYOUT.folder.as_str() {
                    continue;
                }
                if entry.file_type().expect("it has a type").is_dir() {
                    pending.push(entry.path());
                }
                found.push(entry.path());
            }
        }
        found.sort();
        found
    }
}

/// Of the display and a further file, and of two further files.
#[test]
fn an_upload_whose_files_go_to_one_place_by_two_names_is_refused_whole() {
    let mut wrong = Vec::new();
    for (what, one, other, names) in BY_TWO_NAMES {
        for (first, second) in [(one, other), (other, one)] {
            for beside_the_display in [true, false] {
                by_hand(async {
                    let kb = Kb::new();
                    let (display, further): (&str, &[(&str, &[u8])]) = match beside_the_display {
                        true => (first, &[(second, STROKES)]),
                        false => (
                            "file://display",
                            &[(first, b"another file"), (second, STROKES)],
                        ),
                    };
                    let streams = kb.archivist.streams().expect("the streams are listed");
                    let tree = kb.tree();
                    let fields = [("storageUri", display), ("format", "image/png")];
                    let sent = upload_of("two names", &fields, PICTURE, further);
                    let answer = recorded(&kb.archivist, sent).await.status();
                    let recorded = kb.archivist.streams().expect("the streams are listed");
                    let so = match kb.takes_for_one(names) {
                        true => {
                            (answer, recorded, kb.tree()) == (StatusCode::CONFLICT, streams, tree)
                        }
                        false => answer == StatusCode::OK && kb.lost().is_empty(),
                    };
                    if !so {
                        let uris: Vec<&str> = further.iter().map(|(uri, _)| *uri).collect();
                        wrong.push(format!("{what}, {display} and {uris:?}: {answer}"));
                    }
                });
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Added to another resource, or brought beside another's display, whether the
/// one it holds is there or gone.
#[test]
fn a_file_is_not_added_where_a_resource_holds_one_by_another_name() {
    let mut wrong = Vec::new();
    // Nothing can be held through a link to nothing.
    let one_place = BY_TWO_NAMES.iter().filter(|(what, ..)| {
        ![
            "inside",
            "around",
            "one place, through a link to nothing yet",
        ]
        .iter()
        .any(|not| what.starts_with(not))
    });
    for (what, one, other, names) in one_place {
        for (held, asked) in [(one, other), (other, one)] {
            for (is_there, is_the_display) in [(true, true), (true, false), (false, true)] {
                by_hand(async {
                    let kb = Kb::new();
                    if is_the_display {
                        kb.resource(held, STROKES).await;
                    } else {
                        let holder = kb.resource("file://holder.png", b"a holder").await;
                        let answer = added(&kb.archivist, &holder, addition(held)).await;
                        assert_eq!(answer.status(), StatusCode::OK);
                    }
                    if !is_there {
                        std::fs::remove_file(kb.path(held)).expect("it was there");
                    }
                    let fields = [("storageUri", "file://b.png"), ("format", "image/png")];
                    let beside = upload_of("b", &fields, b"another", &[(*asked, STROKES)]);
                    let brought = recorded(&kb.archivist, beside).await.status();
                    let resource = kb.resource("file://a.png", PICTURE).await;
                    let added = added(&kb.archivist, &resource, addition(asked))
                        .await
                        .status();
                    let expected = match kb.takes_for_one(*names) {
                        true => (StatusCode::CONFLICT, StatusCode::CONFLICT),
                        // Its own by the time it is added to another.
                        false => (StatusCode::OK, StatusCode::CONFLICT),
                    };
                    if (brought, added) != expected {
                        wrong.push(format!(
                            "{what}, {held} held, there: {is_there}, {asked}: {brought}, {added}"
                        ));
                    }
                });
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Which names are one cannot be told there: what the disk is asked by cannot
/// be made.
#[test]
fn another_file_seen_at_its_place_refuses_one_where_the_disk_cannot_be_asked() {
    by_hand(async {
        let kb = Kb::new();
        let deep = a_directory_none_is_written_in(&kb.base.join("kb"));
        let [held, asked] = ["A", "a"].map(|name| {
            std::fs::write(deep.join(name), PICTURE).expect("the file is written");
            let uri = kb.archivist.content.uri_of(&deep.join(name));
            uri.expect("it is in the tree")
        });
        let command = json!({
            "_userId": PERSON,
            "name": "A picture",
            "format": "image/png",
            "storageUri": held,
            "contentChecksum": content::checksum(PICTURE),
            "byteSize": PICTURE.len(),
        });
        assert!(kb.done(YieldCreate::NAME, command).await);
        let resource = kb.resource("file://b.png", b"another").await;
        for there in [PICTURE, b""] {
            std::fs::write(deep.join("a"), there).expect("the file is written");
            let answer = added(&kb.archivist, &resource, addition(&asked)).await;
            assert_eq!(answer.status(), StatusCode::CONFLICT, "{there:?}");
        }
    });
}

/// The directory it is in could not be listed when the index was loaded.
#[test]
fn an_entry_that_is_not_known_refuses_a_file_by_its_own_name_all_the_same() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource("file://a.png", PICTURE).await;
        let mut index = UriIndex::new(&kb.base.join("kb"), &kb.base.join("state"));
        let places = BTreeSet::from([PLACE.to_owned()]);
        index
            .follow("a-holder", &BTreeSet::new(), &places, &mut Ways::default())
            .expect("the entry is written");
        let answer = added(&kb.archivist, &resource, addition(PLACE)).await;
        assert_eq!(answer.status(), StatusCode::CONFLICT);
    });
}

/// The record was made on a Mac, whose disk takes that name, and may be on one
/// still.
#[test]
fn a_file_held_by_a_name_too_long_for_the_disk_is_at_no_place_of_anothers() {
    // A disk is not asked for the name in a directory that is not there.
    for directory in ["", "not-there/"] {
        by_hand(async {
            let kb = Kb::new();
            let resource = kb.resource("file://a.png", PICTURE).await;
            let (long, short) = ("e\u{301}".repeat(90), "\u{e9}".repeat(90));
            let takes_it = std::fs::write(kb.path(&format!("file://{long}")), STROKES).is_ok()
                && kb.path(&format!("file://{short}")).exists();
            let [held, asked] = [long, short].map(|name| format!("file://{directory}{name}"));
            let places = BTreeSet::from([held]);
            kb.archivist
                .record()
                .index
                .follow("a-holder", &BTreeSet::new(), &places, &mut Ways::default())
                .expect("the entry is written");
            let answer = added(&kb.archivist, &resource, addition(&asked)).await;
            let expected = match takes_it {
                true => StatusCode::CONFLICT,
                false => StatusCode::OK,
            };
            assert_eq!(answer.status(), expected, "{asked}");
        });
    }
}

/// Somebody put it in the working tree, or an addition stopped before it was
/// recorded left it.
#[test]
fn a_file_no_resource_holds_by_any_name_is_taken_into_the_record() {
    by_hand(async {
        let kb = Kb::new();
        std::fs::write(kb.path(PLACE), STROKES).expect("the file is written");
        let resource = kb.resource("file://a.png", PICTURE).await;
        let answer = added(&kb.archivist, &resource, addition(OTHER_NAME)).await;
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(kb.held(&resource), ["file://a.png", OTHER_NAME]);
        assert_eq!(kb.lost(), [""; 0]);
    });
}

/// Each finds nothing at the place before the other has stored its file.
#[test]
fn of_two_files_added_at_once_at_one_place_by_two_names_one_is_refused() {
    by_hand(async {
        let kb = Kb::new();
        let one = kb.resource("file://a.png", PICTURE).await;
        let other = kb.resource("file://b.png", PICTURE).await;
        let mut first = pin!(added(&kb.archivist, &one, addition(PLACE)));
        until(first.as_mut(), || kb.path(PLACE).exists()).await;
        let mut second = pin!(added(&kb.archivist, &other, addition(OTHER_NAME)));
        assert!(
            as_far_as_it_goes(second.as_mut()).await.is_none(),
            "it waits"
        );
        let first = as_far_as_it_goes(first).await.expect("it is answered");
        assert_eq!(first.status(), StatusCode::OK);
        let second = as_far_as_it_goes(second).await.expect("it is answered");
        assert_eq!(second.status(), StatusCode::CONFLICT);
        assert_eq!(kb.held(&one), ["file://a.png", PLACE]);
        assert_eq!(kb.held(&other), ["file://b.png"]);
    });
}

#[test]
fn a_file_a_command_is_taking_into_the_record_is_not_added_by_its_other_name() {
    for channel in [
        YieldCreate::NAME,
        YieldClonePersist::NAME,
        YieldCloneCreate::NAME,
    ] {
        by_hand(async {
            let kb = Kb::new();
            let one = kb.resource("file://a.png", PICTURE).await;
            let other = kb.resource("file://b.png", PICTURE).await;
            std::fs::write(kb.path(PLACE), STROKES).expect("the file is written");
            let command = json!({
                "_userId": PERSON,
                "resourceId": one,
                "parentResourceId": one,
                "token": kb.token(&one).await,
                "name": "A sketch",
                "format": DRAWING,
                "storageUri": OTHER_NAME,
                "contentChecksum": content::checksum(STROKES),
                "byteSize": STROKES.len(),
            });
            let mut command = pin!(kb.done(channel, command));
            assert!(
                matches!(go_on(command.as_mut()).await, Went::On),
                "{channel} is at work"
            );
            let mut addition = pin!(added(&kb.archivist, &other, addition(PLACE)));
            let at_once = as_far_as_it_goes(addition.as_mut()).await;
            assert!(at_once.is_none(), "it waits for {channel}");
            let done = as_far_as_it_goes(command).await;
            assert_eq!(done, Some(true), "{channel}");
            let answer = as_far_as_it_goes(addition).await.expect("it is answered");
            assert_eq!(answer.status(), StatusCode::CONFLICT, "{channel}");
            assert_eq!(kb.held(&other), ["file://b.png"], "{channel}");
        });
    }
}

/// The bytes the display is being given may be those of the file that is added.
#[test]
fn a_file_is_added_to_a_resource_once_its_display_has_the_bytes_it_is_being_given() {
    by_hand(async {
        let kb = Kb::new();
        let shown = "file://a.png";
        let resource = kb.resource(shown, PICTURE).await;
        std::fs::write(kb.path(shown), STROKES).expect("the new bytes are written");
        let command = json!({ "_userId": PERSON, "resourceId": resource, "storageUri": shown });
        let mut update = pin!(kb.done(YieldUpdate::NAME, command));
        assert!(
            matches!(go_on(update.as_mut()).await, Went::On),
            "it is at work"
        );
        let mut addition = pin!(added(&kb.archivist, &resource, addition(PLACE)));
        let at_once = as_far_as_it_goes(addition.as_mut()).await;
        assert!(at_once.is_none(), "it waits");
        assert_eq!(as_far_as_it_goes(update).await, Some(true));
        let answer = as_far_as_it_goes(addition).await.expect("it is answered");
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(kb.held(&resource), [shown], "it holds the bytes already");
        assert!(!kb.path(PLACE).exists());
    });
}

/// It is there by then, and the record does not say so yet: of the display once
/// it is stored, and of a further file once the resource is recorded, when others
/// no longer wait for the whole upload.
#[test]
fn an_uploads_file_keeps_its_place_until_it_is_recorded() {
    type There = fn(&Kb) -> bool;
    let stored: There = |kb| kb.path(PLACE).exists();
    let shown: There = |kb| {
        let view = kb.archivist.held_view(&super::keyed_id(PERSON, "b"));
        view.expect("the view is read").is_some()
    };
    for (display, bytes, further, there) in [
        (PLACE, STROKES, [].as_slice(), stored),
        ("file://b.png", PICTURE, &[PLACE], shown),
    ] {
        by_hand(async {
            let kb = Kb::new();
            let other = kb.resource("file://a.png", PICTURE).await;
            let fields = [("storageUri", display), ("format", "image/png")];
            let upload = upload("b", &fields, bytes, further);
            let mut upload = pin!(recorded(&kb.archivist, upload));
            until(upload.as_mut(), || there(&kb)).await;
            let mut addition = pin!(added(&kb.archivist, &other, addition(OTHER_NAME)));
            assert!(
                as_far_as_it_goes(addition.as_mut()).await.is_none(),
                "it waits, {display}"
            );
            let upload = as_far_as_it_goes(upload).await.expect("it is answered");
            assert_eq!(upload.status(), StatusCode::OK, "{display}");
            let addition = as_far_as_it_goes(addition).await.expect("it is answered");
            assert_eq!(addition.status(), StatusCode::CONFLICT, "{display}");
            assert_eq!(kb.held(&other), ["file://a.png"], "{display}");
        });
    }
}

/// A link to a file is no other name of the file's place, nor is a hard link:
/// each is there still when the other goes.
#[test]
#[expect(clippy::disallowed_methods, reason = "somebody made the link")]
fn a_link_to_a_file_is_a_place_of_its_own() {
    by_hand(async {
        let kb = Kb::new();
        let holder = kb.resource("file://holder.png", b"a holder").await;
        let answer = added(&kb.archivist, &holder, addition(PLACE)).await;
        assert_eq!(answer.status(), StatusCode::OK);
        std::fs::hard_link(kb.path(PLACE), kb.path("file://hard.drawing")).expect("it is linked");
        let other = kb.resource("file://other.png", b"another").await;
        let answer = added(&kb.archivist, &other, addition("file://hard.drawing")).await;
        assert_eq!(answer.status(), StatusCode::OK);

        symlink("a.drawing", kb.path("file://sketches/shown.drawing")).expect("the link is made");
        let fields = [
            ("storageUri", "file://sketches/shown.drawing"),
            ("format", DRAWING),
        ];
        let sent = upload("links", &fields, STROKES, &[]);
        assert_eq!(recorded(&kb.archivist, sent).await.status(), StatusCode::OK);
        assert_eq!(kb.lost(), [""; 0]);
    });
}

#[test]
fn an_upload_whose_display_names_a_hidden_place_stores_and_records_nothing() {
    by_hand(async {
        let kb = Kb::new();
        let (uri, good) = ("file://.hidden/shown.png", "file://sketches/good.drawing");
        for further in [&[][..], &[good][..]] {
            let fields = [("storageUri", uri), ("format", "image/png")];
            let answer = recorded(&kb.archivist, upload("hidden", &fields, PICTURE, further)).await;
            assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
        }
        for left in [".hidden", "sketches/good.drawing"] {
            assert!(!kb.base.join("kb").join(left).exists(), "{left}");
        }
        let resource_id = super::keyed_id(PERSON, "hidden");
        assert!(kb.events_of(&resource_id).is_empty());
    });
}

/// It is refused as it is when first sent, and not for the key.
#[test]
fn an_upload_under_a_used_key_whose_display_names_no_place_is_refused_for_the_place() {
    by_hand(async {
        let kb = Kb::new();
        let key = "file://a.png";
        let resource = kb.resource(key, PICTURE).await;
        let events = || kb.events_of(&resource);
        let before = events();
        let refused = StatusCode::BAD_REQUEST;
        for (uri, status) in [
            ("file://b.png", StatusCode::UNPROCESSABLE_ENTITY),
            ("file://../a.png", refused),
            ("file://", refused),
            ("a.png", refused),
            ("file://.hidden/a.png", refused),
        ] {
            let fields = [("storageUri", uri), ("format", "image/png")];
            let answer = recorded(&kb.archivist, upload(key, &fields, PICTURE, &[])).await;
            assert_eq!(answer.status(), status, "{uri}");
        }
        assert_eq!(events(), before);
    });
}

#[test]
fn a_key_used_for_another_kind_of_upload_is_refused() {
    by_hand(async {
        let kb = Kb::new();
        let key = "file://a.png";
        kb.resource(key, PICTURE).await;
        let fields = [
            ("storageUri", key),
            ("format", "image/png"),
            ("cloneToken", "nobody was given this one"),
        ];
        let answer = recorded(&kb.archivist, upload(key, &fields, PICTURE, &[])).await;
        assert_eq!(answer.status(), StatusCode::UNPROCESSABLE_ENTITY);
    });
}
