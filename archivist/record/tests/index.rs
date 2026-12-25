//! The storage-uri index as each append leaves it. A rebuild makes it afresh
//! from the finished views, so nothing here goes through one.

use serde_json::{Value, json};
use std::path::PathBuf;
use xynolog::channels::{
    Recorded, YieldCreated, YieldMoved, YieldRepresentationAdded, YieldRepresentationRemoved,
};
use xynolog_archivist_record::agents::attribution;
use xynolog_archivist_record::index::place_of;
use xynolog_archivist_record::names::Place;
use xynolog_archivist_record::record::Record;
use xynolog_archivist_record::{Object, view};

const ADA: &str = "did:web:kb.example:users:ada";

const SKETCH: &str = "a-sketch";
const ANOTHER: &str = "another-sketch";

/// The checksums of a sketch's files.
const PICTURE: &str = "ab12";
const STROKES: &str = "cd34";
const SMALL: &str = "ef56";

const SHOWN: &str = "file://sketches/a.png";
const BESIDE: &str = "file://sketches/a.drawing";
const FILED: &str = "file://sketches/filed/a.drawing";
const FILED_PICTURE: &str = "file://sketches/filed/a.png";
const ELSEWHERE: &str = "file://sketches/elsewhere.drawing";
const EVERYWHERE: [&str; 5] = [SHOWN, BESIDE, FILED, FILED_PICTURE, ELSEWHERE];

/// An event of `C`, whose payload is held to the type `C` gives it.
fn event<C: Recorded>(resource_id: &str, payload: Value) -> Object {
    serde_json::from_value::<C::Event>(payload.clone()).expect("the payload is its event's");
    let Value::Object(event) = json!({
        "type": C::NAME,
        "resourceId": resource_id,
        "userId": ADA,
        "version": 1,
        "payload": payload,
    }) else {
        unreachable!("an event is an object")
    };
    event
}

fn created(resource_id: &str, uri: &str) -> Object {
    let by = attribution(ADA, ADA);
    event::<YieldCreated>(
        resource_id,
        json!({
            "name": "A sketch",
            "format": "image/png",
            "contentChecksum": PICTURE,
            "contentByteSize": 27,
            "storageUri": uri,
            "entityTypes": [],
            "isDraft": false,
            "generator": by.generator,
            "creator": by.creator,
            "wasAttributedTo": by.was_attributed_to,
        }),
    )
}

fn added(resource_id: &str, uri: &str, checksum: &str) -> Object {
    event::<YieldRepresentationAdded>(
        resource_id,
        json!({
            "representation": {
                "mediaType": "application/vnd.apple.drawing",
                "checksum": checksum,
                "byteSize": 24,
                "rel": "source",
                "storageUri": uri,
            },
        }),
    )
}

fn moved(resource_id: &str, from: &str, to: &str) -> Object {
    event::<YieldMoved>(resource_id, json!({ "fromUri": from, "toUri": to }))
}

fn removed(resource_id: &str, checksum: &str) -> Object {
    event::<YieldRepresentationRemoved>(resource_id, json!({ "checksum": checksum }))
}

/// The record of a temporary knowledge base, removed when the test ends.
struct Kb {
    dir: PathBuf,
    record: Record,
}

impl Kb {
    /// One whose record holds `events`.
    fn of(events: impl IntoIterator<Item = Object>) -> Kb {
        let dir = std::env::temp_dir().join(format!("xynolog-index-{}", uuid::Uuid::new_v4()));
        let record = Record::new(&dir.join("tree"), &dir.join("state"));
        let mut kb = Kb { dir, record };
        for event in events {
            kb.append(event);
        }
        kb
    }

    fn append(&mut self, event: Object) {
        self.record
            .append(vec![event])
            .expect("the event is appended");
    }

    fn holder(&self, uri: &str) -> Option<String> {
        self.record.index.resolve(uri).expect("the index is read")
    }

    /// The places the index says `resource_id` has a file at.
    fn places_of(&self, resource_id: &str) -> Vec<&'static str> {
        EVERYWHERE
            .into_iter()
            .filter(|uri| self.holder(uri).as_deref() == Some(resource_id))
            .collect()
    }
}

