//! The Smelter through a rig, rule by rule of protocol/contract/SMELTER.md.
//!
//! The Smelter is a real one (`rig::Rig`), over a transport a test scripts,
//! an index in the process, and a provider that keeps what it was asked. What
//! stands in for the Archivist is the rig's `World`. A test changes it as a
//! record is changed, and each change answers its event: delivered, it is a
//! change the Smelter followed, and kept back, one it missed.
//!
//! What the Smelter logs goes to the process's standard output. One test here
//! reads it: that a text which cannot be used is said to be unread. Where a
//! Python test held another line of the log, the port holds what was done; the
//! lines of the protocol's table are held as values (`tests/messages.rs`).

mod rig;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};

use futures::FutureExt;
use rig::{
    DIMENSIONS, Indexed, Provider, Rig, Setup, Signal, World, a_while, checksum_of, declining,
    held_by, id, indexed, point, read_from_pixels, saying, skipped, until, within,
};
use serde_json::{Map, Value, json};
use xynolog::anchored_text::unpack_anchored_text;
use xynolog::errors::{TransportError, TransportErrorCode};
use xynolog::transport::Frame;
use xynolog::types::{
    AnnotationId, BusFrame, ConnectionState, FollowerFollowingSweep, KbDid, Motivation,
    SmelterHealthIndex, SmelterHealthReconcile, SmelterHealthReconcilePhase,
    SmelterReconcileSummary,
};
use xynolog_logging::testing::{line_of, logged_by, logging};
use xynolog_protocol_data::smelter_messages;
use xynolog_service::content::Content;
use xynolog_smelter_follow::said;
use xynolog_text::{Chunking, chunk_text};
use xynolog_vectors::store::{
    AnnotationPayload, Declined, ResourceStamp, SearchFilter, SearchOptions, VectorReader,
    VectorStore,
};
use xynolog_vectors_drivers::mock::deterministic_vector;

const TEXT: &[u8] = b"Ada Lovelace wrote the first program.";
const LATER: &[u8] = b"Charles Babbage designed the engine it was for.";
const NEWER: &[u8] = b"Neither of them saw it run.";
/// A text of more than one chunk, when it is cut by `small`.
const LONG: &[u8] = b"Ada Lovelace wrote the first program. Charles Babbage designed the engine it was for. Neither of them saw it run.";
/// Bytes that are text and nothing but white space.
const BLANK: &[u8] = b"  \n\t  ";
const PNG: &[u8] = b"\x89PNG and the bytes of a picture";
const PDF: &[u8] = b"%PDF the bytes of a document";
const OTHER_PDF: &[u8] = b"%PDF the bytes of another document";
/// What the anchored texts of a document say.
const ITS_WORDS: &str = "The treaty was signed at St. Louis.";
const OTHER_WORDS: &str = "The treaty of 1804 was signed at St. Louis.";
/// The bytes of a file that is no anchored text.
const NO_ANCHORED_TEXT: &[u8] = b"{\"text\": \"no line\"}";

const MARKDOWN: &str = "text/markdown";
const A_PDF: &str = "application/pdf";

fn small() -> Chunking {
    Chunking::new(8, 2).expect("8 tokens cut a text")
}

/// A rig that cuts a text by `small`.
fn cut_small() -> Setup {
    Setup {
        chunking: small(),
        ..Setup::default()
    }
}

fn limited(limit: usize, filter: Option<SearchFilter>) -> SearchOptions {
    SearchOptions {
        limit,
        score_threshold: None,
        filter,
    }
}

fn text(data: &[u8]) -> String {
    String::from_utf8(data.to_vec()).expect("a scenario's texts are UTF-8")
}

fn strings(each: &[&str]) -> Vec<String> {
    each.iter().map(|one| (*one).to_owned()).collect()
}

/// What a resource's points say of it, when they were made from `data`, read
/// as `media_type` and decoded.
fn stamp_as(data: &[u8], entity_types: &[&str], media_type: &str) -> ResourceStamp {
    ResourceStamp {
        content_checksum: Some(checksum_of(data)),
        anchored_text_checksum: None,
        media_type: Some(media_type.to_owned()),
        entity_types: strings(entity_types),
        machine_read: false,
    }
}

/// What a resource's points say of it, when they were made from Markdown.
fn stamp(data: &[u8], entity_types: &[&str]) -> ResourceStamp {
    stamp_as(data, entity_types, MARKDOWN)
}

/// What a PDF's points say of it, when they were made from this anchored text
/// of `data`.
fn stamp_of(data: &[u8], anchored_text: &[u8]) -> ResourceStamp {
    ResourceStamp {
        anchored_text_checksum: Some(checksum_of(anchored_text)),
        ..stamp_as(data, &[], A_PDF)
    }
}

/// What is remembered of a PDF that was skipped for what this anchored text
/// of `data` says.
fn declined_by(data: &[u8], anchored_text: &[u8], reason: &str) -> Declined {
    Declined {
        content_checksum: checksum_of(data),
        anchored_text_checksum: Some(checksum_of(anchored_text)),
        media_type: A_PDF.to_owned(),
        reason: reason.to_owned(),
    }
}

/// What is remembered of a resource whose bytes were decoded and are nothing
/// but white space.
fn blank(data: &[u8]) -> Declined {
    Declined {
        content_checksum: checksum_of(data),
        anchored_text_checksum: None,
        media_type: "text/plain".to_owned(),
        reason: "empty".to_owned(),
    }
}

fn by_name<T>(entries: Vec<(&str, T)>) -> BTreeMap<String, T> {
    entries
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// The event recorded when a resource is given a display that way, made of
/// the one a `put` answered: `World` makes none.
fn display_added(updated: &Value) -> Value {
    let mut added = updated.clone();
    added["type"] = json!("yield:representation-added");
    added["payload"] = json!({"representation": {"rel": "display", "mediaType": "text/markdown", "checksum": "ab12"}});
    added
}

/// What a reconcile came to, made from `came_to`: none of whatever is not
/// stated.
struct CameTo {
    embedded: u64,
    skipped: BTreeMap<String, u64>,
    unavailable: u64,
    failed: u64,
    restamped: u64,
    resources_purged: u64,
    annotations: u64,
    annotations_restamped: u64,
    annotations_purged: u64,
    eligible: u64,
    indexed: u64,
}

impl CameTo {
    fn summary(self) -> SmelterReconcileSummary {
        SmelterReconcileSummary {
            resources_embedded: self.embedded,
            resources_skipped: self.skipped,
            resources_unavailable: self.unavailable,
            resources_failed: self.failed,
            resources_restamped: self.restamped,
            resource_vectors_deleted: self.resources_purged,
            annotations_embedded: self.annotations,
            annotations_restamped: self.annotations_restamped,
            annotation_vectors_deleted: self.annotations_purged,
            resources_eligible: self.eligible,
            resources_indexed: self.indexed,
        }
    }
}

// ── What it follows ────────────────────────────────────────────────────

#[tokio::test]
async fn it_reads_the_record_from_the_archivist_over_the_bus_and_a_resources_annotations_from_its_surface()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        rig.world.archive("res-1"),
        rig.world.unarchive("res-1"),
    ])
    .await;
    rig.world.put("res-2", LATER, MARKDOWN);
    rig.smelter
        .reconcile()
        .await
        .expect("the reconcile is done");

    // A resource's description and the catalog, and nothing else of the record, over the bus.
    let asked: BTreeSet<String> = rig
        .transport
        .faulty
        .request_log()
        .into_iter()
        .map(|entry| entry.channel)
        .collect();
    assert_eq!(
        asked,
        BTreeSet::from([
            "browse:resource-requested".to_owned(),
            "browse:resources-requested".to_owned()
        ])
    );
    // And each resource's annotations, from the Archivist's own surface.
    let annotated: BTreeSet<String> = rig.world.held().annotations_of.iter().cloned().collect();
    assert_eq!(
        annotated,
        BTreeSet::from(["res-1".to_owned(), "res-2".to_owned()])
    );
    // The catalog it asks for is of the resources that are not archived, 200 to a page.
    let catalog = rig.asked("browse:resources-requested");
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0]["archived"], json!(false));
    assert_eq!(catalog[0]["offset"], json!(0));
    assert_eq!(catalog[0]["limit"], json!(200));
    rig.close().await;
}

#[tokio::test]
async fn it_answers_no_command_and_emits_one_signal() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.tag("res-1", "Person"),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        rig.world.put("img-1", PNG, "image/png"),
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world.add_text("pdf-1", &saying(ITS_WORDS)),
    ])
    .await;
    rig.world.put("pdf-2", PDF, A_PDF);
    rig.smelter
        .reconcile()
        .await
        .expect("the reconcile is done");

    // Beside what it asks of the Archivist, it says a decision, and records nothing.
    let asked: BTreeSet<String> = rig
        .transport
        .faulty
        .request_log()
        .into_iter()
        .map(|entry| entry.channel)
        .collect();
    let emitted: BTreeSet<String> = rig
        .transport
        .faulty
        .emitted()
        .into_iter()
        .map(|frame| frame.bus_frame.channel)
        .filter(|channel| !asked.contains(channel))
        .collect();
    assert_eq!(emitted, BTreeSet::from(["smelt:settled".to_owned()]));
    rig.close().await;
}

#[tokio::test]
async fn a_message_is_indexed_from_its_own_record_and_its_conversation_s_is_never_read() {
    let rig = Rig::start(Setup::default()).await;
    // The turn names the resource that is its message, and is no event of that resource's.
    let turn = rig.world.turn("c-1", "res-1");
    rig.happened(std::slice::from_ref(&turn)).await;
    assert_eq!(rig.index.count().await.expect("counted"), 0);

    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    let once = rig.indexed().await;
    assert_eq!(once.stamps, by_name(vec![("res-1", stamp(TEXT, &[]))]));

    // The sweep lists the conversation's record beside the resource's.
    rig.happened(&[turn, rig.world.turn("c-1", "res-1")]).await;
    rig.reopened().await;
    assert_eq!(rig.indexed().await, once);
    assert_eq!(rig.signals(), vec![indexed("res-1", TEXT)]);
    let kept = rig.kept();
    rig.close().await;

    // And so does the start of one that is started again.
    let again = Rig::start_with(kept, Setup::default()).await;
    again.started().await;
    assert_eq!(again.indexed().await, once);
    again.close().await;
}

// ── What each event does ───────────────────────────────────────────────

#[tokio::test]
async fn yield_created_indexes_the_resource() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;

    let held = rig.indexed().await;
    assert_eq!(held.stamps, by_name(vec![("res-1", stamp(TEXT, &[]))]));
    assert_eq!(held.chunks, by_name(vec![("res-1", vec![text(TEXT)])]));
    assert_eq!(rig.provider.asked(), vec![vec![text(TEXT)]]);
    assert_eq!(rig.signals(), vec![indexed("res-1", TEXT)]);
    rig.close().await;
}

async fn an_event_that_gives_a_resource_new_bytes_indexes_it_again(kind: &str) {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    let updated = rig.world.put("res-1", LATER, MARKDOWN);

    let event = if kind == "yield:updated" {
        updated
    } else {
        display_added(&updated)
    };
    rig.happened(&[event]).await;

    let held = rig.indexed().await;
    assert_eq!(held.stamps, by_name(vec![("res-1", stamp(LATER, &[]))]));
    assert_eq!(held.chunks, by_name(vec![("res-1", vec![text(LATER)])]));
    assert_eq!(
        rig.signals(),
        vec![indexed("res-1", TEXT), indexed("res-1", LATER)]
    );
    rig.close().await;
}

#[tokio::test]
async fn yield_updated_indexes_the_resource_again() {
    an_event_that_gives_a_resource_new_bytes_indexes_it_again("yield:updated").await;
}

#[tokio::test]
async fn yield_representation_added_indexes_the_resource_again_where_it_adds_the_display() {
    an_event_that_gives_a_resource_new_bytes_indexes_it_again("yield:representation-added").await;
}

#[tokio::test]
async fn a_file_added_beside_the_display_changes_nothing_and_is_never_what_is_indexed() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    let before = rig.indexed().await;

    rig.happened(&[rig.world.add_file("res-1", PNG, "image/png")])
        .await;

    assert_eq!(rig.smelter.events_processed(), 2);
    assert_eq!(rig.indexed().await, before);
    assert_eq!(rig.world.held().read_of, strings(&["res-1"]));
    assert_eq!(rig.provider.asked(), vec![vec![text(TEXT)]]);

    // The display is indexed as what it is, whatever its description lists before it.
    rig.happened(&[rig.world.put("res-1", LATER, MARKDOWN)])
        .await;
    let held = rig.indexed().await;
    assert_eq!(held.stamps, by_name(vec![("res-1", stamp(LATER, &[]))]));
    assert_eq!(
        rig.signals(),
        vec![indexed("res-1", TEXT), indexed("res-1", LATER)]
    );
    rig.close().await;
}

#[tokio::test]
async fn an_archived_resource_given_new_bytes_has_no_point_until_it_is_unarchived() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    rig.happened(&[rig.world.archive("res-1")]).await;

    rig.happened(&[rig.world.put("res-1", LATER, MARKDOWN)])
        .await;

    assert_eq!(rig.index.count().await.expect("counted"), 0);
    // Nothing of it was read, and nothing was decided.
    assert_eq!(rig.world.held().read_of, strings(&["res-1"]));
    assert_eq!(rig.signals(), vec![indexed("res-1", TEXT)]);

    rig.happened(&[rig.world.unarchive("res-1")]).await;
    let held = rig.indexed().await;
    assert_eq!(held.stamps, by_name(vec![("res-1", stamp(LATER, &[]))]));
    rig.close().await;
}

#[tokio::test]
async fn nothing_in_an_events_payload_changes_what_is_indexed() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.tag("res-1", "Person"),
    ])
    .await;
    let mut lying = rig.world.put("res-1", LATER, MARKDOWN);
    // The event states another checksum, another type and other entity types than the record holds.
    lying["payload"] = json!({
        "contentChecksum": "0".repeat(64),
        "format": "image/png",
        "entityTypes": ["Nobody"],
        "archived": true,
    });

    rig.happened(&[lying]).await;

    let held = rig.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![("res-1", stamp(LATER, &["Person"]))])
    );
    assert_eq!(held.chunks, by_name(vec![("res-1", vec![text(LATER)])]));
    assert_eq!(
        rig.signals(),
        vec![indexed("res-1", TEXT), indexed("res-1", LATER)]
    );
    rig.close().await;
}

#[tokio::test]
async fn mark_archived_takes_out_the_resources_points_and_those_of_every_annotation_on_it() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        rig.world
            .annotate("res-1", "ann-2", Some("the first program"), &[]),
        rig.world.put("res-2", LATER, MARKDOWN),
        rig.world
            .annotate("res-2", "ann-3", Some("Charles Babbage"), &[]),
    ])
    .await;

    rig.happened(&[rig.world.archive("res-1")]).await;

    let held = rig.indexed().await;
    assert_eq!(held.stamps, by_name(vec![("res-2", stamp(LATER, &[]))]));
    assert_eq!(
        held.annotations,
        by_name(vec![(
            "ann-3",
            point("res-2", "Charles Babbage", &[], false)
        )])
    );
    rig.close().await;
}

