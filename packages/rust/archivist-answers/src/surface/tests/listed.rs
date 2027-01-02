//! The two lists that tell of many resources: every resource, and the files of
//! a directory.

use super::{Kb, PERSON, PICTURE, by_hand, object};
use crate::bus;
use serde_json::{Value, json};
use xynolog::bus::operation;
use xynolog::channels::{
    BrowseDirectoryRequested, BrowseResourcesRequested, Channel, MarkArchive, YieldCreated,
    YieldMoved,
};
use xynolog::service_texts::archivist_derived_files_storage_uri_path;
use xynolog_archivist_record::Object;
use xynolog_archivist_record::agents::a_text_made_by;
use xynolog_archivist_record::shard::{hashed, shard_path};
use xynolog_archivist_record::traced;

/// What `kb` answers `command` on `channel` with: its response, or its failure.
async fn answered(kb: &Kb, channel: &str, command: Value) -> Result<Value, Value> {
    let reply = bus::handle(&kb.archivist, channel, &object(command)).await;
    let reply = reply.expect("the command is answered");
    match reply.channel == operation(channel).expect("it is an operation").result {
        true => Ok(reply.payload["response"].clone()),
        false => Err(reply.payload),
    }
}

async fn asked(kb: &Kb, channel: &str, command: Value) -> Value {
    let answer = answered(kb, channel, command).await;
    answer.unwrap_or_else(|failure| panic!("{channel}: {failure}"))
}

/// The resources listed for `command`, each by its id, and how many there are.
async fn listed(kb: &Kb, command: Value) -> (Vec<String>, u64) {
    let answer = asked(kb, BrowseResourcesRequested::NAME, command).await;
    let resources = answer["resources"].as_array().expect("a list");
    let id = |resource: &Value| resource["@id"].as_str().expect("an id").to_owned();
    let total = answer["total"].as_u64().expect("a number");
    (resources.iter().map(id).collect(), total)
}

/// What is said of the file `name` of the root.
async fn told_of(kb: &Kb, name: &str) -> Value {
    let answer = asked(kb, BrowseDirectoryRequested::NAME, json!({ "path": "" })).await;
    let entries = answer["entries"].as_array().expect("a list");
    let entry = entries.iter().find(|entry| entry["name"] == name);
    entry.expect("the file is listed").clone()
}

fn event(kind: &str, resource_id: &str, payload: Value) -> Object {
    object(json!({
        "type": kind,
        "resourceId": resource_id,
        "userId": PERSON,
        "version": 1,
        "payload": payload,
    }))
}

/// A text whose file is `a.txt`.
fn created(resource_id: &str) -> Object {
    let mut payload = a_text_made_by(PERSON, resource_id);
    payload["storageUri"] = json!("file://a.txt");
    event(YieldCreated::NAME, resource_id, payload)
}

#[test]
fn neither_list_reads_a_view() {
    let test = "surface::tests::listed::neither_list_reads_a_view";
    let at = std::env::temp_dir().join(format!("xynolog-listed-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&at).expect("a directory for the other process");
    let trace = at.join("trace");
    let watching = [
        "strace",
        "-f",
        "-qq",
        "-s",
        "4096",
        "-e",
        "trace=write,/^open",
        "-o",
        trace.to_str().expect("a path of letters"),
    ];
    let Some(ran) = traced::again(test, &watching, &at) else {
        by_hand(async {
            let kb = Kb::new();
            let first = kb.resource("file://a.png", PICTURE).await;
            // A start leaves the record so.
            kb.archivist
                .record()
                .rebuild()
                .expect("the views are rebuilt");
            let second = kb.resource("file://b.png", b"another").await;
            assert!(
                kb.done(
                    MarkArchive::NAME,
                    json!({ "_userId": PERSON, "resourceId": first })
                )
                .await
            );
            traced::say("lists");
            let (all, total) = listed(&kb, json!({})).await;
            assert_eq!((all.len(), total), (2, 2));
            let archived = listed(&kb, json!({ "archived": true })).await;
            assert_eq!(archived, (vec![first.clone()], 1));
            for (name, id) in [("a.png", &first), ("b.png", &second)] {
                assert_eq!(told_of(&kb, name).await["resourceId"], json!(id));
            }
            traced::say("done");
        });
        return;
    };
    let traced = std::fs::read_to_string(&trace).expect("the trace is read");
    std::fs::remove_dir_all(&at).expect("the directory is removed");
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    let (_, lists) = traced.split_once("---lists---").expect("it is said");
    let (lists, _) = lists.split_once("---done---").expect("it is said");
    let read: Vec<&str> = lists
        .lines()
        .filter(|line| line.contains("/state/resources/"))
        .collect();
    assert_eq!(read, [""; 0]);
}

/// The browser says whose a file is as an upload is told it.
#[test]
fn a_file_two_resources_have_is_the_one_the_index_names() {
    by_hand(async {
        let kb = Kb::new();
        std::fs::write(kb.path("file://a.txt"), "a text").expect("it is written");
        for (first, second) in [("one", "two"), ("four", "three")] {
            for id in [first, second] {
                let appended = kb.archivist.append(vec![created(id)]);
                appended.expect("the event is appended");
            }
            let told = told_of(&kb, "a.txt").await;
            assert_eq!(told["resourceId"], json!(second), "recorded last");
        }
        kb.archivist
            .record()
            .rebuild()
            .expect("the views are rebuilt");
        let named = kb.archivist.record().index.resolve("file://a.txt");
        let named = named.expect("the index is read").expect("it names one");
        assert_eq!(told_of(&kb, "a.txt").await["resourceId"], json!(named));

        let away = json!({ "fromUri": "file://a.txt", "toUri": "file://b.txt" });
        let moved = event(YieldMoved::NAME, &named, away);
        kb.archivist.append(vec![moved]).expect("it is moved");
        assert_eq!(told_of(&kb, "a.txt").await["tracked"], json!(false));
    });
}

/// Whose the file is cannot be told then, and somebody has to look at the entry.
#[test]
fn a_directory_whose_file_has_a_damaged_index_entry_is_refused_by_the_entrys_path() {
    by_hand(async {
        let kb = Kb::new();
        kb.resource("file://a.png", PICTURE).await;
        std::fs::create_dir(kb.path("file://beside")).expect("a directory is made");
        let place = "file://a.png";
        let entry = archivist_derived_files_storage_uri_path(&shard_path(place), &hashed(place));
        let entry = kb.base.join("state").join(entry);
        let whole = std::fs::read(&entry).expect("the entry is read");
        std::fs::write(&entry, &whole[..whole.len() / 2]).expect("it is cut short");

        let root = json!({ "path": "" });
        let refused = answered(&kb, BrowseDirectoryRequested::NAME, root).await;
        let refused = refused.expect_err("it is refused");
        let message = refused["message"].as_str().expect("it says why");
        let named = entry.to_str().expect("a path of letters");
        assert!(message.contains(named), "{message}");
        let beside = json!({ "path": "beside" });
        let beside = answered(&kb, BrowseDirectoryRequested::NAME, beside).await;
        beside.expect("another directory is listed");
    });
}