impl Drop for Kb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn an_entry_comes_with_each_place_a_resource_gains_and_goes_with_each_it_leaves() {
    let mut kb = Kb::of([]);
    for (what, event, places) in [
        ("created", created(SKETCH, SHOWN), vec![SHOWN]),
        (
            "a file added",
            added(SKETCH, BESIDE, STROKES),
            vec![SHOWN, BESIDE],
        ),
        (
            "the same bytes added elsewhere",
            added(SKETCH, ELSEWHERE, STROKES),
            vec![SHOWN, BESIDE],
        ),
        (
            "the file added moved",
            moved(SKETCH, BESIDE, FILED),
            vec![SHOWN, FILED],
        ),
        (
            "the display moved",
            moved(SKETCH, SHOWN, FILED_PICTURE),
            vec![FILED, FILED_PICTURE],
        ),
        (
            "the file added removed",
            removed(SKETCH, STROKES),
            vec![FILED_PICTURE],
        ),
        ("the display removed", removed(SKETCH, PICTURE), vec![]),
    ] {
        kb.append(event);
        assert_eq!(kb.places_of(SKETCH), places, "{what}");
    }
}

#[test]
fn a_file_is_moved_from_its_place_however_the_record_and_the_move_spell_it() {
    for (recorded, from) in [
        (BESIDE, "file:///sketches/a.drawing"),
        (BESIDE, "file://sketches//a.drawing"),
        (BESIDE, "file://sketches/./a.drawing"),
        (BESIDE, "file://sketches/a.drawing/"),
        ("file:///sketches//a.drawing", BESIDE),
    ] {
        let mut kb = Kb::of([created(SKETCH, SHOWN), added(SKETCH, recorded, STROKES)]);
        assert_eq!(
            kb.places_of(SKETCH),
            [SHOWN, BESIDE],
            "recorded at {recorded}"
        );
        kb.append(moved(SKETCH, from, FILED));
        assert_eq!(
            kb.places_of(SKETCH),
            [SHOWN, FILED],
            "recorded at {recorded}, moved from {from}"
        );
    }
}

#[test]
fn a_file_moved_to_its_own_place_spelled_otherwise_keeps_its_entry() {
    let kb = Kb::of([
        created(SKETCH, SHOWN),
        moved(SKETCH, SHOWN, "file:///sketches//a.png"),
    ]);
    assert_eq!(kb.places_of(SKETCH), [SHOWN]);
}

#[test]
fn a_place_another_resource_has_come_to_hold_stays_its_own_when_the_first_leaves_it() {
    for (what, leaving, places) in [
        (
            "its file moved away",
            moved(SKETCH, BESIDE, FILED),
            vec![SHOWN, FILED],
        ),
        ("its file removed", removed(SKETCH, STROKES), vec![SHOWN]),
    ] {
        let mut kb = Kb::of([
            created(SKETCH, SHOWN),
            added(SKETCH, BESIDE, STROKES),
            created(ANOTHER, BESIDE),
        ]);
        assert_eq!(kb.places_of(ANOTHER), [BESIDE], "before {what}");
        kb.append(leaving);
        assert_eq!(kb.places_of(ANOTHER), [BESIDE], "{what}");
        assert_eq!(kb.places_of(SKETCH), places, "{what}");
    }
}

#[test]
fn an_append_with_the_view_file_gone_leaves_the_view_and_the_entries_it_leaves_with_it() {
    for (what, last, places) in [
        (
            "a file added",
            added(SKETCH, ELSEWHERE, SMALL),
            vec![SHOWN, BESIDE, ELSEWHERE],
        ),
        (
            "a file moved",
            moved(SKETCH, BESIDE, FILED),
            vec![SHOWN, FILED],
        ),
        ("a file removed", removed(SKETCH, STROKES), vec![SHOWN]),
    ] {
        for gone in [false, true] {
            let mut kb = Kb::of([created(SKETCH, SHOWN), added(SKETCH, BESIDE, STROKES)]);
            if gone {
                let path = kb.record.views.path(SKETCH).expect("the view has a path");
                std::fs::remove_file(path).expect("the view file is deleted");
            }
            kb.append(last.clone());
            let what = format!("{what}, the view file gone: {gone}");
            let held = kb.record.views.get(SKETCH).expect("the view is read");
            let events = kb.record.resource_events(SKETCH);
            let events = events.expect("the stream is read");
            assert_eq!(held, view::build(SKETCH, &events), "{what}");
            assert_eq!(kb.places_of(SKETCH), places, "{what}");
        }
    }
}