#[tokio::test]
async fn mark_unarchived_indexes_the_resource_and_then_each_annotation_the_archivist_answers() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        rig.world
            .annotate("res-1", "ann-2", Some("the first program"), &[]),
        rig.world.annotate("res-1", "ann-3", None, &[]),
    ])
    .await;
    rig.happened(&[rig.world.archive("res-1")]).await;
    assert_eq!(rig.index.count().await.expect("counted"), 0);
    rig.provider.forget_asked();

    rig.happened(&[rig.world.unarchive("res-1")]).await;

    let held = rig.indexed().await;
    assert_eq!(held.stamps, by_name(vec![("res-1", stamp(TEXT, &[]))]));
    assert_eq!(
        held.annotations,
        by_name(vec![
            ("ann-1", point("res-1", "Ada Lovelace", &[], false)),
            ("ann-2", point("res-1", "the first program", &[], false)),
        ])
    );
    // The resource's chunks first, and then the annotations' quotes, in one request of the provider.
    assert_eq!(
        rig.provider.asked(),
        vec![
            vec![text(TEXT)],
            strings(&["Ada Lovelace", "the first program"])
        ]
    );
    assert_eq!(rig.world.held().annotations_of, strings(&["res-1"]));
    assert_eq!(
        rig.signals(),
        vec![indexed("res-1", TEXT), indexed("res-1", TEXT)]
    );
    rig.close().await;
}

#[tokio::test]
async fn mark_unarchived_indexes_the_annotations_of_a_resource_whose_bytes_it_could_not_read() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
    ])
    .await;
    rig.happened(&[rig.world.archive("res-1")]).await;
    assert_eq!(rig.index.count().await.expect("counted"), 0);
    rig.world.held().unread.insert("res-1".to_owned());

    rig.happened(&[rig.world.unarchive("res-1")]).await;

    let held = rig.indexed().await;
    // Nothing is decided of the resource, and it has no points. The annotation the record holds on it has its own.
    assert!(held.stamps.is_empty());
    assert_eq!(
        held.annotations,
        by_name(vec![("ann-1", point("res-1", "Ada Lovelace", &[], false))])
    );
    assert_eq!(rig.signals(), vec![indexed("res-1", TEXT)]);
    rig.close().await;
}

#[tokio::test]
async fn mark_added_indexes_the_annotation_the_event_carries() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    let added = rig
        .world
        .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]);
    // The Archivist would answer no such annotation by now: what is indexed is what the event carries.
    rig.world
        .held()
        .annotations
        .get_mut("res-1")
        .expect("annotations")
        .clear();

    rig.happened(&[added]).await;

    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![("ann-1", point("res-1", "Ada Lovelace", &[], false))])
    );
    assert!(rig.world.held().annotations_of.is_empty());
    rig.close().await;
}

#[tokio::test]
async fn mark_added_makes_no_point_of_an_annotation_on_an_archived_resource() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.archive("res-1"),
    ])
    .await;
    rig.provider.forget_asked();

    rig.happened(&[rig
        .world
        .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[])])
        .await;

    // What a start would take out is not put in, and nothing is embedded for it.
    assert!(rig.indexed().await.annotations.is_empty());
    assert!(rig.provider.asked().is_empty());
    assert_eq!(rig.smelter.events_processed(), 3);

    // Unarchived, the resource is indexed with each annotation the Archivist answers, this one among them.
    rig.happened(&[rig.world.unarchive("res-1")]).await;

    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![("ann-1", point("res-1", "Ada Lovelace", &[], false))])
    );
    rig.close().await;
}

#[tokio::test]
async fn mark_added_asks_nothing_of_the_record_for_an_annotation_that_quotes_no_text() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    let described = rig.asked("browse:resource-requested").len();

    rig.happened(&[rig.world.annotate("res-1", "ann-1", None, &[])])
        .await;

    assert_eq!(rig.asked("browse:resource-requested").len(), described);
    assert!(rig.indexed().await.annotations.is_empty());
    rig.close().await;
}

#[tokio::test]
async fn yield_cloned_indexes_the_copy_as_a_resource_of_its_own() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.tag("res-1", "Person"),
    ])
    .await;

    rig.happened(&[rig.world.clone_of("res-2", "res-1")]).await;

    let held = rig.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![
            ("res-1", stamp(TEXT, &["Person"])),
            ("res-2", stamp(TEXT, &["Person"]))
        ])
    );
    assert_eq!(held.chunks["res-2"], vec![text(TEXT)]);
    // Its own bytes were read, and what was decided of them is signalled of it.
    assert_eq!(rig.world.held().read_of, strings(&["res-1", "res-2"]));
    assert_eq!(
        rig.signals(),
        vec![indexed("res-1", TEXT), indexed("res-2", TEXT)]
    );
    assert_eq!(rig.smelter.events_processed(), 3);
    rig.close().await;
}

#[tokio::test]
async fn mark_body_updated_rewrites_the_entity_types_on_the_annotations_point_and_asks_the_provider_nothing()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &["Person"]),
    ])
    .await;
    rig.provider.forget_asked();

    rig.happened(&[rig
        .world
        .retag("res-1", "ann-1", &["Mathematician", "Person"])])
        .await;

    // The same point of the same text, with the entity types its body states now, in the body's order.
    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![(
            "ann-1",
            point("res-1", "Ada Lovelace", &["Mathematician", "Person"], false)
        )])
    );
    assert!(rig.provider.asked().is_empty());
    // What the body states is asked of the Archivist then.
    assert_eq!(rig.world.held().annotations_of, strings(&["res-1"]));

    // A body that states none leaves the point with none.
    rig.happened(&[rig.world.retag("res-1", "ann-1", &[])])
        .await;

    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![("ann-1", point("res-1", "Ada Lovelace", &[], false))])
    );
    assert_eq!(rig.smelter.events_processed(), 4);
    rig.close().await;
}

#[tokio::test]
async fn mark_body_updated_reads_what_the_body_states_from_the_archivist_and_nothing_of_it_from_the_event()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
    ])
    .await;
    let first = rig.world.retag("res-1", "ann-1", &["Person"]);
    // The body is changed again before the first change's event is applied: the event says less than the record.
    rig.world
        .retag("res-1", "ann-1", &["Person", "Mathematician"]);

    rig.happened(&[first]).await;

    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![(
            "ann-1",
            point("res-1", "Ada Lovelace", &["Person", "Mathematician"], false)
        )])
    );
    rig.close().await;
}

#[tokio::test]
async fn mark_body_updated_makes_no_point_and_passes_by_an_annotation_the_archivist_no_longer_answers()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.annotate("res-1", "ann-1", None, &[]),
        rig.world
            .annotate("res-1", "ann-2", Some("Ada Lovelace"), &[]),
    ])
    .await;
    // One quotes no text, and so has no point. The other is removed before its body's event is applied.
    let whole = rig.world.retag("res-1", "ann-1", &["Person"]);
    let gone = rig.world.retag("res-1", "ann-2", &["Person"]);
    let removed = rig.world.unannotate("res-1", "ann-2");
    let before = rig.indexed().await;

    rig.happened(&[whole, gone]).await;

    // Neither is a failure, and neither changes the index: the removed one keeps its point until its removal arrives.
    assert_eq!(rig.indexed().await, before);
    assert_eq!(rig.smelter.events_processed(), 5);

    rig.happened(&[removed]).await;

    assert!(rig.indexed().await.annotations.is_empty());
    rig.close().await;
}

#[tokio::test]
async fn mark_removed_takes_the_annotations_point_out_and_removing_one_that_is_not_there_changes_nothing()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        rig.world
            .annotate("res-1", "ann-2", Some("the first program"), &[]),
    ])
    .await;
    let removed = rig.world.unannotate("res-1", "ann-1");

    rig.happened(&[removed]).await;

    let left = rig.indexed().await;
    assert_eq!(
        left.annotations,
        by_name(vec![(
            "ann-2",
            point("res-1", "the first program", &[], false)
        )])
    );

    // Its point is gone, and it is removed again: an event the Smelter applies, and one that changes nothing.
    rig.happened(&[rig.world.unannotate("res-1", "ann-1")])
        .await;

    assert_eq!(rig.indexed().await, left);
    assert_eq!(rig.smelter.events_processed(), 5);
    rig.close().await;
}

#[tokio::test]
async fn a_tag_added_or_removed_rewrites_the_entity_types_on_the_points_and_asks_the_provider_nothing()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    rig.provider.forget_asked();

    rig.happened(&[rig.world.tag("res-1", "Person")]).await;
    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &["Person"]))])
    );
    rig.happened(&[rig.world.tag("res-1", "Author")]).await;
    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &["Person", "Author"]))])
    );
    rig.happened(&[rig.world.untag("res-1", "Person")]).await;

    let held = rig.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![("res-1", stamp(TEXT, &["Author"]))])
    );
    // The points are otherwise as they were: nothing was embedded, and nothing new was decided of the bytes.
    assert_eq!(held.chunks, by_name(vec![("res-1", vec![text(TEXT)])]));
    assert!(rig.provider.asked().is_empty());
    assert_eq!(rig.signals(), vec![indexed("res-1", TEXT)]);
    rig.close().await;
}

#[tokio::test]
async fn a_tag_on_a_resource_with_no_points_leaves_it_with_none() {
    let rig = Rig::start(Setup::default()).await;
    // Its bytes could not be read when it was made: nothing was decided of it, and it has no points.
    rig.world.held().unread.insert("res-1".to_owned());
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;

    rig.happened(&[rig.world.tag("res-1", "Person")]).await;

    assert_eq!(rig.index.count().await.expect("counted"), 0);
    assert!(rig.provider.asked().is_empty());
    assert_eq!(rig.smelter.events_processed(), 2);

    // Its entity types are written when it is next indexed.
    rig.world.held().unread.remove("res-1");
    rig.happened(&[rig.world.put("res-1", LATER, MARKDOWN)])
        .await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(LATER, &["Person"]))])
    );
    rig.close().await;
}

// ── Indexing a resource ────────────────────────────────────────────────

#[tokio::test]
async fn the_checksum_on_the_points_and_in_the_signal_is_of_the_bytes_it_read() {
    let rig = Rig::start(Setup::default()).await;
    let created = rig.world.put("res-1", TEXT, MARKDOWN);
    // By the time they are read the bytes are others, and the resource's description states the checksum of the first.
    rig.world.held().content.insert(
        "res-1".to_owned(),
        Content {
            data: LATER.to_vec(),
            content_type: MARKDOWN.to_owned(),
        },
    );

    rig.happened(&[created]).await;

    let held = rig.indexed().await;
    assert_eq!(held.stamps, by_name(vec![("res-1", stamp(LATER, &[]))]));
    assert_eq!(held.chunks, by_name(vec![("res-1", vec![text(LATER)])]));
    assert_eq!(rig.signals(), vec![indexed("res-1", LATER)]);
    rig.close().await;
}

#[tokio::test]
async fn a_type_whose_bytes_are_its_text_is_decoded() {
    for content_type in [
        "text/plain",
        "application/json",
        "text/x-no-registry-lists-it",
    ] {
        let rig = Rig::start(Setup::default()).await;
        rig.happened(&[rig.world.put("res-1", TEXT, content_type)])
            .await;

        assert_eq!(
            rig.indexed().await.chunks,
            by_name(vec![("res-1", vec![text(TEXT)])]),
            "{content_type}"
        );
        rig.close().await;
    }
}

#[tokio::test]
async fn bytes_in_a_charset_the_encoding_standard_reads_are_the_text_it_reads_them_as() {
    // windows-1252's é and quotation marks, under its own label and under `iso-8859-1`, which the standard reads
    // as windows-1252: as ISO-8859-1 itself, 0x93 and 0x94 would be control characters.
    let data: &[u8] = b"\x93Ada Lovelace\x94 wrote the first program in a caf\xe9.";
    let read = "\u{201c}Ada Lovelace\u{201d} wrote the first program in a caf\u{e9}.";
    for content_type in [
        "text/plain; charset=windows-1252",
        "text/plain; charset=iso-8859-1",
    ] {
        let rig = Rig::start(Setup::default()).await;
        rig.happened(&[rig.world.put("res-1", data, content_type)])
            .await;

        let held = rig.indexed().await;
        assert_eq!(
            held.chunks,
            by_name(vec![("res-1", vec![read.to_owned()])]),
            "{content_type}"
        );
        assert_eq!(
            held.stamps,
            by_name(vec![("res-1", stamp_as(data, &[], content_type))]),
            "{content_type}"
        );
        assert_eq!(
            rig.signals(),
            vec![indexed("res-1", data)],
            "{content_type}"
        );
        rig.close().await;
    }
}

#[tokio::test]
async fn bytes_that_begin_with_utf16s_mark_are_read_as_utf16_whatever_was_stated() {
    let read = "Ada Lovelace wrote the first program in a caf\u{e9}.";
    let mut data = vec![0xFF, 0xFE];
    for unit in read.encode_utf16() {
        data.extend(unit.to_le_bytes());
    }
    for content_type in ["text/plain", "text/plain; charset=utf-8"] {
        let rig = Rig::start(Setup::default()).await;
        rig.happened(&[rig.world.put("res-1", &data, content_type)])
            .await;

        assert_eq!(
            rig.indexed().await.chunks,
            by_name(vec![("res-1", vec![read.to_owned()])]),
            "{content_type}"
        );
        assert_eq!(
            rig.signals(),
            vec![indexed("res-1", &data)],
            "{content_type}"
        );
        rig.close().await;
    }
}

#[tokio::test]
async fn a_text_in_a_charset_no_reader_decodes_is_an_event_that_fails() {
    // Shift_JIS is one of the standard's legacy multi-byte encodings, which every reader refuses; the other is no
    // label of the standard. Each is refused whatever the bytes are.
    for content_type in [
        "text/plain; charset=shift_jis",
        "text/plain; charset=x-no-standard-names-it",
    ] {
        let rig = Rig::start(Setup::default()).await;
        rig.happened(&[rig.world.put("res-1", TEXT, content_type)])
            .await;

        assert!(rig.indexed().await.chunks.is_empty(), "{content_type}");
        assert!(rig.signals().is_empty(), "{content_type}");
        assert_eq!(rig.smelter.following().stopped, 1, "{content_type}");
        rig.close().await;
    }
}

#[tokio::test]
async fn a_text_is_cut_by_the_two_numbers_of_its_settings_and_every_chunk_is_a_point() {
    let rig = Rig::start(cut_small()).await;
    rig.happened(&[rig.world.put("res-1", LONG, MARKDOWN)])
        .await;

    let cut = chunk_text(&text(LONG), &small());
    assert!(cut.len() > 2);
    assert_eq!(rig.provider.asked(), vec![cut.clone()]);
    let mut sorted = cut.clone();
    sorted.sort();
    assert_eq!(rig.indexed().await.chunks, by_name(vec![("res-1", sorted)]));
    assert_eq!(rig.index.count().await.expect("counted"), cut.len() as u64);
    rig.close().await;
}

#[tokio::test]
async fn a_resource_whose_chunks_could_not_be_embedded_keeps_the_points_it_had_and_nothing_is_signalled()
 {
    let rig = Rig::start(cut_small()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    let had = rig.indexed().await;
    rig.provider.fail(true);

    rig.happened(&[rig.world.put("res-1", LONG, MARKDOWN)])
        .await;

    // The provider was asked for every chunk of the new text, gave none, and no point was written.
    assert_eq!(
        rig.provider.asked().last(),
        Some(&chunk_text(&text(LONG), &small()))
    );
    assert_eq!(rig.indexed().await, had);
    assert_eq!(rig.signals(), vec![indexed("res-1", TEXT)]);
    rig.close().await;
}

#[tokio::test]
async fn a_resource_whose_text_grew_shorter_keeps_no_point_of_the_longer_text() {
    let rig = Rig::start(cut_small()).await;
    rig.happened(&[rig.world.put("res-1", LONG, MARKDOWN)])
        .await;
    assert!(rig.index.count().await.expect("counted") > 2);

    rig.happened(&[rig.world.put("res-1", b"Ada Lovelace.", MARKDOWN)])
        .await;

    let held = rig.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![("res-1", stamp(b"Ada Lovelace.", &[]))])
    );
    assert_eq!(
        held.chunks,
        by_name(vec![("res-1", strings(&["Ada Lovelace."]))])
    );
    assert_eq!(rig.index.count().await.expect("counted"), 1);
    rig.close().await;
}

#[tokio::test]
async fn a_point_carries_its_chunks_text_the_checksum_of_the_bytes_and_the_resources_entity_types()
{
    let rig = Rig::start(Setup::default()).await;
    let created = rig.world.put("res-1", TEXT, MARKDOWN);
    rig.world.tag("res-1", "Person");
    rig.world.tag("res-1", "Author");

    rig.happened(&[created]).await;

    // The point is found by the vector of its chunk's text, which is what was embedded.
    let found = rig
        .index
        .search_resources(
            &deterministic_vector(&text(TEXT), DIMENSIONS),
            &limited(10, None),
        )
        .await
        .expect("searched");
    assert_eq!(found.len(), 1);
    let found = &found[0];
    assert!((found.score - 1.0).abs() < 1e-9);
    assert_eq!(found.resource_id.as_str(), "res-1");
    assert_eq!(found.text, text(TEXT));
    assert_eq!(found.entity_types, Some(strings(&["Person", "Author"])));
    assert!(!found.machine_read);
    assert_eq!(
        rig.index
            .get_resource_stamp(&id("res-1"))
            .await
            .expect("read"),
        Some(stamp(TEXT, &["Person", "Author"]))
    );
    rig.close().await;
}

#[tokio::test]
async fn text_read_from_pixels_is_marked_on_every_point_made_from_it() {
    let read = read_from_pixels(ITS_WORDS);
    let rig = Rig::start(Setup {
        chunking: Chunking::new(2, 0).expect("2 tokens cut a text"),
        ..Setup::default()
    })
    .await;
    rig.happened(&[
        rig.world.put("scan-1", PDF, A_PDF),
        rig.world.add_text("scan-1", &read),
    ])
    .await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![(
            "scan-1",
            ResourceStamp {
                machine_read: true,
                ..stamp_of(PDF, &read)
            }
        )])
    );
    let every = rig
        .index
        .search_resources(
            &deterministic_vector("The", DIMENSIONS),
            &limited(100, None),
        )
        .await
        .expect("searched");
    assert!(every.len() > 1);
    assert!(every.iter().all(|found| found.machine_read));
    rig.close().await;
}

#[tokio::test]
async fn only_a_resource_whose_bytes_gave_text_has_points() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.put("img-1", PNG, "image/png"),
        rig.world.put("res-2", BLANK, "text/plain"),
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world.add_text("pdf-1", &declining("corrupt")),
        rig.world.put("pdf-2", PDF, A_PDF),
    ])
    .await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &[]))])
    );
    assert_eq!(rig.index.count().await.expect("counted"), 1);
    assert_eq!(rig.provider.asked(), vec![vec![text(TEXT)]]);
    rig.close().await;
}

// ── Indexing an annotation ─────────────────────────────────────────────

#[tokio::test]
async fn an_annotations_point_is_the_embedding_of_the_text_it_quotes_and_says_what_the_annotation_is()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.annotate_as(
            "res-1",
            "ann-1",
            Some("Ada Lovelace"),
            "tagging",
            &["Person", "Author"],
        ),
    ])
    .await;

    assert_eq!(
        rig.provider.asked(),
        vec![vec![text(TEXT)], strings(&["Ada Lovelace"])]
    );
    let quoted = deterministic_vector("Ada Lovelace", DIMENSIONS);
    let of = |motivation| {
        limited(
            10,
            Some(SearchFilter {
                motivation: Some(motivation),
                ..SearchFilter::default()
            }),
        )
    };
    let found = rig
        .index
        .search_annotations(&quoted, &of(Motivation::Tagging))
        .await
        .expect("searched");
    assert_eq!(found.len(), 1);
    let found = &found[0];
    assert!((found.score - 1.0).abs() < 1e-9);
    assert_eq!(
        found.annotation_id.as_ref().map(AnnotationId::as_str),
        Some("ann-1")
    );
    assert_eq!(found.resource_id.as_str(), "res-1");
    assert_eq!(found.text, "Ada Lovelace");
    assert_eq!(found.entity_types, Some(strings(&["Person", "Author"])));
    // It is an annotation of that motivation and of no other.
    assert!(
        rig.index
            .search_annotations(&quoted, &of(Motivation::Linking))
            .await
            .expect("searched")
            .is_empty()
    );
    rig.close().await;
}

#[tokio::test]
async fn an_annotation_that_quotes_no_text_or_only_white_space_has_no_point() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    rig.provider.forget_asked();

    rig.happened(&[
        rig.world.annotate("res-1", "ann-1", None, &[]),
        rig.world.annotate("res-1", "ann-2", Some(""), &[]),
        rig.world
            .annotate("res-1", "ann-3", Some(" \n\t\u{85}\u{3000}"), &[]),
    ])
    .await;

    assert!(rig.indexed().await.annotations.is_empty());
    assert!(rig.provider.asked().is_empty());
    // Each was an event the Smelter applied: an annotation with nothing to embed is no failure.
    assert_eq!(rig.smelter.events_processed(), 4);
    rig.close().await;
}

#[tokio::test]
async fn an_annotation_takes_the_mark_of_pixels_from_its_resources_points_and_works_nothing_out_again()
 {
    let read = read_from_pixels("Ada Lovelace wrote it");
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("scan-1", PDF, A_PDF),
        rig.world.add_text("scan-1", &read),
        rig.world
            .annotate("scan-1", "ann-1", Some("Ada Lovelace"), &[]),
    ])
    .await;
    // The same scan under another name, whose text could not be read: it has no points, and there is no mark to read.
    rig.world.held().unread.insert("scan-2".to_owned());
    rig.happened(&[
        rig.world.put("scan-2", PDF, A_PDF),
        rig.world.add_text("scan-2", &read),
        rig.world
            .annotate("scan-2", "ann-2", Some("Ada Lovelace"), &[]),
    ])
    .await;

    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![
            ("ann-1", point("scan-1", "Ada Lovelace", &[], true)),
            ("ann-2", point("scan-2", "Ada Lovelace", &[], false)),
        ])
    );
    // The first one's text was asked for at its making and is left alone when it is added, and the second's at
    // both; neither annotation asked for any.
    assert_eq!(
        rig.world.held().texts_of,
        strings(&["scan-1", "scan-2", "scan-2"])
    );
    rig.close().await;
}

// ── Order ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn the_events_of_one_resource_are_applied_one_at_a_time_in_the_order_they_arrive() {
    let rig = Rig::start(Setup::default()).await;
    let let_go = rig.provider.hold();
    rig.deliver(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.put("res-1", LATER, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
    ]);

    until(|| rig.provider.asked().len() == 1).await;
    a_while().await;

    // The first is in the provider's hands, and the second has not so much as read the bytes.
    assert_eq!(rig.world.held().read_of, strings(&["res-1"]));
    assert_eq!(rig.smelter.events_processed(), 0);

    let_go.open();
    rig.settled().await;

    assert_eq!(rig.world.held().read_of, strings(&["res-1", "res-1"]));
    // The annotation arrived last and was applied last: its quote is asked for after both readings of the bytes.
    assert_eq!(
        rig.provider.asked(),
        vec![
            vec![text(LATER)],
            vec![text(LATER)],
            strings(&["Ada Lovelace"])
        ]
    );
    assert_eq!(rig.smelter.events_processed(), 3);
    rig.close().await;
}

#[tokio::test]
async fn the_mark_added_events_of_a_resource_that_wait_together_have_one_turn_and_one_request_of_the_provider()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.put("res-2", LATER, MARKDOWN),
    ])
    .await;
    rig.provider.forget_asked();
    let described = rig.asked("browse:resource-requested").len();

    rig.happened(&[
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        rig.world
            .annotate("res-2", "ann-2", Some("Charles Babbage"), &[]),
        rig.world.annotate("res-1", "ann-3", None, &[]),
        rig.world
            .annotate("res-1", "ann-4", Some("the first program"), &[]),
    ])
    .await;

    // The quotes of one resource's annotations in one request, in the order they arrived; another resource's in its own.
    let mut asked = rig.provider.asked();
    asked.sort();
    assert_eq!(
        asked,
        vec![
            strings(&["Ada Lovelace", "the first program"]),
            strings(&["Charles Babbage"])
        ]
    );
    // Each resource is asked once whether it is archived, however many of its annotations waited.
    assert_eq!(rig.asked("browse:resource-requested").len(), described + 2);
    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![
            ("ann-1", point("res-1", "Ada Lovelace", &[], false)),
            ("ann-2", point("res-2", "Charles Babbage", &[], false)),
            ("ann-4", point("res-1", "the first program", &[], false)),
        ])
    );
    // Each was an event the Smelter applied.
    assert_eq!(rig.smelter.events_processed(), 6);
    rig.close().await;
}

#[tokio::test]
async fn an_event_of_another_kind_between_two_mark_added_events_keeps_them_in_turns_of_their_own() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    rig.provider.forget_asked();

    rig.happened(&[
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        rig.world.tag("res-1", "Person"),
        rig.world
            .annotate("res-1", "ann-2", Some("the first program"), &[]),
    ])
    .await;

    // The tag arrived between them and is applied between them: what arrived after it is not applied before it.
    assert_eq!(
        rig.provider.asked(),
        vec![strings(&["Ada Lovelace"]), strings(&["the first program"])]
    );
    assert_eq!(rig.smelter.events_processed(), 4);
    rig.close().await;
}

#[tokio::test]
async fn a_mark_added_that_arrives_once_a_turn_has_begun_waits_for_a_turn_of_its_own() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    rig.provider.forget_asked();
    let let_go = rig.provider.hold();
    rig.deliver(&[rig
        .world
        .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[])]);
    until(|| rig.provider.asked().len() == 1).await;

    // The first is in the provider's hands. Two more arrive: nothing waited for them, and they wait together.
    rig.deliver(&[
        rig.world
            .annotate("res-1", "ann-2", Some("the first program"), &[]),
        rig.world.annotate("res-1", "ann-3", Some("wrote"), &[]),
    ]);
    a_while().await;
    assert_eq!(rig.provider.asked(), vec![strings(&["Ada Lovelace"])]);

    let_go.open();
    rig.settled().await;

    assert_eq!(
        rig.provider.asked(),
        vec![
            strings(&["Ada Lovelace"]),
            strings(&["the first program", "wrote"])
        ]
    );
    assert_eq!(rig.smelter.events_processed(), 4);
    rig.close().await;
}

#[tokio::test]
async fn a_turn_of_several_mark_added_events_that_fails_counts_none() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    rig.provider.fail(true);

    rig.happened(&[
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        rig.world
            .annotate("res-1", "ann-2", Some("the first program"), &[]),
    ])
    .await;

    assert!(rig.indexed().await.annotations.is_empty());
    assert_eq!(rig.smelter.events_processed(), 1);
    rig.close().await;
}

#[tokio::test]
async fn the_work_of_two_resources_is_under_way_at_once() {
    let rig = Rig::start(Setup::default()).await;
    let let_go = rig.provider.hold();
    rig.deliver(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.put("res-2", LATER, MARKDOWN),
    ]);

    until(|| rig.provider.asked().len() == 2).await;

    // Neither is done, and each has been read and handed to the provider.
    let mut read = rig.world.held().read_of.clone();
    read.sort();
    assert_eq!(read, strings(&["res-1", "res-2"]));
    let mut texts = rig.provider.texts();
    texts.sort();
    let mut both = vec![text(TEXT), text(LATER)];
    both.sort();
    assert_eq!(texts, both);
    assert_eq!(rig.index.count().await.expect("counted"), 0);

    let_go.open();
    rig.settled().await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![
            ("res-1", stamp(TEXT, &[])),
            ("res-2", stamp(LATER, &[]))
        ])
    );
    rig.close().await;
}

#[tokio::test]
async fn the_index_ends_the_same_whichever_resources_events_are_delivered_first() {
    async fn ends(first: &str, second: &str) -> Indexed {
        let rig = Rig::start(Setup::default()).await;
        let mut events: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
        for (resource, data) in [("res-1", TEXT), ("res-2", LATER)] {
            events.insert(
                resource,
                vec![
                    rig.world.put(resource, data, MARKDOWN),
                    rig.world.tag(resource, "Person"),
                    rig.world
                        .annotate(resource, &format!("ann-of-{resource}"), Some("the"), &[]),
                ],
            );
        }
        rig.happened(&[events[first].clone(), events[second].clone()].concat())
            .await;
        let held = rig.indexed().await;
        rig.close().await;
        held
    }

    let one_way = ends("res-1", "res-2").await;
    let the_other = ends("res-2", "res-1").await;

    assert_eq!(one_way, the_other);
    assert_eq!(
        one_way.stamps,
        by_name(vec![
            ("res-1", stamp(TEXT, &["Person"])),
            ("res-2", stamp(LATER, &["Person"]))
        ])
    );
    assert_eq!(
        one_way.annotations.keys().cloned().collect::<Vec<_>>(),
        strings(&["ann-of-res-1", "ann-of-res-2"])
    );
}

#[tokio::test]
async fn an_event_delivered_twice_in_a_row_changes_nothing_the_second_time() {
    let rig = Rig::start(Setup::default()).await;
    let events = [
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.tag("res-1", "Person"),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        rig.world.unannotate("res-1", "ann-1"),
        rig.world.archive("res-1"),
        rig.world.unarchive("res-1"),
    ];
    for event in events {
        rig.happened(std::slice::from_ref(&event)).await;
        let once = rig.indexed().await;
        let points = rig.index.count().await.expect("counted");

        rig.happened(&[event]).await;

        assert_eq!(rig.indexed().await, once);
        assert_eq!(rig.index.count().await.expect("counted"), points);
    }
    rig.close().await;
}