#[test]
fn a_place_has_one_uri_which_leaves_out_empty_and_dot_parts_and_nothing_else() {
    for (uri, place) in [
        ("file://a/b.png", Some("file://a/b.png")),
        ("file:///a//b.png", Some("file://a/b.png")),
        ("file://a/./b.png", Some("file://a/b.png")),
        ("file://a/b.png/", Some("file://a/b.png")),
        ("file://a/.b.png", Some("file://a/.b.png")),
        ("file://A/b.PNG", Some("file://A/b.PNG")),
        ("file://a/%62.png", Some("file://a/%62.png")),
        ("file://a%2Fb.png", Some("file://a%2Fb.png")),
        ("https://a/b.png", None),
        ("FILE://a/b.png", None),
        ("a/b.png", None),
    ] {
        assert_eq!(place_of(uri).as_deref(), place, "{uri}");
    }
}

/// One place by the names of it a record has used, and by none it has not.
#[test]
fn a_place_is_known_by_what_its_names_have_in_common_until_its_entry_goes() {
    let (one, other) = ("file://sketches/a", "file://Sketches/A");
    let key = |kb: &Kb| Place::of(&kb.dir.join("tree/SKETCHES/a")).key().to_owned();
    let alike = |kb: &Kb| kb.record.index.alike(&key(kb));
    let mut kb = Kb::of([created(SKETCH, one), added(SKETCH, other, STROKES)]);
    assert_eq!(alike(&kb), [other, one]);

    kb.append(removed(SKETCH, STROKES));
    assert_eq!(alike(&kb), [one]);
    kb.append(moved(SKETCH, one, "file://elsewhere"));
    assert_eq!(alike(&kb), [""; 0]);
    kb.append(moved(SKETCH, "file://elsewhere", other));
    assert_eq!(alike(&kb), [other]);

    kb.record.rebuild().expect("the views are rebuilt");
    assert_eq!(alike(&kb), [other]);
    let log = kb.dir.join("tree/.xynolog");
    let aside = kb.dir.join("aside");
    std::fs::rename(&log, &aside).expect("the log is put aside");
    kb.record
        .rebuild()
        .expect("the views of no log are rebuilt");
    assert_eq!(alike(&kb), [""; 0]);
    std::fs::rename(&aside, &log).expect("the log is put back");
    kb.record.rebuild().expect("the views are rebuilt");

    // Started without a rebuild: from the entries there are.
    kb.record = Record::new(&kb.dir.join("tree"), &kb.dir.join("state"));
    assert_eq!(alike(&kb), [""; 0]);
    let stray = kb.dir.join("state/projections/storage-uri/stray.json");
    std::fs::write(&stray, "no entry").expect("the file is written");
    std::fs::write(stray.with_extension("json.1.2.tmp"), "").expect("the file is written");
    assert_eq!(kb.record.index.load(), [stray]);
    assert_eq!(alike(&kb), [other]);
}

/// Nothing below it is known then, and an index that seems whole would let a
/// second resource have a place one of its files is at.
#[test]
fn an_index_that_cannot_be_listed_is_told_and_one_that_is_not_there_yet_is_empty() {
    let kb = Kb::of([]);
    let index = kb.dir.join("state/projections/storage-uri");
    let mut record = Record::new(&kb.dir.join("tree"), &kb.dir.join("state"));
    if index.exists() {
        std::fs::remove_dir_all(&index).expect("the index is deleted");
    }
    assert_eq!(record.index.load().len(), 0);

    std::fs::create_dir_all(index.parent().expect("it is in one")).expect("the directory is made");
    std::os::unix::fs::symlink("storage-uri", &index).expect("a link to itself is made");
    assert_eq!(record.index.load().len(), 1);
}