#[tokio::test]
async fn an_event_that_fails_stops_its_resources_record_until_the_next_sweep_and_holds_up_no_other()
{
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-2", TEXT, MARKDOWN)])
        .await;
    rig.provider.fail(true);

    // One resource's event fails at the provider. Another resource's, which asks the provider nothing, is applied.
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.tag("res-2", "Person"),
    ])
    .await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-2", stamp(TEXT, &["Person"]))])
    );
    assert_eq!(rig.signals(), vec![indexed("res-2", TEXT)]);
    assert_eq!(rig.smelter.events_processed(), 2);
    assert_eq!(rig.smelter.following().stopped, 1);

    // The resource's next event waits where its record stopped, though the provider answers again.
    rig.provider.fail(false);
    rig.happened(&[rig.world.put("res-1", LATER, MARKDOWN)])
        .await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-2", stamp(TEXT, &["Person"]))])
    );
    assert_eq!(rig.smelter.events_processed(), 2);

    // The next sweep takes the resource's record on from where it stopped: both its events, in order.
    rig.reopened().await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![
            ("res-2", stamp(TEXT, &["Person"])),
            ("res-1", stamp(LATER, &[]))
        ])
    );
    assert_eq!(rig.smelter.events_processed(), 4);
    assert_eq!(rig.smelter.following().stopped, 0);
    rig.close().await;
}

#[tokio::test]
async fn planned_work_takes_its_turn_among_a_resources_events_and_puts_back_nothing_a_later_event_changed()
 {
    // A resource the record holds and no cursor names: the Smelter's start is a reconcile, which plans to index it.
    let world = Arc::new(World::default());
    world.put("res-1", TEXT, MARKDOWN);
    let provider = Provider::default();
    let let_go = provider.hold();
    let rig = Rig::start_on(
        world,
        Setup {
            provider,
            ..Setup::default()
        },
    )
    .await;
    until(|| rig.provider.asked().len() == 1).await;

    // The planned work is in the provider's hands with the bytes it read. New bytes are recorded, and their event arrives.
    rig.deliver(&[rig.world.put("res-1", LATER, MARKDOWN)]);
    a_while().await;
    assert_eq!(rig.world.held().read_of, strings(&["res-1"]));

    let_go.open();
    rig.started().await;

    let held = rig.indexed().await;
    assert_eq!(held.stamps, by_name(vec![("res-1", stamp(LATER, &[]))]));
    assert_eq!(held.chunks, by_name(vec![("res-1", vec![text(LATER)])]));
    assert_eq!(
        rig.signals(),
        vec![indexed("res-1", TEXT), indexed("res-1", LATER)]
    );
    rig.close().await;
}

// ── What it decides ────────────────────────────────────────────────────

/// Nothing but white space, which U+0085 and U+3000 are.
const WHITE_SPACE: &str = " \n\t\u{85}\u{3000}";

#[tokio::test]
async fn every_decision_is_signalled_with_the_resource_the_checksum_and_the_outcome() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    rig.happened(&[rig.world.put("img-1", PNG, "image/png")])
        .await;
    rig.happened(&[rig.world.put("res-1", LATER, MARKDOWN)])
        .await;

    assert_eq!(
        rig.signals(),
        vec![
            indexed("res-1", TEXT),
            skipped("img-1", PNG, "no-extractor"),
            indexed("res-1", LATER)
        ]
    );
    rig.close().await;
}

/// Have `look` done before each `smelt:settled` the rig's Smelter sends, and
/// keep what it came to.
fn before_each_signal<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
    rig: &Rig,
    look: impl Fn() -> F + Send + Sync + 'static,
) -> Arc<Mutex<Vec<T>>> {
    let seen: Arc<Mutex<Vec<T>>> = Arc::default();
    let keeping = seen.clone();
    let look = Arc::new(look);
    rig.transport.before_each_signal(Arc::new(move || {
        let (look, keeping) = (look.clone(), keeping.clone());
        async move {
            let saw = look().await;
            keeping.lock().expect("what was seen").push(saw);
            Ok(())
        }
        .boxed()
    }));
    seen
}

#[tokio::test]
async fn indexed_is_signalled_once_the_points_are_written() {
    let rig = Rig::start(Setup::default()).await;
    let index = rig.index.clone();
    let at_the_signal = before_each_signal(&rig, move || {
        let index = index.clone();
        async move { held_by(&index.memory).await }
    });

    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;

    let seen = at_the_signal.lock().expect("seen").clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].stamps, by_name(vec![("res-1", stamp(TEXT, &[]))]));
    assert_eq!(seen[0].chunks, by_name(vec![("res-1", vec![text(TEXT)])]));
    assert_eq!(rig.signals(), vec![indexed("res-1", TEXT)]);
    rig.close().await;
}

/// A resource that had text is given `data`, and then `anchored_text` of it
/// where there is one: it is skipped for `reason`.
async fn a_skipped_resource_has_no_points(
    data: &[u8],
    content_type: &str,
    anchored_text: Option<&[u8]>,
    reason: &str,
) {
    let rig = Rig::start(Setup::default()).await;
    let index = rig.index.clone();
    let at_the_signal = before_each_signal(&rig, move || {
        let index = index.clone();
        async move { held_by(&index.memory).await }
    });
    // Bytes that give text first: the points made from them are taken out when the resource's bytes give none.
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    assert_eq!(rig.index.count().await.expect("counted"), 1);
    rig.provider.forget_asked();

    rig.happened(&[rig.world.put("res-1", data, content_type)])
        .await;
    if let Some(anchored_text) = anchored_text {
        rig.happened(&[rig.world.add_text("res-1", anchored_text)])
            .await;
    }

    assert_eq!(rig.index.count().await.expect("counted"), 0);
    // A decline of a type that has text is remembered, by the bytes, the type and the anchored text that says so.
    // One of a type with none is not: the catalog says that much of it.
    let kept = Declined {
        content_checksum: checksum_of(data),
        anchored_text_checksum: anchored_text.map(checksum_of),
        media_type: content_type.to_owned(),
        reason: reason.to_owned(),
    };
    let remembered = if reason == "no-extractor" {
        BTreeMap::new()
    } else {
        by_name(vec![("res-1", kept)])
    };
    assert_eq!(rig.indexed().await.declined, remembered);
    // The index says all of it before the skip is signalled.
    let seen = at_the_signal.lock().expect("seen").clone();
    assert_eq!(seen.len(), 2);
    assert!(seen[1].stamps.is_empty());
    assert_eq!(seen[1].declined, remembered);
    // What is signalled is the checksum of the resource's bytes, and never of its anchored text's.
    assert_eq!(
        rig.signals(),
        vec![indexed("res-1", TEXT), skipped("res-1", data, reason)]
    );
    assert!(rig.provider.asked().is_empty());
    rig.close().await;
}

#[tokio::test]
async fn a_resource_of_a_type_with_no_text_is_skipped_and_has_no_points() {
    a_skipped_resource_has_no_points(PNG, "image/png", None, "no-extractor").await;
}

#[tokio::test]
async fn a_resource_whose_text_is_white_space_is_skipped_and_has_no_points() {
    a_skipped_resource_has_no_points(WHITE_SPACE.as_bytes(), "text/plain", None, "empty").await;
}

#[tokio::test]
async fn a_document_whose_anchored_text_is_white_space_is_skipped_and_has_no_points() {
    a_skipped_resource_has_no_points(PDF, A_PDF, Some(&saying(WHITE_SPACE)), "empty").await;
}

#[tokio::test]
async fn a_document_whose_anchored_text_says_it_was_declined_is_skipped_for_the_reason_it_states() {
    // Every way there is, as Protocol lists them.
    let schema = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../protocol/specs/src/components/schemas/ExtractionDeclinedReason.json");
    let schema: Value =
        serde_json::from_slice(&std::fs::read(schema).expect("the schema")).expect("a schema");
    let reasons = schema["enum"].as_array().expect("its words");
    assert!(!reasons.is_empty());
    for reason in reasons {
        let reason = reason.as_str().expect("a word");
        a_skipped_resource_has_no_points(PDF, A_PDF, Some(&declining(reason)), reason).await;
    }
}

#[tokio::test]
async fn a_decline_is_forgotten_when_the_resource_is_indexed_and_when_it_is_archived() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", BLANK, "text/plain"),
        rig.world.put("res-2", BLANK, "text/plain"),
    ])
    .await;
    let kept = blank(BLANK);
    assert_eq!(
        rig.indexed().await.declined,
        by_name(vec![("res-1", kept.clone()), ("res-2", kept)])
    );

    // One is given bytes that have text, and the other is archived: neither is a declined resource of the catalog.
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.archive("res-2"),
    ])
    .await;

    let held = rig.indexed().await;
    assert!(held.declined.is_empty());
    assert_eq!(held.stamps, by_name(vec![("res-1", stamp(TEXT, &[]))]));
    rig.close().await;
}

#[tokio::test]
async fn a_skipped_resource_keeps_the_points_of_its_annotations() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
    ])
    .await;

    rig.happened(&[rig.world.put("res-1", BLANK, "text/plain")])
        .await;

    let held = rig.indexed().await;
    // The resource's own points are gone. The annotation is still in the record, and quotes what it quotes.
    assert!(held.stamps.is_empty());
    assert_eq!(
        held.annotations,
        by_name(vec![("ann-1", point("res-1", "Ada Lovelace", &[], false))])
    );
    rig.close().await;
}

#[tokio::test]
async fn bytes_that_could_not_be_read_are_no_decision() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    rig.world.held().unread.insert("res-1".to_owned());

    rig.happened(&[
        rig.world.put("res-1", LATER, MARKDOWN),
        rig.world.put("res-2", LATER, MARKDOWN),
    ])
    .await;

    let held = rig.indexed().await;
    // The points it had are as they were, and nothing was signalled of it. The other resource was indexed.
    assert_eq!(
        held.stamps,
        by_name(vec![
            ("res-1", stamp(TEXT, &[])),
            ("res-2", stamp(LATER, &[]))
        ])
    );
    assert_eq!(
        held.chunks,
        by_name(vec![
            ("res-1", vec![text(TEXT)]),
            ("res-2", vec![text(LATER)])
        ])
    );
    assert_eq!(
        rig.signals(),
        vec![indexed("res-1", TEXT), indexed("res-2", LATER)]
    );
    rig.close().await;
}

#[tokio::test]
async fn a_signal_that_cannot_be_sent_does_not_undo_what_was_indexed() {
    let rig = Rig::start(Setup::default()).await;
    let refused: Arc<Mutex<Vec<&str>>> = Arc::default();
    let refusing = refused.clone();
    rig.transport.before_each_signal(Arc::new(move || {
        refusing.lock().expect("refused").push("smelt:settled");
        async {
            Err(TransportError::without_response(
                "the gateway did not take the signal",
                TransportErrorCode::Unavailable,
            ))
        }
        .boxed()
    }));

    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;

    let held = rig.indexed().await;
    assert_eq!(held.stamps, by_name(vec![("res-1", stamp(TEXT, &[]))]));
    assert_eq!(held.chunks, by_name(vec![("res-1", vec![text(TEXT)])]));
    // The signal was tried and was not sent, and the event is one the Smelter applied all the same.
    assert_eq!(*refused.lock().expect("refused"), vec!["smelt:settled"]);
    assert!(rig.signals().is_empty());
    assert_eq!(rig.smelter.events_processed(), 1);
    rig.close().await;
}

// ── The anchored text ──────────────────────────────────────────────────

/// The points of a PDF, `pdf-1`, that were made of what an anchored text
/// says.
async fn assert_is_indexed_as(rig: &Rig, data: &[u8], anchored_text: &[u8], words: &str) {
    let held = rig.indexed().await;
    assert_eq!(held.stamps["pdf-1"], stamp_of(data, anchored_text));
    assert_eq!(held.chunks["pdf-1"], strings(&[words]));
    assert!(held.declined.is_empty());
}

#[tokio::test]
async fn a_document_with_no_anchored_text_is_not_read_and_nothing_is_decided_of_it() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world
            .annotate("pdf-1", "ann-1", Some("the treaty"), &[]),
        rig.world.clone_of("pdf-2", "pdf-1"),
    ])
    .await;

    let held = rig.indexed().await;
    assert!(held.stamps.is_empty());
    assert!(held.declined.is_empty());
    // What an annotation on it quotes is text, whether or not the document has one.
    assert_eq!(
        held.annotations,
        by_name(vec![("ann-1", point("pdf-1", "the treaty", &[], false))])
    );
    assert!(rig.world.held().read_of.is_empty());
    assert!(rig.world.held().texts_of.is_empty());
    assert!(rig.signals().is_empty());
    // Each event was applied: that there is no text yet is no failure.
    assert_eq!(rig.smelter.events_processed(), 3);
    assert_eq!(rig.smelter.following().stopped, 0);
    rig.close().await;
}

#[tokio::test]
async fn a_document_is_indexed_from_the_anchored_text_it_is_given_and_its_own_bytes_are_not_read() {
    let its_text = saying(ITS_WORDS);
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("pdf-1", PDF, A_PDF)]).await;
    rig.happened(&[rig.world.add_text("pdf-1", &its_text)])
        .await;

    // The points say which bytes the text was read from, and which text it was.
    assert_is_indexed_as(&rig, PDF, &its_text, ITS_WORDS).await;
    assert!(rig.world.held().read_of.is_empty());
    assert_eq!(rig.world.held().texts_of, strings(&["pdf-1"]));
    // Whoever waits knows the document by its bytes, and not by its text's.
    assert_eq!(rig.signals(), vec![indexed("pdf-1", PDF)]);
    rig.close().await;
}

#[tokio::test]
async fn a_file_beside_a_resource_whose_bytes_are_its_text_is_not_read_for_it_whatever_it_is() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    let before = rig.indexed().await;

    rig.happened(&[rig.world.add_text("res-1", &saying(ITS_WORDS))])
        .await;

    assert_eq!(rig.indexed().await, before);
    assert!(rig.world.held().texts_of.is_empty());
    assert_eq!(rig.signals(), vec![indexed("res-1", TEXT)]);
    rig.close().await;
}

#[tokio::test]
async fn a_newer_anchored_text_of_the_same_bytes_is_what_is_indexed_from_then_on() {
    let (its_text, corrected) = (read_from_pixels(ITS_WORDS), saying(OTHER_WORDS));
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world.add_text("pdf-1", &its_text),
    ])
    .await;
    assert!(rig.indexed().await.stamps["pdf-1"].machine_read);

    rig.happened(&[rig.world.add_text("pdf-1", &corrected)])
        .await;

    // It was written out by somebody, and so carries no mark of pixels.
    assert_is_indexed_as(&rig, PDF, &corrected, OTHER_WORDS).await;
    assert_eq!(
        rig.signals(),
        vec![indexed("pdf-1", PDF), indexed("pdf-1", PDF)]
    );
    rig.close().await;
}

#[tokio::test]
async fn a_document_that_was_declined_is_indexed_from_a_text_of_it_and_skipped_again_where_a_newer_one_says_so()
 {
    let (declined, its_text) = (declining("no-text-layer"), saying(ITS_WORDS));
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world.add_text("pdf-1", &declined),
    ])
    .await;
    assert_eq!(
        rig.indexed().await.declined,
        by_name(vec![(
            "pdf-1",
            declined_by(PDF, &declined, "no-text-layer")
        )])
    );

    rig.happened(&[rig.world.add_text("pdf-1", &its_text)])
        .await;
    assert_is_indexed_as(&rig, PDF, &its_text, ITS_WORDS).await;

    let declined = declining("corrupt");
    rig.happened(&[rig.world.add_text("pdf-1", &declined)])
        .await;
    let held = rig.indexed().await;
    assert!(held.stamps.is_empty());
    assert_eq!(
        held.declined,
        by_name(vec![("pdf-1", declined_by(PDF, &declined, "corrupt"))])
    );
    assert_eq!(
        rig.signals(),
        vec![
            skipped("pdf-1", PDF, "no-text-layer"),
            indexed("pdf-1", PDF),
            skipped("pdf-1", PDF, "corrupt")
        ]
    );
    rig.close().await;
}

/// The event that adds what a resource was already indexed from, or skipped
/// for, changes nothing, and nothing is read or signalled a second time.
async fn what_is_indexed_already_is_left_as_it_is(rig: Rig, added: Value, signalled: &[Signal]) {
    let before = rig.indexed().await;
    assert_eq!(rig.signals(), signalled);
    let (read_of, texts_of) = {
        let held = rig.world.held();
        (held.read_of.clone(), held.texts_of.clone())
    };

    let applied = rig.smelter.events_processed();
    rig.happened(&[added]).await;

    assert_eq!(rig.smelter.events_processed(), applied + 1);
    assert_eq!(rig.indexed().await, before);
    assert_eq!(rig.signals(), signalled);
    assert_eq!(rig.world.held().read_of, read_of);
    assert_eq!(rig.world.held().texts_of, texts_of);
    rig.close().await;
}

#[tokio::test]
async fn an_anchored_text_that_is_added_where_the_document_was_indexed_from_it_already_changes_nothing()
 {
    let rig = Rig::start(Setup::default()).await;
    // The document's making is taken once its text is there, as a start that catches up takes it.
    let created = rig.world.put("pdf-1", PDF, A_PDF);
    let added = rig.world.add_text("pdf-1", &saying(ITS_WORDS));
    rig.happened(&[created]).await;
    what_is_indexed_already_is_left_as_it_is(rig, added, &[indexed("pdf-1", PDF)]).await;
}

#[tokio::test]
async fn an_anchored_text_that_is_added_where_the_document_was_skipped_for_it_already_changes_nothing()
 {
    let rig = Rig::start(Setup::default()).await;
    let created = rig.world.put("pdf-1", PDF, A_PDF);
    let added = rig.world.add_text("pdf-1", &declining("encrypted"));
    rig.happened(&[created]).await;
    let signalled = [skipped("pdf-1", PDF, "encrypted")];
    what_is_indexed_already_is_left_as_it_is(rig, added, &signalled).await;
}

#[tokio::test]
async fn a_display_that_is_added_where_the_resource_was_indexed_from_it_already_changes_nothing() {
    let rig = Rig::start(Setup::default()).await;
    let created = rig.world.put("res-1", TEXT, MARKDOWN);
    rig.happened(std::slice::from_ref(&created)).await;
    let added = display_added(&rig.world.put("res-1", TEXT, MARKDOWN));
    what_is_indexed_already_is_left_as_it_is(rig, added, &[indexed("res-1", TEXT)]).await;
}

#[tokio::test]
async fn an_anchored_text_of_bytes_the_document_no_longer_has_changes_nothing() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world.put("pdf-1", OTHER_PDF, A_PDF),
    ])
    .await;

    // Somebody was reading the first bytes when the document was given the second.
    let read_from = checksum_of(PDF);
    rig.happened(&[rig
        .world
        .add_text_of("pdf-1", &read_from, &saying(ITS_WORDS))])
        .await;

    assert!(rig.indexed().await.stamps.is_empty());
    assert!(rig.world.held().texts_of.is_empty());
    assert!(rig.signals().is_empty());
    rig.close().await;
}

#[tokio::test]
async fn a_document_given_new_bytes_keeps_the_points_of_the_old_until_it_has_a_text_of_the_new() {
    let (its_text, of_the_new) = (saying(ITS_WORDS), saying(OTHER_WORDS));
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world.add_text("pdf-1", &its_text),
    ])
    .await;
    rig.happened(&[rig.world.put("pdf-1", OTHER_PDF, A_PDF)])
        .await;

    // It is found by its old words, and nothing is said of the new bytes.
    assert_is_indexed_as(&rig, PDF, &its_text, ITS_WORDS).await;
    assert_eq!(rig.signals(), vec![indexed("pdf-1", PDF)]);

    // The points are the resource's as before: they follow its entity types.
    rig.happened(&[rig.world.tag("pdf-1", "Treaty")]).await;
    assert_eq!(
        rig.indexed().await.stamps["pdf-1"],
        ResourceStamp {
            entity_types: strings(&["Treaty"]),
            ..stamp_of(PDF, &its_text)
        }
    );
    rig.happened(&[rig.world.untag("pdf-1", "Treaty")]).await;

    rig.happened(&[rig.world.add_text("pdf-1", &of_the_new)])
        .await;
    assert_is_indexed_as(&rig, OTHER_PDF, &of_the_new, OTHER_WORDS).await;
    assert_eq!(
        rig.signals(),
        vec![indexed("pdf-1", PDF), indexed("pdf-1", OTHER_PDF)]
    );
    rig.close().await;
}

#[tokio::test]
async fn a_document_given_new_bytes_that_have_no_text_is_taken_out_when_it_is_archived() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world.add_text("pdf-1", &saying(ITS_WORDS)),
    ])
    .await;
    rig.happened(&[rig.world.put("pdf-1", OTHER_PDF, A_PDF)])
        .await;
    assert_eq!(rig.index.count().await.expect("counted"), 1);

    rig.happened(&[rig.world.archive("pdf-1")]).await;

    assert_eq!(rig.index.count().await.expect("counted"), 0);
    rig.close().await;
}

#[tokio::test]
async fn what_is_remembered_of_a_skipped_document_stays_when_it_is_given_bytes_that_have_no_text() {
    let declined = declining("no-text-layer");
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world.add_text("pdf-1", &declined),
    ])
    .await;
    rig.happened(&[rig.world.put("pdf-1", OTHER_PDF, A_PDF)])
        .await;

    assert_eq!(
        rig.indexed().await.declined,
        by_name(vec![(
            "pdf-1",
            declined_by(PDF, &declined, "no-text-layer")
        )])
    );
    assert_eq!(rig.signals(), vec![skipped("pdf-1", PDF, "no-text-layer")]);
    rig.close().await;
}

#[tokio::test]
async fn a_document_whose_earlier_bytes_come_back_is_indexed_from_the_text_they_had_and_signalled()
{
    let its_text = saying(ITS_WORDS);
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world.add_text("pdf-1", &its_text),
    ])
    .await;
    rig.happened(&[rig.world.put("pdf-1", OTHER_PDF, A_PDF)])
        .await;
    // The points are still those of the first bytes, and so the index says what it is about to say again. Whoever
    // saw the bytes come back waits for the signal all the same.
    assert_is_indexed_as(&rig, PDF, &its_text, ITS_WORDS).await;

    rig.happened(&[rig.world.put("pdf-1", PDF, A_PDF)]).await;

    assert_is_indexed_as(&rig, PDF, &its_text, ITS_WORDS).await;
    assert_eq!(
        rig.signals(),
        vec![indexed("pdf-1", PDF), indexed("pdf-1", PDF)]
    );
    rig.close().await;
}

#[tokio::test]
async fn an_anchored_text_replaced_while_it_is_read_is_left_for_the_one_the_document_has_by_then() {
    let (its_text, newer) = (saying(ITS_WORDS), saying(OTHER_WORDS));
    let rig = Rig::start(Setup::default()).await;
    let created = rig.world.put("pdf-1", PDF, A_PDF);
    rig.world.add_text("pdf-1", &its_text);
    let held = rig.world.hold_the_next_read();
    rig.deliver(&[created]);
    within(held.began.notified()).await;

    // The one it asks for is not there any more by the time its file is read.
    let added = rig.world.add_text("pdf-1", &newer);
    held.let_go.notify_one();
    until(|| !rig.signals().is_empty()).await;

    assert_is_indexed_as(&rig, PDF, &newer, OTHER_WORDS).await;
    assert_eq!(rig.world.held().texts_of, strings(&["pdf-1", "pdf-1"]));

    // Its own event finds it indexed.
    rig.happened(&[added]).await;
    assert_eq!(rig.signals(), vec![indexed("pdf-1", PDF)]);
    rig.close().await;
}

#[tokio::test]
async fn a_document_given_new_bytes_while_its_text_is_read_is_left_until_there_is_a_text_of_them() {
    let rig = Rig::start(Setup::default()).await;
    let created = rig.world.put("pdf-1", PDF, A_PDF);
    rig.world.add_text("pdf-1", &saying(ITS_WORDS));
    let held = rig.world.hold_the_next_read();
    rig.deliver(&[created]);
    within(held.began.notified()).await;

    rig.world.put("pdf-1", OTHER_PDF, A_PDF);
    held.let_go.notify_one();
    rig.settled().await;

    assert!(rig.indexed().await.stamps.is_empty());
    assert_eq!(rig.world.held().texts_of, strings(&["pdf-1"]));
    assert!(rig.signals().is_empty());
    assert_eq!(rig.smelter.following().stopped, 0);
    rig.close().await;
}

#[tokio::test]
async fn a_document_archived_while_its_text_is_read_has_no_point() {
    let rig = Rig::start(Setup::default()).await;
    let created = rig.world.put("pdf-1", PDF, A_PDF);
    rig.world.add_text("pdf-1", &saying(ITS_WORDS));
    let held = rig.world.hold_the_next_read();
    rig.deliver(&[created]);
    within(held.began.notified()).await;

    // It is given another text, so that the one asked for is gone, and archived.
    rig.world.add_text("pdf-1", &saying(OTHER_WORDS));
    rig.world.archive("pdf-1");
    held.let_go.notify_one();
    rig.settled().await;

    assert_eq!(rig.index.count().await.expect("counted"), 0);
    assert!(rig.signals().is_empty());
    rig.close().await;
}

#[tokio::test]
async fn bytes_whose_type_has_a_derived_text_where_the_description_said_otherwise_are_looked_at_again()
 {
    let its_text = saying(ITS_WORDS);
    let rig = Rig::start(Setup::default()).await;
    // Its description says it is Markdown when it is asked for, and by the time it is read it is a PDF.
    let created = rig.world.put("pdf-1", TEXT, MARKDOWN);
    let held = rig.world.hold_the_next_read();
    rig.deliver(&[created]);
    within(held.began.notified()).await;
    rig.world.put("pdf-1", PDF, A_PDF);
    rig.world.add_text("pdf-1", &its_text);
    held.let_go.notify_one();
    rig.settled().await;

    assert_is_indexed_as(&rig, PDF, &its_text, ITS_WORDS).await;
    assert_eq!(rig.world.held().read_of, strings(&["pdf-1"]));
    assert_eq!(rig.world.held().texts_of, strings(&["pdf-1"]));
    assert_eq!(rig.signals()[0], indexed("pdf-1", PDF));
    rig.close().await;
}

/// A document that is indexed is given an anchored text that cannot be used,
/// by `spoil`: nothing is decided, its points stay, and its text is read
/// `reads` times more.
async fn a_text_that_cannot_be_used_is_no_decision(
    unusable: &[u8],
    spoil: impl Fn(&World),
    reads: usize,
) {
    logging();
    let its_text = saying(ITS_WORDS);
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("pdf-1", PDF, A_PDF),
        rig.world.add_text("pdf-1", &its_text),
    ])
    .await;
    let had = rig.indexed().await;
    let added = rig.world.add_text("pdf-1", unusable);
    spoil(&rig.world);

    rig.happened(&[added]).await;

    assert_eq!(rig.indexed().await, had);
    assert_eq!(rig.world.held().texts_of.len(), 1 + reads);
    assert_eq!(rig.signals(), vec![indexed("pdf-1", PDF)]);
    // It is no failure of the event's either: the document's record goes on.
    assert_eq!(rig.smelter.events_processed(), 3);
    assert_eq!(rig.smelter.following().stopped, 0);
    rig.close().await;
}

#[tokio::test]
async fn an_anchored_text_whose_file_has_other_bytes_is_read_once_more_and_then_is_unread() {
    let other = saying(OTHER_WORDS);
    let written_over = other.clone();
    a_text_that_cannot_be_used_is_no_decision(
        &other,
        move |world| {
            world.held().written_over.insert(
                ("pdf-1".to_owned(), checksum_of(&written_over)),
                saying("What a checkout put there."),
            );
        },
        2,
    )
    .await;
}

#[tokio::test]
async fn an_anchored_text_whose_file_cannot_be_read_is_unread_and_asked_for_once() {
    a_text_that_cannot_be_used_is_no_decision(
        &saying(OTHER_WORDS),
        |world| {
            world.held().unread.insert("pdf-1".to_owned());
        },
        1,
    )
    .await;
}

#[tokio::test]
async fn an_anchored_text_that_does_not_unpack_is_unread_and_asked_for_once() {
    a_text_that_cannot_be_used_is_no_decision(NO_ANCHORED_TEXT, |_| {}, 1).await;
}

#[test]
fn an_anchored_text_that_cannot_be_used_is_said_to_be_unread_once_and_why() {
    let table = smelter_messages(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol"))
        .expect("the Smelter's messages are read as their type");
    let row = table
        .logged
        .iter()
        .find(|row| row.name == "content-unread")
        .expect("the table states what is said of content that was not read");
    let not_unpacked = unpack_anchored_text(NO_ANCHORED_TEXT).expect_err("it is no anchored text");
    for (test, why) in [
        (
            "an_anchored_text_whose_file_has_other_bytes_is_read_once_more_and_then_is_unread",
            format!(
                "the file read as the anchored text of pdf-1 is not the one of checksum {}",
                checksum_of(&saying(OTHER_WORDS))
            ),
        ),
        (
            "an_anchored_text_whose_file_cannot_be_read_is_unread_and_asked_for_once",
            "the bytes of pdf-1 could not be read".to_owned(),
        ),
        (
            "an_anchored_text_that_does_not_unpack_is_unread_and_asked_for_once",
            said::words_of(&not_unpacked),
        ),
    ] {
        let mut said = logged_by(test);
        said.retain(|line| line["message"] == json!(row.message));
        let carried = Map::from_iter([("error".to_owned(), json!(why))]);
        assert_eq!(
            said,
            [line_of(row, &[("resourceId", "pdf-1")], carried)],
            "{test}"
        );
    }
}

// ── Reconcile ──────────────────────────────────────────────────────────

/// The summary of a reconcile that held `eligible` resources of the catalog
/// and ended with `indexed` of them having points, and came to nothing else.
fn came_to(eligible: u64, indexed: u64) -> CameTo {
    CameTo {
        embedded: 0,
        skipped: BTreeMap::new(),
        unavailable: 0,
        failed: 0,
        restamped: 0,
        resources_purged: 0,
        annotations: 0,
        annotations_restamped: 0,
        annotations_purged: 0,
        eligible,
        indexed,
    }
}

/// What a reconcile of the rig's Smelter came to.
async fn reconciled(rig: &Rig) -> SmelterReconcileSummary {
    rig.smelter
        .reconcile()
        .await
        .expect("the reconcile is done")
}

/// Begin a reconcile and hold it where it has read everything and planned
/// nothing, do `meanwhile`, and then let it go on: what the reconcile came
/// to.
///
/// The last thing it reads is the annotations of the catalog's last resource,
/// and that read is held with its answer. So what `meanwhile` delivers
/// arrives, and is applied, after the reconcile read.
async fn planned_then(rig: &Rig, meanwhile: impl Future<Output = ()>) -> SmelterReconcileSummary {
    let catalog = rig.world.catalog(Some(false));
    let last = catalog.last().expect("a resource")["@id"]
        .as_str()
        .expect("a resource's id")
        .to_owned();
    let read = rig.world.held().annotations_of.len();
    let held = rig.world.hold_the_annotations_of(&last);
    let (summary, ()) = tokio::join!(reconciled(rig), async {
        within(held.began.notified()).await;
        assert_eq!(rig.world.held().annotations_of.len(), read + catalog.len());
        meanwhile.await;
        a_while().await;
        held.let_go.notify_one();
    });
    rig.settled().await;
    summary
}

#[tokio::test]
async fn an_empty_index_is_filled_whole_and_a_later_start_plans_nothing() {
    let its_text = saying(ITS_WORDS);
    let first = Rig::start(Setup::default()).await;
    let world = &first.world;
    world.put("res-1", TEXT, MARKDOWN);
    world.tag("res-1", "Person");
    world.put("res-2", LATER, MARKDOWN);
    world.put("pdf-1", PDF, A_PDF);
    world.add_text("pdf-1", &its_text);
    world.put("img-1", PNG, "image/png");
    world.annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]);
    world.annotate("res-2", "ann-2", None, &[]);
    // An annotation that quotes text is indexed on any resource of the catalog, one with no text of its own too.
    world.annotate("img-1", "ann-3", Some("a caption"), &[]);

    let summary = reconciled(&first).await;

    assert_eq!(
        summary,
        CameTo {
            embedded: 3,
            annotations: 2,
            ..came_to(3, 3)
        }
        .summary()
    );
    let held = first.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![
            ("res-1", stamp(TEXT, &["Person"])),
            ("res-2", stamp(LATER, &[])),
            ("pdf-1", stamp_of(PDF, &its_text)),
        ])
    );
    assert_eq!(
        held.annotations,
        by_name(vec![
            ("ann-1", point("res-1", "Ada Lovelace", &[], false)),
            ("ann-3", point("img-1", "a caption", &[], false)),
        ])
    );
    // Each resource it indexed is signalled, as one indexed by an event is.
    let signalled: BTreeSet<_> = first.signals().into_iter().collect();
    assert_eq!(
        signalled,
        BTreeSet::from([
            indexed("res-1", TEXT),
            indexed("res-2", LATER),
            indexed("pdf-1", PDF)
        ])
    );
    assert_eq!(first.signals().len(), 3);
    // The document's text was read, and none of its own bytes.
    let read = first.world.held().read_of.clone();
    assert_eq!(read.len(), 2);
    assert!(!read.contains(&"pdf-1".to_owned()));
    let kept = first.kept();
    first.close().await;

    let later = Rig::start_with(kept, Setup::default()).await;
    assert_eq!(reconciled(&later).await, came_to(3, 3).summary());

    assert_eq!(later.indexed().await, held);
    assert!(later.provider.asked().is_empty());
    assert_eq!(later.world.held().read_of, read);
    assert_eq!(later.world.held().texts_of, strings(&["pdf-1"]));
    assert!(later.signals().is_empty());
    later.close().await;
}

#[tokio::test]
async fn a_resource_whose_points_carry_another_checksum_than_the_catalog_states_is_indexed_again() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world.put("res-2", LATER, MARKDOWN),
    ])
    .await;
    // New bytes, recorded where the Smelter did not follow.
    rig.world.put("res-1", NEWER, MARKDOWN);
    rig.provider.forget_asked();

    assert_eq!(
        reconciled(&rig).await,
        CameTo {
            embedded: 1,
            ..came_to(2, 2)
        }
        .summary()
    );

    let held = rig.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![
            ("res-1", stamp(NEWER, &[])),
            ("res-2", stamp(LATER, &[]))
        ])
    );
    assert_eq!(
        held.chunks,
        by_name(vec![
            ("res-1", vec![text(NEWER)]),
            ("res-2", vec![text(LATER)])
        ])
    );
    assert_eq!(rig.provider.asked(), vec![vec![text(NEWER)]]);
    assert_eq!(rig.signals()[2..], [indexed("res-1", NEWER)]);
    rig.close().await;
}

#[tokio::test]
async fn points_that_carry_other_entity_types_have_them_rewritten_and_nothing_is_embedded() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    // A tag, recorded where the Smelter did not follow. It changes no byte.
    rig.world.tag("res-1", "Person");
    rig.provider.forget_asked();

    assert_eq!(
        reconciled(&rig).await,
        CameTo {
            restamped: 1,
            ..came_to(1, 1)
        }
        .summary()
    );

    let held = rig.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![("res-1", stamp(TEXT, &["Person"]))])
    );
    assert_eq!(held.chunks, by_name(vec![("res-1", vec![text(TEXT)])]));
    assert!(rig.provider.asked().is_empty());
    assert_eq!(rig.world.held().read_of, strings(&["res-1"]));
    assert_eq!(rig.signals(), vec![indexed("res-1", TEXT)]);
    rig.close().await;
}

#[tokio::test]
async fn a_start_indexes_a_document_whose_text_was_added_or_replaced_where_it_did_not_follow() {
    let (its_text, newer) = (saying(ITS_WORDS), saying(OTHER_WORDS));
    let rig = Rig::start(Setup::default()).await;
    let world = &rig.world;
    rig.happened(&[
        world.put("pdf-1", PDF, A_PDF),
        world.add_text("pdf-1", &its_text),
        world.put("pdf-2", PDF, A_PDF),
        world.put("pdf-3", PDF, A_PDF),
        world.add_text("pdf-3", &declining("no-text-layer")),
        world.put("pdf-4", PDF, A_PDF),
        world.add_text("pdf-4", &its_text),
    ])
    .await;
    // The first and the third are given another text, and the second its first. The fourth has the one it had.
    world.add_text("pdf-1", &newer);
    world.add_text("pdf-2", &newer);
    world.add_text("pdf-3", &newer);
    let (signals, read) = (rig.signals().len(), rig.world.held().texts_of.len());

    assert_eq!(
        reconciled(&rig).await,
        CameTo {
            embedded: 3,
            ..came_to(4, 4)
        }
        .summary()
    );

    let held = rig.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![
            ("pdf-1", stamp_of(PDF, &newer)),
            ("pdf-2", stamp_of(PDF, &newer)),
            ("pdf-3", stamp_of(PDF, &newer)),
            ("pdf-4", stamp_of(PDF, &its_text)),
        ])
    );
    assert!(held.declined.is_empty());
    assert_eq!(rig.signals().len(), signals + 3);
    assert_eq!(rig.world.held().texts_of.len(), read + 3);
    rig.close().await;
}

#[tokio::test]
async fn a_start_leaves_a_document_that_has_no_text_of_its_bytes_and_what_the_index_holds_of_it() {
    let (its_text, declined) = (saying(ITS_WORDS), declining("no-text-layer"));
    let rig = Rig::start(Setup::default()).await;
    let world = &rig.world;
    rig.happened(&[
        world.put("pdf-1", PDF, A_PDF),
        world.add_text("pdf-1", &its_text),
        world.put("pdf-2", PDF, A_PDF),
        world.add_text("pdf-2", &declined),
        world.put("pdf-3", PDF, A_PDF),
    ])
    .await;
    // Two are given new bytes, of which nobody has added a text, and one of them a tag.
    world.put("pdf-1", OTHER_PDF, A_PDF);
    world.tag("pdf-1", "Treaty");
    world.put("pdf-2", OTHER_PDF, A_PDF);
    let (signals, read) = (rig.signals(), rig.world.held().texts_of.clone());

    // Each is a resource with text all the same, and the points of the first are the resource's: they are
    // restamped.
    assert_eq!(
        reconciled(&rig).await,
        CameTo {
            restamped: 1,
            ..came_to(3, 1)
        }
        .summary()
    );

    let held = rig.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![(
            "pdf-1",
            ResourceStamp {
                entity_types: strings(&["Treaty"]),
                ..stamp_of(PDF, &its_text)
            }
        )])
    );
    assert_eq!(
        held.declined,
        by_name(vec![(
            "pdf-2",
            declined_by(PDF, &declined, "no-text-layer")
        )])
    );
    assert_eq!(rig.signals(), signals);
    assert_eq!(rig.world.held().texts_of, read);
    assert!(rig.world.held().read_of.is_empty());
    rig.close().await;
}

#[tokio::test]
async fn a_document_given_new_bytes_after_a_reconcile_read_is_left_by_it_and_counted_nowhere() {
    let rig = Rig::start(Setup::default()).await;
    // A document with its text that the Smelter missed the making of: its start plans to index it.
    rig.world.put("pdf-1", PDF, A_PDF);
    rig.world.add_text("pdf-1", &saying(ITS_WORDS));

    // It is given bytes that have no text before the planned work's turn comes.
    let summary = planned_then(&rig, async {
        rig.world.put("pdf-1", OTHER_PDF, A_PDF);
    })
    .await;

    assert_eq!(summary, came_to(1, 0).summary());
    assert!(rig.indexed().await.stamps.is_empty());
    assert!(rig.world.held().texts_of.is_empty());
    assert!(rig.signals().is_empty());
    rig.close().await;
}

#[tokio::test]
async fn points_of_a_resource_that_is_archived_or_gone_or_has_no_text_are_taken_out() {
    let rig = Rig::start(Setup::default()).await;
    let world = &rig.world;
    rig.happened(&[
        world.put("res-1", TEXT, MARKDOWN),
        world.put("res-2", TEXT, MARKDOWN),
        world.put("res-3", TEXT, MARKDOWN),
        world.put("res-4", TEXT, MARKDOWN),
        world.annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
    ])
    .await;
    // Where the Smelter did not follow: one was archived, one is gone, and one was given bytes of a type that has no text.
    world.archive("res-1");
    world.forget("res-2");
    world.put("res-3", PNG, "image/png");

    assert_eq!(
        reconciled(&rig).await,
        CameTo {
            resources_purged: 3,
            annotations_purged: 1,
            ..came_to(1, 1)
        }
        .summary()
    );

    let held = rig.indexed().await;
    assert_eq!(held.stamps, by_name(vec![("res-4", stamp(TEXT, &[]))]));
    // The point of an annotation on the archived resource went with it.
    assert!(held.annotations.is_empty());
    rig.close().await;
}

#[tokio::test]
async fn an_annotation_with_no_point_is_indexed_and_a_point_with_no_annotation_is_taken_out() {
    let rig = Rig::start(Setup::default()).await;
    let world = &rig.world;
    rig.happened(&[
        world.put("res-1", TEXT, MARKDOWN),
        world.annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        world.annotate("res-1", "ann-2", Some("the first program"), &[]),
    ])
    .await;
    // Where the Smelter did not follow: one was removed and three were made, of which one quotes text.
    world.unannotate("res-1", "ann-1");
    world.annotate("res-1", "ann-3", Some("wrote"), &[]);
    world.annotate("res-1", "ann-4", Some(" \n\u{85}"), &[]);
    world.annotate("res-1", "ann-5", None, &[]);
    rig.provider.forget_asked();

    assert_eq!(
        reconciled(&rig).await,
        CameTo {
            annotations: 1,
            annotations_purged: 1,
            ..came_to(1, 1)
        }
        .summary()
    );

    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![
            ("ann-2", point("res-1", "the first program", &[], false)),
            ("ann-3", point("res-1", "wrote", &[], false)),
        ])
    );
    assert_eq!(rig.provider.asked(), vec![strings(&["wrote"])]);
    rig.close().await;
}

#[tokio::test]
async fn where_a_start_indexes_a_resource_and_an_annotation_on_it_the_resource_comes_first() {
    let rig = Rig::start(Setup::default()).await;
    rig.world.put("scan-1", PDF, A_PDF);
    rig.world
        .add_text("scan-1", &read_from_pixels("Ada Lovelace wrote it"));
    rig.world
        .annotate("scan-1", "ann-1", Some("Ada Lovelace"), &[]);
    rig.world.annotate("scan-1", "ann-2", Some("wrote it"), &[]);

    assert_eq!(
        reconciled(&rig).await,
        CameTo {
            embedded: 1,
            annotations: 2,
            ..came_to(1, 1)
        }
        .summary()
    );

    // Each annotation's point took the mark of pixels from the resource's points, which were there by then.
    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![
            ("ann-1", point("scan-1", "Ada Lovelace", &[], true)),
            ("ann-2", point("scan-1", "wrote it", &[], true)),
        ])
    );
    // The resource's chunks were embedded first, and then the two quotes, in one request of the provider.
    let asked = rig.provider.asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1], strings(&["Ada Lovelace", "wrote it"]));
    rig.close().await;
}

#[tokio::test]
async fn a_point_that_carries_other_entity_types_than_its_annotations_body_states_has_them_rewritten_and_nothing_is_embedded()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
        rig.world
            .annotate("res-1", "ann-2", Some("the first program"), &["Work"]),
    ])
    .await;
    // One body is given an entity type and the other loses its own, and the Smelter misses both events.
    rig.world.retag("res-1", "ann-1", &["Person"]);
    rig.world.retag("res-1", "ann-2", &[]);
    rig.provider.forget_asked();
    let asked = rig.world.held().annotations_of.len();

    assert_eq!(
        reconciled(&rig).await,
        CameTo {
            annotations_restamped: 2,
            ..came_to(1, 1)
        }
        .summary()
    );

    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![
            ("ann-1", point("res-1", "Ada Lovelace", &["Person"], false)),
            ("ann-2", point("res-1", "the first program", &[], false)),
        ])
    );
    assert!(rig.provider.asked().is_empty());
    // The resource's annotations were asked for to plan, and once more to do the work of both.
    assert_eq!(rig.world.held().annotations_of.len(), asked + 2);
    rig.close().await;
}

#[tokio::test]
async fn planned_work_whose_resource_no_event_arrived_for_is_done_as_planned_and_asks_the_archivist_nothing_more()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    rig.world
        .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]);
    let described = rig.asked("browse:resource-requested").len();

    assert_eq!(
        reconciled(&rig).await,
        CameTo {
            annotations: 1,
            ..came_to(1, 1)
        }
        .summary()
    );

    // Its annotations were asked for once, to plan, and its description not at all.
    assert_eq!(rig.world.held().annotations_of.len(), 1);
    assert_eq!(rig.asked("browse:resource-requested").len(), described);
    rig.close().await;
}

#[tokio::test]
async fn an_annotation_removed_after_a_reconcile_read_is_not_put_back_by_it() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    // Two annotations the Smelter missed the making of: its start plans to index both.
    rig.world
        .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]);
    rig.world
        .annotate("res-1", "ann-2", Some("the first program"), &[]);

    // One is removed, and the event arrives before the planned work's turn comes.
    let summary = planned_then(&rig, async {
        rig.deliver(&[rig.world.unannotate("res-1", "ann-1")]);
    })
    .await;

    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![(
            "ann-2",
            point("res-1", "the first program", &[], false)
        )])
    );
    // Two were planned, and that is what is counted: the one left undone is counted nowhere.
    assert_eq!(summary.annotations_embedded, 2);
    rig.close().await;
}

#[tokio::test]
async fn a_resource_archived_after_a_reconcile_read_is_not_indexed_by_it_and_neither_are_its_annotations()
 {
    let rig = Rig::start(Setup::default()).await;
    // A resource and an annotation on it that the Smelter missed the making of: its start plans to index both.
    rig.world.put("res-1", TEXT, MARKDOWN);
    rig.world
        .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]);

    // It is archived, and the event arrives before the planned work's turn comes.
    let summary = planned_then(&rig, async {
        rig.deliver(&[rig.world.archive("res-1")]);
    })
    .await;

    let held = rig.indexed().await;
    assert!(held.stamps.is_empty());
    assert!(held.annotations.is_empty());
    // The archiving showed the Smelter the resource's record it had missed. By the time its making was taken it was
    // archived, so neither that nor the reconcile read any of its bytes.
    assert!(rig.world.held().read_of.is_empty());
    // The archived resource is none of the four things an indexing comes to.
    assert_eq!(
        (
            summary.resources_embedded,
            summary.resources_unavailable,
            summary.resources_failed
        ),
        (0, 0, 0)
    );
    assert!(summary.resources_skipped.is_empty());
    rig.close().await;
}

#[tokio::test]
async fn points_a_reconcile_planned_to_take_out_are_kept_where_the_catalog_has_their_resource_again()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
    ])
    .await;
    // It is archived, and the Smelter misses the event: its start plans to take out its points and its annotation's.
    rig.world.archive("res-1");
    rig.world.put("res-2", LATER, MARKDOWN);

    // It is unarchived, and the event arrives, and is applied, before the planned work's turn comes.
    let summary = planned_then(&rig, async {
        rig.deliver(&[rig.world.unarchive("res-1")]);
    })
    .await;

    let held = rig.indexed().await;
    assert_eq!(held.stamps["res-1"], stamp(TEXT, &[]));
    assert_eq!(
        held.annotations,
        by_name(vec![("ann-1", point("res-1", "Ada Lovelace", &[], false))])
    );
    // What was planned is what is counted.
    assert_eq!(
        (
            summary.resource_vectors_deleted,
            summary.annotation_vectors_deleted
        ),
        (1, 1)
    );
    rig.close().await;
}

#[tokio::test]
async fn a_point_whose_annotation_the_catalog_does_not_have_is_taken_out_in_its_resources_turn() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", TEXT, MARKDOWN),
        rig.world
            .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
    ])
    .await;
    // The index holds a point on the resource for an annotation the record has never had: one a lost write left
    // behind. A reconcile plans to take it out.
    let stray = AnnotationPayload {
        annotation_id: AnnotationId::new("ann-9").expect("an id"),
        resource_id: id("res-1"),
        motivation: Motivation::Highlighting,
        entity_types: Vec::new(),
        exact_text: "a quote of nothing".to_owned(),
        machine_read: false,
    };
    rig.index
        .upsert_annotation_vector(
            &deterministic_vector("a quote of nothing", DIMENSIONS),
            &stray,
        )
        .await
        .expect("written");
    let let_go = rig.provider.hold();
    // New bytes for the resource, whose indexing is held in the provider's hands when the reconcile begins.
    rig.deliver(&[rig.world.put("res-1", LATER, MARKDOWN)]);
    until(|| rig.provider.asked().len() == 3).await;
    let listed = rig.asked("browse:resources-requested").len();

    let (summary, ()) = tokio::join!(reconciled(&rig), async {
        until(|| rig.asked("browse:resources-requested").len() > listed).await;
        a_while().await;

        // The point is still there: taking it out waits its turn behind the resource's event.
        let held: Vec<_> = rig.indexed().await.annotations.into_keys().collect();
        assert_eq!(held, strings(&["ann-1", "ann-9"]));

        let_go.open();
    });
    rig.settled().await;

    assert_eq!(summary.annotation_vectors_deleted, 1);
    let held: Vec<_> = rig.indexed().await.annotations.into_keys().collect();
    assert_eq!(held, strings(&["ann-1"]));
    rig.close().await;
}

#[tokio::test]
async fn a_start_does_not_read_again_a_resource_it_remembers_declining() {
    let declined = declining("no-text-layer");
    let first = Rig::start(Setup::default()).await;
    first
        .happened(&[
            first.world.put("res-1", BLANK, "text/plain"),
            first.world.put("pdf-1", PDF, A_PDF),
            first.world.add_text("pdf-1", &declined),
        ])
        .await;
    let had = first.indexed().await;
    assert_eq!(
        had.declined,
        by_name(vec![
            ("pdf-1", declined_by(PDF, &declined, "no-text-layer")),
            ("res-1", blank(BLANK)),
        ])
    );
    let kept = first.kept();
    first.close().await;

    let later = Rig::start_with(kept, Setup::default()).await;
    // Each has a type with text, and so is a resource a start would index. Neither is read: each is as it was declined.
    assert_eq!(reconciled(&later).await, came_to(2, 0).summary());

    assert_eq!(later.indexed().await, had);
    assert_eq!(later.world.held().read_of, strings(&["res-1"]));
    assert_eq!(later.world.held().texts_of, strings(&["pdf-1"]));
    assert!(later.signals().is_empty());
    later.close().await;
}

#[tokio::test]
async fn a_start_indexes_a_declined_resource_whose_bytes_changed_and_a_resource_recorded_again_as_another_type()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[
        rig.world.put("res-1", BLANK, "text/plain"),
        rig.world.put("res-2", TEXT, "text/plain"),
    ])
    .await;
    // One is given bytes that have text. The other is recorded again with the bytes it had, as another type.
    // The Smelter misses both.
    rig.world.put("res-1", LATER, MARKDOWN);
    rig.world.put("res-2", TEXT, MARKDOWN);
    rig.provider.forget_asked();

    assert_eq!(
        reconciled(&rig).await,
        CameTo {
            embedded: 2,
            ..came_to(2, 2)
        }
        .summary()
    );

    let held = rig.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![
            ("res-1", stamp(LATER, &[])),
            ("res-2", stamp(TEXT, &[]))
        ])
    );
    assert!(held.declined.is_empty());
    assert_eq!(rig.provider.asked().len(), 2);
    rig.close().await;
}

#[tokio::test]
async fn reconcile_reads_the_index_before_it_reads_the_catalog() {
    let rig = Rig::start(Setup::default()).await;
    rig.world.put("res-1", TEXT, MARKDOWN);
    let transport = rig.transport.clone();
    let catalog_asked: Arc<Mutex<Vec<usize>>> = Arc::default();
    let asking = catalog_asked.clone();
    let listed = rig.asked("browse:resources-requested").len();
    rig.index.when_listed(move || {
        let asked = transport
            .faulty
            .request_log()
            .iter()
            .filter(|entry| entry.channel == "browse:resources-requested")
            .count();
        asking.lock().expect("asked").push(asked - listed);
    });

    reconciled(&rig).await;

    // Its two reads of what the index holds came before it asked for the catalog. What it read of the index
    // after is its count of the resources that have points when it ends.
    assert_eq!(catalog_asked.lock().expect("asked")[..2], [0, 0]);
    assert_eq!(rig.asked("browse:resources-requested").len(), listed + 1);
    rig.close().await;
}

#[tokio::test]
async fn the_work_of_a_reconcile_is_done_at_most_eight_pieces_at_a_time() {
    let rig = Rig::start(Setup::default()).await;
    for number in 1..=12 {
        rig.world.put(
            &format!("res-{number}"),
            format!("The text of resource {number}.").as_bytes(),
            MARKDOWN,
        );
    }
    let let_go = rig.provider.hold();

    let (summary, ()) = tokio::join!(reconciled(&rig), async {
        until(|| rig.provider.asked().len() >= 8).await;
        a_while().await;

        // Eight are in the provider's hands, and the bytes of no ninth have been read.
        assert_eq!(rig.provider.asked().len(), 8);
        assert_eq!(rig.world.held().read_of.len(), 8);

        let_go.open();
    });

    assert_eq!(
        summary,
        CameTo {
            embedded: 12,
            ..came_to(12, 12)
        }
        .summary()
    );
    assert_eq!(rig.world.held().read_of.len(), 12);
    rig.close().await;
}

#[tokio::test]
async fn a_reconcile_reports_what_the_resources_it_set_out_to_index_came_to() {
    let rig = Rig::start(Setup::default()).await;
    let world = &rig.world;
    world.put("res-indexed", TEXT, MARKDOWN);
    world.put("res-empty", BLANK, "text/plain");
    world.put("res-corrupt", PDF, A_PDF);
    world.add_text("res-corrupt", &declining("corrupt"));
    world.put("res-unread", LATER, MARKDOWN);
    world.held().unread.insert("res-unread".to_owned());
    world.put("res-failed", NEWER, MARKDOWN);
    rig.index.refuse("res-failed");
    // A resource whose type has no text is none it sets out to index.
    world.put("img-1", PNG, "image/png");

    let summary = reconciled(&rig).await;

    assert_eq!(
        summary,
        CameTo {
            embedded: 1,
            skipped: BTreeMap::from([("empty".to_owned(), 1), ("corrupt".to_owned(), 1)]),
            unavailable: 1,
            failed: 1,
            ..came_to(5, 1)
        }
        .summary()
    );
    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-indexed", stamp(TEXT, &[]))])
    );
    // A decision is signalled, of a resource a start set out to index as of one an event named. The two that
    // were not decided, the one unread and the one that failed, are not signalled.
    let signalled: BTreeSet<_> = rig.signals().into_iter().collect();
    assert_eq!(
        signalled,
        BTreeSet::from([
            indexed("res-indexed", TEXT),
            skipped("res-empty", BLANK, "empty"),
            skipped("res-corrupt", PDF, "corrupt"),
        ])
    );
    assert_eq!(rig.signals().len(), 3);
    rig.close().await;
}

#[tokio::test]
async fn a_reconcile_that_fails_says_so_and_the_smelter_goes_on_following() {
    let rig = Rig::start(Setup::default()).await;
    rig.world.put("res-1", TEXT, MARKDOWN);
    rig.failing
        .lock()
        .expect("failing")
        .insert("browse:resources-requested".to_owned());

    let failure = rig
        .smelter
        .reconcile()
        .await
        .expect_err("the catalog is not answered");
    assert!(
        failure
            .to_string()
            .contains("could not answer browse:resources-requested"),
        "{failure}"
    );

    let state = rig.smelter.reconcile_state();
    assert_eq!(state.phase, SmelterHealthReconcilePhase::Failed);
    assert_eq!(state.summary, None);
    let error = state.error.expect("the reconcile's failure is stated");
    assert!(
        error.contains("could not answer browse:resources-requested"),
        "{error}"
    );

    rig.happened(&[rig.world.put("res-2", LATER, MARKDOWN)])
        .await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-2", stamp(LATER, &[]))])
    );
    assert_eq!(rig.smelter.events_processed(), 1);
    rig.close().await;
}

#[tokio::test]
async fn reconcile_asks_for_the_catalog_again_while_the_archivist_is_not_there() {
    let rig = Rig::start(Setup::default()).await;
    rig.world.put("res-1", TEXT, MARKDOWN);
    rig.unanswered
        .lock()
        .expect("unanswered")
        .insert("browse:resources-requested".to_owned());
    let listed = rig.asked("browse:resources-requested").len();

    let (summary, ()) = tokio::join!(reconciled(&rig), async {
        until(|| rig.asked("browse:resources-requested").len() == listed + 1).await;
        a_while().await;

        assert_eq!(
            rig.smelter.reconcile_state(),
            SmelterHealthReconcile::new(SmelterHealthReconcilePhase::Running)
        );

        // The Archivist is there now: the catalog is asked for again after a wait.
        rig.unanswered.lock().expect("unanswered").clear();
    });

    assert_eq!(
        summary,
        CameTo {
            embedded: 1,
            ..came_to(1, 1)
        }
        .summary()
    );
    assert_eq!(rig.asked("browse:resources-requested").len(), listed + 2);
    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &[]))])
    );
    rig.close().await;
}

// ── Health ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn events_processed_counts_the_events_applied_since_this_start() {
    let first = Rig::start(Setup::default()).await;
    assert_eq!(first.smelter.events_processed(), 0);

    first
        .happened(&[
            first.world.put("res-1", TEXT, MARKDOWN),
            first.world.tag("res-1", "Person"),
            first
                .world
                .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]),
            first.world.put("res-2", LATER, MARKDOWN),
        ])
        .await;

    assert_eq!(first.smelter.events_processed(), 4);
    let kept = first.kept();
    first.close().await;

    let later = Rig::start_with(kept, Setup::default()).await;
    assert_eq!(later.smelter.events_processed(), 0);

    later
        .happened(&[later.world.untag("res-1", "Person")])
        .await;

    assert_eq!(later.smelter.events_processed(), 1);
    later.close().await;
}

#[tokio::test]
async fn an_event_whose_payload_is_not_its_events_is_refused_taken_as_nothing_and_its_resource_goes_on()
 {
    type Change = fn(&World) -> Value;
    let given_a_display: Change = |world| display_added(&world.put("res-1", LATER, MARKDOWN));
    // Whole but for its `rel`, which is none a representation has.
    let of_no_role =
        json!({"representation": {"rel": "original", "mediaType": MARKDOWN, "checksum": "ab12"}});
    let read_by_its_payload: [(Change, Value); 5] = [
        (given_a_display, json!({})),
        (given_a_display, of_no_role),
        (
            |world| world.annotate("res-1", "ann-2", Some("Charles Babbage"), &[]),
            json!({}),
        ),
        (
            |world| world.retag("res-1", "ann-1", &["Mathematician"]),
            json!({}),
        ),
        (|world| world.unannotate("res-1", "ann-1"), json!({})),
    ];
    for (change, payload) in read_by_its_payload {
        let rig = Rig::start(Setup::default()).await;
        rig.happened(&[
            rig.world.put("res-1", TEXT, MARKDOWN),
            rig.world
                .annotate("res-1", "ann-1", Some("Ada Lovelace"), &["Person"]),
        ])
        .await;
        let mut held = rig.indexed().await;
        rig.provider.forget_asked();

        // The change was made, so an index that took anything from its event would show it.
        let mut refused = change(&rig.world);
        refused["payload"] = payload;
        rig.happened(&[refused.clone(), rig.world.tag("res-1", "Person")])
            .await;

        let following = rig.smelter.following();
        assert_eq!((following.refused, following.stopped), (1, 0), "{refused}");
        assert_eq!(rig.smelter.events_processed(), 3, "{refused}");
        held.stamps = by_name(vec![("res-1", stamp(TEXT, &["Person"]))]);
        assert_eq!(rig.indexed().await, held, "{refused}");
        assert!(rig.provider.asked().is_empty(), "{refused}");
        assert_eq!(rig.signals(), vec![indexed("res-1", TEXT)], "{refused}");
        assert_eq!(rig.world.held().read_of, strings(&["res-1"]), "{refused}");
        assert!(rig.world.held().annotations_of.is_empty(), "{refused}");
        rig.close().await;
    }
}

#[tokio::test]
async fn a_refused_mark_added_takes_nothing_from_those_it_has_one_turn_with() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    rig.provider.forget_asked();
    let before = rig
        .world
        .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]);
    let mut refused = rig
        .world
        .annotate("res-1", "ann-2", Some("Charles Babbage"), &[]);
    refused["payload"] = json!({});
    let after = rig
        .world
        .annotate("res-1", "ann-3", Some("the first program"), &[]);

    rig.happened(&[before, refused, after]).await;

    assert_eq!(
        rig.indexed().await.annotations,
        by_name(vec![
            ("ann-1", point("res-1", "Ada Lovelace", &[], false)),
            ("ann-3", point("res-1", "the first program", &[], false)),
        ])
    );
    // One request: they had one turn.
    assert_eq!(
        rig.provider.asked(),
        vec![strings(&["Ada Lovelace", "the first program"])]
    );
    let following = rig.smelter.following();
    assert_eq!((following.refused, following.stopped), (1, 0));
    assert_eq!(rig.smelter.events_processed(), 3);
    rig.close().await;
}

#[tokio::test]
async fn a_frame_on_a_channel_of_the_record_that_carries_no_recorded_event_is_passed_by() {
    let rig = Rig::start(Setup::default()).await;
    rig.transport.faulty.deliver(Frame {
        bus_frame: BusFrame::new(
            "yield:created",
            Map::from_iter([("type".to_owned(), json!("yield:created"))]),
        ),
        trace: None,
        stream_id: None,
    });
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &[]))])
    );
    assert_eq!(rig.smelter.events_processed(), 1);
    rig.close().await;
}

/// Have the rig's stream be each of `states` in turn, giving the Smelter a
/// while to see each.
async fn becomes(rig: &Rig, states: &[ConnectionState]) {
    for state in states {
        rig.transport.faulty.set_state(*state);
        a_while().await;
    }
}

#[tokio::test]
async fn each_drop_of_its_stream_is_counted() {
    use ConnectionState::{Connecting, Degraded, Open, Reconnecting, Unauthenticated};
    let rig = Rig::start(Setup::default()).await;
    a_while().await;
    assert_eq!(rig.smelter.following().stream_drops, 0);

    // It drops, is down for long enough to be called degraded, and opens again: one drop, counted when it dropped.
    becomes(&rig, &[Reconnecting]).await;
    assert_eq!(rig.smelter.following().stream_drops, 1);
    becomes(&rig, &[Degraded, Connecting, Open]).await;
    assert_eq!(rig.smelter.following().stream_drops, 1);

    // One that drops and opens again before the Smelter has looked is a drop too: open, and open again.
    rig.transport.faulty.set_state(Reconnecting);
    rig.transport.faulty.set_state(Connecting);
    rig.transport.faulty.set_state(Open);
    a_while().await;
    assert_eq!(rig.smelter.following().stream_drops, 2);

    // A token that is refused ends the stream as a drop does.
    becomes(&rig, &[Reconnecting, Unauthenticated]).await;
    assert_eq!(rig.smelter.following().stream_drops, 3);
    rig.settled().await;
    rig.close().await;
}

#[tokio::test]
async fn a_stream_that_is_closed_has_not_dropped() {
    let rig = Rig::start(Setup::default()).await;
    a_while().await;
    becomes(&rig, &[ConnectionState::Closed]).await;

    assert_eq!(rig.smelter.following().stream_drops, 0);
    rig.close().await;
}

#[tokio::test]
async fn what_is_recorded_while_its_stream_is_down_is_taken_by_the_sweep_when_it_opens_again() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    let listed = rig.world.held().listings;

    // The stream drops, and what is recorded meanwhile is never delivered. Nothing is swept while it is down.
    becomes(&rig, &[ConnectionState::Reconnecting]).await;
    rig.world.tag("res-1", "Person");
    rig.world.put("res-2", LATER, MARKDOWN);
    a_while().await;
    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &[]))])
    );
    assert_eq!(rig.world.held().listings, listed);

    // It opens again, and a sweep takes what was recorded while it was down: an event missed of a resource it
    // follows, and a resource that is new to it.
    rig.transport.faulty.set_state(ConnectionState::Connecting);
    rig.transport.faulty.set_state(ConnectionState::Open);
    until(|| rig.world.held().listings > listed).await;
    rig.settled().await;

    assert_eq!(rig.world.held().listings, listed + 1);
    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![
            ("res-1", stamp(TEXT, &["Person"])),
            ("res-2", stamp(LATER, &[]))
        ])
    );
    assert_eq!(rig.smelter.events_processed(), 3);
    // A sweep takes what was missed: no reconcile is asked to find it.
    assert!(rig.asked("browse:resources-requested").is_empty());
    assert_eq!(rig.smelter.following().sweep, FollowerFollowingSweep::Done);
    rig.close().await;
}

#[tokio::test]
async fn drops_while_a_sweep_is_under_way_make_one_more_after_it() {
    use ConnectionState::{Connecting, Open, Reconnecting};
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    becomes(&rig, &[Reconnecting]).await;
    rig.world.put("res-1", LATER, MARKDOWN);
    let let_go = rig.provider.hold();
    let listed = rig.world.held().listings;

    // The sweep at the reopening takes the new bytes, and is held in the provider's hands.
    rig.transport.faulty.set_state(Connecting);
    rig.transport.faulty.set_state(Open);
    until(|| rig.provider.asked().len() == 2).await;
    for _ in 0..3 {
        rig.transport.faulty.set_state(Reconnecting);
        rig.transport.faulty.set_state(Connecting);
        rig.transport.faulty.set_state(Open);
        a_while().await;
    }
    assert_eq!(
        rig.smelter.following().sweep,
        FollowerFollowingSweep::Running
    );
    assert_eq!(rig.world.held().listings, listed + 1);

    let_go.open();
    until(|| rig.world.held().listings == listed + 2).await;
    rig.settled().await;

    // Three drops while it ran, and one more sweep after it.
    assert_eq!(rig.world.held().listings, listed + 2);
    assert_eq!(rig.smelter.following().stream_drops, 4);
    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(LATER, &[]))])
    );
    rig.close().await;
}

/// The reconcile of `rig`'s Smelter as its health reply carries it, written
/// inside the reply as the reply is written.
fn reported(rig: &Rig) -> Value {
    let kb = KbDid::new("did:web:example.org:kb").expect("a knowledge base's DID");
    let index: SmelterHealthIndex = serde_json::from_value(json!({
        "stamp": {"embedding": {"type": "ollama", "model": "an-embedder"}, "chunking": {"chunkSize": 512, "overlap": 64}},
        "madeAnew": true,
    }))
    .expect("an index as a health reply states it");
    let mut health =
        serde_json::to_value(rig.smelter.health(kb, index)()).expect("a health reply is written");
    health["reconcile"].take()
}

#[tokio::test]
async fn a_start_whose_reconcile_fails_is_said_and_begun_again() {
    let world = Arc::new(World::default());
    world.put("res-1", TEXT, MARKDOWN);
    let rig = Rig::start_on(
        world,
        Setup {
            failing: BTreeSet::from(["browse:resources-requested".to_owned()]),
            ..Setup::default()
        },
    )
    .await;
    until(|| rig.smelter.following().sweep == FollowerFollowingSweep::Due).await;
    let failed = reported(&rig);
    let Value::Object(failed) = failed else {
        panic!("the reconcile is reported as an object, not {failed}");
    };
    let mut members: Vec<String> = failed.keys().cloned().collect();
    members.sort();
    assert_eq!(members, strings(&["error", "phase"]));
    assert_eq!(failed["phase"], json!("failed"));

    // The Archivist answers again. The start is begun again after a wait, and is a reconcile again.
    rig.failing.lock().expect("failing").clear();
    within(rig.smelter.swept()).await;
    rig.settled().await;

    assert_eq!(
        rig.smelter.reconcile_state().phase,
        SmelterHealthReconcilePhase::Done
    );
    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &[]))])
    );
    assert_eq!(rig.smelter.following().sweep, FollowerFollowingSweep::Done);
    rig.close().await;
}

#[tokio::test]
async fn reconcile_state_says_how_far_the_reconcile_of_this_start_has_got() {
    let rig = Rig::start(Setup::default()).await;
    rig.world.put("res-1", TEXT, MARKDOWN);
    assert_eq!(
        rig.smelter.reconcile_state(),
        SmelterHealthReconcile::new(SmelterHealthReconcilePhase::Pending)
    );
    assert_eq!(reported(&rig), json!({"phase": "pending"}));

    let let_go = rig.provider.hold();
    let (summary, ()) = tokio::join!(reconciled(&rig), async {
        until(|| rig.provider.asked().len() == 1).await;

        assert_eq!(
            rig.smelter.reconcile_state(),
            SmelterHealthReconcile::new(SmelterHealthReconcilePhase::Running)
        );
        assert_eq!(reported(&rig), json!({"phase": "running"}));

        let_go.open();
    });

    assert_eq!(
        summary,
        CameTo {
            embedded: 1,
            ..came_to(1, 1)
        }
        .summary()
    );
    assert_eq!(
        rig.smelter.reconcile_state(),
        SmelterHealthReconcile {
            phase: SmelterHealthReconcilePhase::Done,
            summary: Some(summary.clone()),
            error: None,
        }
    );
    assert_eq!(
        reported(&rig),
        json!({"phase": "done", "summary": serde_json::to_value(&summary).expect("a summary is written")})
    );
    rig.close().await;
}

#[tokio::test]
async fn the_work_of_reconcile_is_not_counted_among_the_events_processed() {
    let world = Arc::new(World::default());
    world.put("res-1", TEXT, MARKDOWN);
    world.annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]);
    let rig = Rig::start_on(world, Setup::default()).await;
    // Its start is a reconcile: no cursor names a resource of the record.
    rig.started().await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &[]))])
    );
    assert_eq!(rig.smelter.events_processed(), 0);

    rig.happened(&[rig.world.tag("res-1", "Person")]).await;

    assert_eq!(rig.smelter.events_processed(), 1);
    rig.close().await;
}

// ── Following the record ───────────────────────────────────────────────

#[tokio::test]
async fn an_event_delivered_after_a_gap_has_what_the_stream_missed_read_from_the_record_and_taken_first_in_order()
 {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    // Two events its stream misses.
    rig.world.tag("res-1", "Person");
    rig.world
        .annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]);

    rig.happened(&[rig.world.put("res-1", LATER, MARKDOWN)])
        .await;

    let held = rig.indexed().await;
    assert_eq!(
        held.stamps,
        by_name(vec![("res-1", stamp(LATER, &["Person"]))])
    );
    assert_eq!(
        held.annotations,
        by_name(vec![("ann-1", point("res-1", "Ada Lovelace", &[], false))])
    );
    // Every event of the record, once, in its order: no reconcile was asked to find them.
    assert_eq!(rig.smelter.events_processed(), 4);
    assert!(rig.asked("browse:resources-requested").is_empty());
    rig.close().await;
}

#[tokio::test]
async fn an_event_of_a_kind_it_does_nothing_with_is_taken_as_nothing() {
    let rig = Rig::start(Setup::default()).await;
    rig.happened(&[rig.world.put("res-1", TEXT, MARKDOWN)])
        .await;
    let moved = rig.world.recorded("yield:moved", "res-1");

    rig.happened(&[moved, rig.world.tag("res-1", "Person")])
        .await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &["Person"]))])
    );
    assert_eq!(rig.smelter.events_processed(), 2);
    assert_eq!(rig.smelter.following().refused, 0);
    // Missed, it is a gap all the same, read from the record and taken as nothing.
    rig.world.recorded("yield:moved", "res-1");
    rig.happened(&[rig.world.untag("res-1", "Person")]).await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &[]))])
    );
    assert_eq!(rig.smelter.events_processed(), 3);
    rig.close().await;
}

#[tokio::test]
async fn a_smelter_started_again_with_its_cursors_takes_what_was_recorded_since_and_plans_nothing()
{
    let first = Rig::start(Setup::default()).await;
    first
        .happened(&[
            first.world.put("res-1", TEXT, MARKDOWN),
            first.world.put("res-2", LATER, MARKDOWN),
        ])
        .await;
    let kept = first.kept();
    first.close().await;

    // Recorded while no Smelter ran, of a resource its cursors name.
    kept.world.tag("res-1", "Person");
    kept.world.put("res-2", NEWER, MARKDOWN);

    let later = Rig::start_with(kept, Setup::default()).await;
    later.started().await;

    assert_eq!(
        later.indexed().await.stamps,
        by_name(vec![
            ("res-1", stamp(TEXT, &["Person"])),
            ("res-2", stamp(NEWER, &[]))
        ])
    );
    assert_eq!(later.smelter.events_processed(), 2);
    // Each was taken: no resource was without a cursor, and there was nothing to reconcile.
    assert_eq!(
        later.smelter.reconcile_state(),
        SmelterHealthReconcile::new(SmelterHealthReconcilePhase::Pending)
    );
    assert!(later.asked("browse:resources-requested").is_empty());
    later.close().await;
}

#[tokio::test]
async fn a_smelter_stopped_while_its_start_reconciles_and_started_again_with_its_cursors_reconciles()
 {
    let world = Arc::new(World::default());
    world.put("res-1", TEXT, MARKDOWN);
    let setup = Setup::default();
    let _never_opened = setup.provider.hold();
    let first = Rig::start_on(world, setup).await;
    until(|| first.provider.asked().len() == 1).await;
    let kept = first.kept();
    first.close().await;
    assert_eq!(held_by(&kept.index.memory).await.stamps, BTreeMap::new());

    let later = Rig::start_with(kept, Setup::default()).await;
    later.started().await;

    assert_eq!(
        later.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &[]))])
    );
    assert_eq!(
        later.smelter.reconcile_state().summary,
        Some(
            CameTo {
                embedded: 1,
                ..came_to(1, 1)
            }
            .summary()
        )
    );
    later.close().await;
}

#[tokio::test]
async fn a_start_with_no_cursor_is_a_reconcile_and_then_follows_from_the_last_event_the_record_held()
 {
    let world = Arc::new(World::default());
    world.put("res-1", TEXT, MARKDOWN);
    world.annotate("res-1", "ann-1", Some("Ada Lovelace"), &[]);
    let rig = Rig::start_on(world, Setup::default()).await;
    rig.started().await;

    let came = CameTo {
        embedded: 1,
        annotations: 1,
        ..came_to(1, 1)
    };
    assert_eq!(rig.smelter.reconcile_state().summary, Some(came.summary()));
    // What the record held was mended by the reconcile, and none of its events was taken.
    assert_eq!(rig.smelter.events_processed(), 0);
    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &[]))])
    );

    // What is recorded from then on is taken.
    rig.happened(&[rig.world.tag("res-1", "Person")]).await;

    assert_eq!(
        rig.indexed().await.stamps,
        by_name(vec![("res-1", stamp(TEXT, &["Person"]))])
    );
    assert_eq!(rig.smelter.events_processed(), 1);
    assert_eq!(rig.asked("browse:resources-requested").len(), 1);
    rig.close().await;
}

// ── Its stream ─────────────────────────────────────────────────────────

#[test]
fn its_stream_names_every_event_of_the_record_and_the_replies_of_what_it_asks() {
    // Every event of the record, as every follower of it receives them: a gap in a resource's sequence numbers is then
    // always an event it missed, and never one of a kind it does nothing with.
    let mut named: Vec<&str> = xynolog::channels::PERSISTED_EVENT_TYPES.to_vec();
    named.extend([
        "browse:resources-result",
        "browse:resources-failed",
        "browse:resource-result",
        "browse:resource-failed",
    ]);
    let channels = xynolog_smelter_follow::smelter::channels();
    assert_eq!(channels, named);
    assert_eq!(
        channels
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        channels.len()
    );
}
