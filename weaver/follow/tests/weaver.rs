//! The Weaver through a rig, rule by rule of protocol/contract/WEAVER.md: how
//! it follows the record, and its two repairs.
//!
//! What each event does to the graph is the fold table's to hold
//! (`tests/fold_cases.rs`), how a follower of the record takes each log is
//! the follower's table's (`packages/rust/service`), and what a Weaver
//! process does behind a real gateway, a real Archivist and a real database
//! is the conformance suite's (protocol/conformance/ocaml/weaver). Here is
//! what none of them reaches: the fold taken as a follower's projection, a
//! store that fails, a record that was rewound, a view the record cannot
//! account for, and what is kept across a restart.
//!
//! A case holds what was done and not what was logged, which is
//! `tests/messages.rs`'s.

mod rig;

use std::collections::BTreeMap;
use std::time::Duration;

use rig::{
    CATALOG, CONVERSATIONS, Lasting, RECORDED, Rig, Writes, a_while, added, added_by_nobody,
    annotation_id, annotations_on, archived, at, body_updated, conversation_id, conversation_in,
    conversation_named, created, event, id, link, log_of_conversation, log_of_resource, removed,
    resources_of, run_started, summary, tag, tagged, turn_added, turn_id, until, within,
};
use serde_json::{Value, json};
use xynolog::channels::PERSISTED_EVENT_TYPES;
use xynolog::resources::resource_entity_types;
use xynolog::transport::STREAM_BACKLOG;
use xynolog::types::{
    Annotation, FollowerFollowingSweep, FrameRefusal, FrameRefusalReason,
    WeaverHealthReconcilePhase, WeaverHealthReconcileSummary,
};
use xynolog_core::streams::StreamName;
use xynolog_graph::store::{AddedTurn, GraphDatabase, GraphTurn, ResourceChange};
use xynolog_service::follower::Cursors;
use xynolog_weaver_follow::weaver::channels;

/// The place in the log of each resource.
fn places<const N: usize>(stated: [(&str, u64); N]) -> BTreeMap<StreamName, u64> {
    BTreeMap::from(stated.map(|(resource, place)| (log_of_resource(resource), place)))
}

/// How far each resource's log was signalled, in order.
fn marks<const N: usize>(stated: [(&str, &[u64]); N]) -> BTreeMap<String, Vec<u64>> {
    BTreeMap::from(stated.map(|(log, marks)| (log.to_owned(), marks.to_vec())))
}

/// The refusal a transport delivers in place of a frame it cannot read.
fn refused(channel: &str, member: &str, correlation_id: Option<&str>) -> FrameRefusal {
    FrameRefusal {
        channel: channel.to_owned(),
        member: member.to_owned(),
        reason: FrameRefusalReason::Malformed,
        payload: None,
        scope: None,
        correlation_id: correlation_id.map(str::to_owned),
    }
}

async fn entity_types(rig: &Rig, resource: &str) -> Vec<String> {
    let held = rig.resource(resource).await.expect("the graph holds it");
    resource_entity_types(&held).to_vec()
}

async fn is_archived(rig: &Rig, resource: &str) -> bool {
    let held = rig.resource(resource).await.expect("the graph holds it");
    held.archived == Some(true)
}

// ── Order ──────────────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn an_event_delivered_again_after_later_ones_does_not_undo_them() {
    let rig = Rig::start().await;
    let first = created("res-1", &[]);
    rig.happened(&[
        first.clone(),
        tagged("res-1", 2, "Place"),
        archived("res-1", 3),
    ])
    .await;
    rig.deliver(&[first]);
    rig.settled().await;

    assert_eq!(entity_types(&rig, "res-1").await, ["Place"]);
    assert!(is_archived(&rig, "res-1").await);
    // How far the log was taken was signalled up to its last event, and not again for the one delivered again.
    assert_eq!(rig.signalled()["res-1"].last(), Some(&3));
    assert!(rig.signalled()["res-1"].is_sorted_by(|one, next| one < next));
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_run_of_events_is_signalled_once_for_the_last_of_them() {
    let lasting = Lasting::new();
    let log = [
        created("res-1", &[]),
        tagged("res-1", 2, "Place"),
        archived("res-1", 3),
    ];
    lasting.world.recorded(&log).await;
    let rig = Rig::start_on(lasting).await;

    assert_eq!(rig.signalled(), marks([("res-1", &[3])]));
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_removal_delivered_after_the_making_it_removes_is_applied_after_it() {
    // The two are on two channels. Read a channel at a time they could be handed on in either order, and the making
    // would be passed by as one delivered again.
    let rig = Rig::start().await;
    rig.happened(&[
        created("res-1", &[]),
        added("res-1", 2, "ann-1", &[]),
        added("res-1", 3, "ann-2", &[]),
        removed("res-1", 4, "ann-1"),
    ])
    .await;

    assert_eq!(rig.annotations("res-1").await, ["ann-2"]);
    assert_eq!(rig.applied(), places([("res-1", 4)]));
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_frame_on_a_channel_of_the_record_that_carries_no_recorded_event_is_passed_by() {
    let rig = Rig::start().await;
    rig.carry("mark:added", json!({"not": "an event"}), None);
    rig.transport
        .deliver_refusal(refused("mark:added", "payload", None));
    rig.happened(&[created("res-1", &[])]).await;

    assert_eq!(rig.applied(), places([("res-1", 1)]));
    assert_eq!(rig.signalled(), marks([("res-1", &[1])]));
    // No event was refused: there was none.
    assert_eq!(rig.health().following.refused, 0);
    assert_eq!(rig.health().following.stopped, 0);
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn an_event_the_fold_has_no_use_for_is_taken_as_nothing_and_moves_the_cursor() {
    let lasting = Lasting::new();
    // A resource's log holds events that are the views' alone.
    let log = [
        created("res-1", &[]),
        event("yield:updated", "res-1", 2, json!({"name": "Renamed"})),
        tagged("res-1", 3, "Place"),
    ];
    lasting.world.recorded(&log).await;
    let rig = Rig::start_on(lasting).await;

    assert_eq!(rig.applied(), places([("res-1", 3)]));
    assert_eq!(rig.health().following.refused, 0);
    rig.same_as_the_views().await;
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn the_knowledge_base_s_own_log_is_not_followed() {
    let of_no_resource = |sequence: u64| {
        let payload = json!({"entityType": "Place"});
        let mut event = event("frame:entity-type-added", "none", sequence, payload);
        event
            .as_object_mut()
            .expect("an event")
            .remove("resourceId");
        event
    };
    let lasting = Lasting::new();
    let recorded = [of_no_resource(1), created("res-1", &[])];
    lasting.world.recorded(&recorded).await;
    let rig = Rig::start_on(lasting).await;
    rig.happened(&[of_no_resource(2)]).await;

    assert_eq!(rig.applied(), places([("res-1", 1)]));
    assert_eq!(rig.signalled(), marks([("res-1", &[1])]));
    rig.stop().await;
}

#[test]
fn its_stream_names_every_event_of_the_record_the_rebuild_and_the_replies_to_the_two_lists() {
    let mut named = channels();
    named.sort_unstable();
    let mut stated = PERSISTED_EVENT_TYPES.to_vec();
    stated.extend([
        "weave:rebuild",
        "browse:resources-result",
        "browse:resources-failed",
        "browse:conversations-result",
        "browse:conversations-failed",
    ]);
    stated.sort_unstable();
    assert_eq!(named, stated);
}

// ── A stream that drops ────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn what_is_recorded_while_the_stream_is_down_is_taken_by_the_sweep_when_it_opens_again() {
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[])]).await;

    // The stream drops, and what is recorded meanwhile is never delivered.
    rig.dropped().await;
    let unseen = [archived("res-1", 2), tagged("res-1", 3, "Place")];
    rig.world.recorded(&unseen).await;
    rig.settled().await;
    assert_eq!(rig.applied(), places([("res-1", 1)]));

    rig.reopened().await;

    assert_eq!(rig.applied(), places([("res-1", 3)]));
    rig.same_as_the_views().await;
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn an_event_delivered_as_the_stream_opens_again_is_taken_after_what_was_recorded_unseen_before_it()
 {
    // The race: an event delivered live before the sweep reaches its resource, with two before it recorded while the
    // stream was down. A Weaver that moved its cursor to the delivered event would pass the two by for good.
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[]), tagged("res-1", 2, "Person")])
        .await;
    rig.dropped().await;
    let later = added("res-1", 5, "ann-1", &[tag("Place")]);
    let unseen = [
        archived("res-1", 3),
        tagged("res-1", 4, "Place"),
        later.clone(),
    ];
    rig.world.recorded(&unseen).await;

    rig.reopens();
    rig.deliver(&[later]);
    rig.settled().await;

    assert_eq!(rig.applied(), places([("res-1", 5)]));
    rig.same_as_the_views().await;
    assert!(is_archived(&rig, "res-1").await);
    assert_eq!(entity_types(&rig, "res-1").await, ["Person", "Place"]);
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn each_opening_after_a_drop_sweeps_and_nothing_is_taken_twice() {
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[])]).await;
    for (sequence, entity_type) in [(2, "Person"), (3, "Place")] {
        rig.dropped().await;
        let unseen = [tagged("res-1", sequence, entity_type)];
        rig.world.recorded(&unseen).await;
        rig.reopened().await;
    }

    assert_eq!(rig.applied(), places([("res-1", 3)]));
    assert_eq!(rig.signalled(), marks([("res-1", &[1, 2, 3])]));
    assert_eq!(rig.health().following.stream_drops, 2);
    rig.same_as_the_views().await;
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn frames_a_weaver_fell_behind_and_lost_are_taken_by_a_sweep_though_no_stream_dropped() {
    let rig = Rig::start().await;
    let first = created("res-1", &[]);
    rig.happened(std::slice::from_ref(&first)).await;

    // The one event that is new is delivered first, and let go of for the many that follow it, before the Weaver has
    // had a turn. Nothing delivered after it shows that it was missed.
    let lost = archived("res-1", 2);
    rig.world.recorded(std::slice::from_ref(&lost)).await;
    rig.deliver(&[lost]);
    rig.deliver(&vec![first; STREAM_BACKLOG * 2]);
    rig.settled().await;

    assert_eq!(rig.applied(), places([("res-1", 2)]));
    assert!(is_archived(&rig, "res-1").await);
    assert_eq!(rig.health().following.stream_drops, 0);
    rig.stop().await;
}

// ── A taking that fails ────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_store_that_fails_stops_the_resource_s_log_where_it_is_and_the_next_sweep_takes_it_on() {
    let rig = Rig::start().await;
    rig.graph.fail(Writes::Archiving);
    rig.happened(&[
        created("res-1", &[]),
        archived("res-1", 2),
        tagged("res-1", 3, "Place"),
    ])
    .await;

    // The log stops at the event that failed: the one after it waits, and no cursor passes it.
    assert_eq!(rig.applied(), places([("res-1", 1)]));
    assert_eq!(rig.health().following.stopped, 1);
    assert_eq!(rig.signalled(), marks([("res-1", &[1])]));
    assert!(!is_archived(&rig, "res-1").await);
    assert!(entity_types(&rig, "res-1").await.is_empty());

    rig.graph.recover();
    rig.dropped().await;
    rig.reopened().await;

    assert_eq!(rig.applied(), places([("res-1", 3)]));
    assert_eq!(rig.health().following.stopped, 0);
    assert_eq!(rig.signalled(), marks([("res-1", &[1, 3])]));
    rig.same_as_the_views().await;
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_stopped_log_holds_no_other_resource_s() {
    let lasting = Lasting::new();
    let recorded = [
        created("res-1", &[]),
        archived("res-1", 2),
        created("res-2", &[]),
        tagged("res-2", 2, "Place"),
    ];
    lasting.world.recorded(&recorded).await;
    lasting.graph.fail(Writes::Archiving);
    let rig = Rig::start_on(lasting).await;

    assert_eq!(rig.applied(), places([("res-1", 1), ("res-2", 2)]));
    assert_eq!(rig.health().following.stopped, 1);
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn an_event_whose_payload_is_not_its_type_s_stops_its_log_and_is_not_counted_as_refused() {
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[])]).await;
    let unread = event("mark:entity-tag-added", "res-1", 2, json!({}));
    rig.world.recorded_alone(&unread);
    rig.deliver(&[unread]);
    rig.settled().await;

    assert_eq!(rig.applied(), places([("res-1", 1)]));
    assert_eq!(rig.health().following.stopped, 1);
    assert_eq!(rig.health().following.refused, 0);
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn an_event_the_graph_cannot_take_as_recorded_is_taken_as_nothing_and_counted() {
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[])]).await;
    // The record holds an annotation with no creator, found there when the event after it shows the gap.
    let nobodys = [added_by_nobody("res-1", 2, "ann-nobodys")];
    rig.world.recorded(&nobodys).await;
    rig.happened(&[tagged("res-1", 3, "Place")]).await;

    assert_eq!(rig.applied(), places([("res-1", 3)]));
    assert_eq!(rig.health().following.refused, 1);
    assert_eq!(rig.health().following.stopped, 0);
    assert!(rig.annotations("res-1").await.is_empty());
    // The event beside it was applied.
    assert_eq!(entity_types(&rig, "res-1").await, ["Place"]);
    rig.stop().await;
}

// ── A start ────────────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_start_with_nothing_kept_takes_the_whole_record_and_keeps_its_cursors() {
    let lasting = Lasting::new();
    let recorded = [
        created("res-1", &[]),
        added("res-1", 2, "ann-1", &[tag("Person"), link("res-2")]),
        created("res-2", &[]),
        archived("res-2", 2),
    ];
    lasting.world.recorded(&recorded).await;
    let rig = Rig::start_on(lasting).await;

    rig.same_as_the_views().await;
    assert_eq!(rig.signalled(), marks([("res-1", &[2]), ("res-2", &[2])]));
    assert_eq!(rig.applied(), places([("res-1", 2), ("res-2", 2)]));
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_first_start_still_taking_a_log_keeps_no_cursor_for_it() {
    let lasting = Lasting::new();
    let recorded = [
        created("res-1", &[]),
        archived("res-1", 2),
        created("res-2", &[]),
    ];
    lasting.world.recorded(&recorded).await;
    let cursors = Cursors::new(lasting.cursors.clone());
    let archiving = lasting.graph.hold_the_answer_to(Writes::Archiving);
    let first = Rig::begin(lasting);
    archiving.began().await;

    // Longer than the cursors go without being written.
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(cursors.held(), places([("res-2", 1)]));
    let lasting = first.stop().await;
    assert_eq!(cursors.held(), places([("res-2", 1)]));

    let second = Rig::start_on(lasting).await;
    assert_eq!(second.signalled(), marks([("res-1", &[2])]));
    second.same_as_the_views().await;
    second.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_start_takes_only_what_was_recorded_since_the_cursors_it_kept() {
    let first = Rig::start().await;
    first
        .happened(&[
            created("res-1", &[]),
            tagged("res-1", 2, "Place"),
            created("res-2", &[]),
        ])
        .await;
    let lasting = first.stop().await;
    // Stopped, it kept its cursors.
    let kept = Cursors::new(lasting.cursors.clone()).held();
    assert_eq!(kept, places([("res-1", 2), ("res-2", 1)]));
    // Recorded while no Weaver was running.
    let unseen = [archived("res-1", 3), created("res-3", &[])];
    lasting.world.recorded(&unseen).await;

    let second = Rig::start_on(lasting).await;

    assert_eq!(
        second.signalled(),
        marks([("res-1", &[3]), ("res-3", &[1])])
    );
    second.same_as_the_views().await;
    second.stop().await;
}

#[tokio::test(start_paused = true)]
async fn cursors_that_cannot_be_read_are_no_cursors_and_the_whole_record_is_taken() {
    let lasting = Lasting::new();
    let recorded = [created("res-1", &[]), tagged("res-1", 2, "Place")];
    lasting.world.recorded(&recorded).await;
    let directory = lasting.cursors.parent().expect("a file is in a directory");
    std::fs::create_dir_all(directory).expect("a directory of the test's own");
    std::fs::write(&lasting.cursors, "{ this is not JSON").expect("a file of the test's own");
    let rig = Rig::start_on(lasting).await;

    assert_eq!(rig.applied(), places([("res-1", 2)]));
    rig.same_as_the_views().await;
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_cursor_above_the_record_s_last_event_means_the_record_was_rewound_and_the_resource_is_rebuilt()
 {
    let first = Rig::start().await;
    first
        .happened(&[
            created("res-1", &[]),
            tagged("res-1", 2, "Place"),
            tagged("res-1", 3, "Stale"),
            added("res-1", 4, "ann-stale", &[]),
        ])
        .await;
    assert_eq!(first.applied(), places([("res-1", 4)]));
    let lasting = first.stop().await;
    lasting.world.rewind("res-1", 2).await;

    let second = Rig::start_on(lasting).await;

    assert_eq!(second.applied(), places([("res-1", 2)]));
    second.same_as_the_views().await;
    assert!(second.annotations("res-1").await.is_empty());
    // The sweep rebuilt it: reconcile found nothing left to heal.
    assert_eq!(second.reconciled(), summary(1, 0, 0, 0, 0));
    second.stop().await;
}

// ── Reconcile ──────────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn reconcile_runs_once_the_first_sweep_is_done_and_asks_again_while_the_archivist_is_not_there()
 {
    let lasting = Lasting::new();
    lasting.world.recorded(&[created("res-1", &[])]).await;
    lasting.world.refuse(CATALOG, "peer-unavailable");
    let rig = Rig::begin(lasting);
    let health = rig.health();
    assert_eq!(health.following.sweep, FollowerFollowingSweep::Pending);
    assert_eq!(health.reconcile.phase, WeaverHealthReconcilePhase::Pending);

    until(|| rig.catalogs() > 1).await;
    // It asks for the catalog once the sweep has taken the record, and asks again while nothing answers.
    let health = rig.health();
    assert_eq!(health.following.sweep, FollowerFollowingSweep::Done);
    assert_eq!(health.reconcile.phase, WeaverHealthReconcilePhase::Running);
    rig.settled().await;
    assert_eq!(rig.applied(), places([("res-1", 1)]));

    rig.world.answer(CATALOG);
    within(rig.weaver.reconciled()).await;
    assert_eq!(
        rig.health().reconcile.phase,
        WeaverHealthReconcilePhase::Done
    );
    assert_eq!(rig.reconciled(), summary(1, 0, 0, 0, 0));

    // It is its start's: a sweep after a drop is followed by none.
    let asked = rig.catalogs();
    rig.dropped().await;
    rig.reopened().await;
    a_while().await;
    assert_eq!(rig.catalogs(), asked);
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_reconcile_that_fails_is_said_by_the_health_and_the_weaver_goes_on_following() {
    let lasting = Lasting::new();
    lasting.world.recorded(&[created("res-1", &[])]).await;
    lasting.world.refuse(CATALOG, "not-found");
    let rig = Rig::start_on(lasting).await;

    let reconcile = rig.health().reconcile;
    assert_eq!(reconcile.phase, WeaverHealthReconcilePhase::Failed);
    assert_eq!(reconcile.summary, None);
    let error = reconcile.error.expect("a failed pass says why");
    assert!(error.contains("is refused"), "{error}");

    rig.happened(&[archived("res-1", 2)]).await;
    assert_eq!(rig.applied(), places([("res-1", 2)]));
    rig.same_as_the_views().await;
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_graph_the_weaver_has_just_built_is_not_divergent() {
    let mut generated = added("res-1", 2, "ann-1", &[tag("Person"), link("res-2")]);
    generated["payload"]["annotation"]["generator"] =
        json!({"@type": "Software", "@id": "did:web:x:agents:a"});
    generated["instrument"] =
        json!([{"name": "gemma3:27b", "provider": "ollama", "settings": {"temperature": 0}}]);
    let adding = json!({"op": "add", "item": tag("Place")});
    let lasting = Lasting::new();
    let recorded = [
        created("res-1", &["Person", "Place"]),
        created("res-2", &[]),
        generated,
        at(
            body_updated("res-1", 3, "ann-1", &[adding]),
            "2021-01-02T03:04:05.000Z",
        ),
        archived("res-2", 2),
    ];
    lasting.world.recorded(&recorded).await;
    let rig = Rig::start_on(lasting).await;

    assert_eq!(rig.reconciled(), summary(2, 0, 0, 0, 0));
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_graph_changed_behind_the_weaver_is_found_and_healed_from_the_record() {
    for changed in ["missing", "archived", "retyped", "unannotated", "rewritten"] {
        let first = Rig::start().await;
        first
            .happened(&[
                created("res-1", &[]),
                created("res-2", &[]),
                added("res-1", 2, "ann-1", &[tag("Person")]),
                added("res-2", 2, "ann-2", &[link("res-1")]),
            ])
            .await;
        let lasting = first.stop().await;
        let graph = &lasting.graph;
        let ann_1 = annotation_id("ann-1");
        match changed {
            "missing" => graph.lost("res-1").await,
            "archived" => graph.changed("res-1", ResourceChange::Archived(true)).await,
            "retyped" => {
                let change =
                    ResourceChange::EntityTypes(vec!["Nothing the record says".to_owned()]);
                graph.changed("res-1", change).await;
            }
            "unannotated" => {
                let removed = graph.memory.delete_annotation(&ann_1).await;
                removed.expect("the graph in memory is written");
            }
            "rewritten" => {
                let Value::Object(updates) = json!({"body": [tag("Place")]}) else {
                    unreachable!("an update is an object")
                };
                let updated = graph.memory.update_annotation(&ann_1, &updates).await;
                updated.expect("the graph holds the annotation");
            }
            other => unreachable!("{other} is no change here"),
        }

        let second = Rig::start_on(lasting).await;

        assert_eq!(second.reconciled(), summary(2, 1, 1, 0, 0), "{changed}");
        second.same_as_the_views().await;
        // The other resource's link to the healed one was not touched, and is followed to it as before.
        assert_eq!(second.referring_to("res-1").await, ["ann-2"], "{changed}");

        let third = Rig::start_on(second.stop().await).await;
        assert_eq!(third.reconciled(), summary(2, 0, 0, 0, 0), "{changed}");
        third.stop().await;
    }
}

/// As a graph holds what was written before its shape changed: a resource, or
/// an annotation.
#[tokio::test(start_paused = true)]
async fn what_reads_back_as_none_is_healed_and_holds_no_other_resource_up() {
    for (annotation, cursors, found) in [
        (None, "kept", summary(3, 3, 3, 0, 0)),
        (Some("ann-of-res-2"), "kept", summary(3, 3, 3, 0, 0)),
        // Its whole record taken again, the others are there when they are compared.
        (None, "lost", summary(3, 1, 1, 0, 0)),
        (Some("ann-of-res-2"), "lost", summary(3, 1, 1, 0, 0)),
    ] {
        let case = format!("{annotation:?}, cursors {cursors}");
        let resources = ["res-1", "res-2", "res-3"];
        let first = Rig::start().await;
        for resource in resources {
            let annotation = format!("ann-of-{resource}");
            first
                .happened(&[created(resource, &[]), added(resource, 2, &annotation, &[])])
                .await;
        }
        let mut lasting = first.stop().await;
        lasting.graph.hold_unreadably("res-2", annotation);
        for other in ["res-1", "res-3"] {
            lasting.graph.lost(other).await;
        }
        if cursors == "lost" {
            lasting = lasting.with_no_cursors();
        }

        let second = Rig::start_on(lasting).await;

        assert_eq!(second.reconciled(), found, "{case}");
        assert_eq!(second.health().following.stopped, 0, "{case}");
        for resource in resources {
            let annotation = format!("ann-of-{resource}");
            assert_eq!(second.annotations(resource).await, [annotation], "{case}");
        }
        second.same_as_the_views().await;
        second.stop().await;
    }
}

#[tokio::test(start_paused = true)]
async fn an_annotation_the_record_states_no_creator_of_is_not_healed_at_every_start() {
    let first = Rig::start().await;
    first
        .happened(&[
            created("res-1", &[]),
            added("res-1", 2, "ann-1", &[]),
            added_by_nobody("res-1", 3, "ann-nobodys"),
        ])
        .await;
    assert_eq!(first.health().following.refused, 1);

    let second = Rig::start_on(first.stop().await).await;

    assert_eq!(second.reconciled(), summary(1, 0, 0, 0, 0));
    assert_eq!(second.annotations("res-1").await, ["ann-1"]);
    // Its log was not taken again: nothing was signalled, and the annotation was not refused a second time.
    assert_eq!(second.signalled(), marks([]));
    assert_eq!(second.health().following.refused, 0);
    second.stop().await;
}

#[tokio::test(start_paused = true)]
async fn an_annotation_in_the_graph_the_record_states_no_creator_of_is_healed_out_of_it() {
    let first = Rig::start().await;
    first.happened(&[created("res-1", &[])]).await;
    let nobodys = added_by_nobody("res-1", 2, "ann-1");
    first.happened(std::slice::from_ref(&nobodys)).await;
    let lasting = first.stop().await;
    // The graph was given the annotation, with a creator made up for it.
    let mut made_up = nobodys["payload"]["annotation"].clone();
    made_up["creator"] = json!({"@type": "Person", "@id": rig::ADA});
    let made_up: Annotation = xynolog::read_as(made_up).expect("an annotation");
    let stored = lasting.graph.memory.create_annotation(&made_up).await;
    stored.expect("the graph in memory is written");

    let second = Rig::start_on(lasting).await;

    // No failure of the pass: it is divergent, and healed as any other is.
    assert_eq!(second.reconciled(), summary(1, 1, 1, 0, 0));
    assert!(second.annotations("res-1").await.is_empty());
    assert_eq!(second.health().following.refused, 1);
    second.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_cleared_graph_is_rebuilt_whole_by_reconcile() {
    let first = Rig::start().await;
    first
        .happened(&[
            created("res-1", &[]),
            created("res-2", &[]),
            added("res-1", 2, "ann-1", &[link("res-2")]),
        ])
        .await;
    let lasting = first.stop().await;
    let cleared = lasting.graph.memory.clear_database().await;
    cleared.expect("the graph in memory is cleared");

    let second = Rig::start_on(lasting).await;

    assert_eq!(second.reconciled(), summary(2, 2, 2, 0, 0));
    second.same_as_the_views().await;
    second.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_resource_the_catalog_lists_and_the_record_holds_no_events_for_is_orphaned_and_not_healed()
 {
    let lasting = Lasting::new();
    let recorded = [created("res-1", &[]), created("res-2", &[])];
    lasting.world.recorded(&recorded).await;
    // A view the record cannot account for: listed, and nothing recorded.
    lasting.world.lose_the_log_of("res-2");
    let rig = Rig::start_on(lasting).await;

    assert_eq!(rig.reconciled(), summary(2, 1, 0, 0, 1));
    assert_eq!(rig.resource("res-2").await, None);
    assert!(rig.resource("res-1").await.is_some());
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_heal_that_stops_at_an_event_it_could_not_apply_is_no_heal() {
    let first = Rig::start().await;
    first
        .happened(&[created("res-1", &[]), archived("res-1", 2)])
        .await;
    let lasting = first.stop().await;
    lasting.graph.lost("res-1").await;
    lasting.graph.fail(Writes::Archiving);

    let second = Rig::start_on(lasting).await;

    assert_eq!(second.reconciled(), summary(1, 1, 0, 1, 0));
    assert_eq!(second.health().following.stopped, 1);
    // It got as far as it could.
    assert!(second.resource("res-1").await.is_some());
    second.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_heal_that_stops_at_its_first_event_is_a_failed_heal_and_no_orphan() {
    let first = Rig::start().await;
    first.happened(&[created("res-1", &[])]).await;
    let lasting = first.stop().await;
    lasting.graph.lost("res-1").await;
    lasting.graph.fail(Writes::Storing);

    let second = Rig::start_on(lasting).await;

    // Nothing of it was taken, and the record holds it all the same.
    assert_eq!(second.reconciled(), summary(1, 1, 0, 1, 0));
    assert_eq!(second.health().following.stopped, 1);
    second.stop().await;
}

#[tokio::test(start_paused = true)]
async fn an_event_that_arrives_while_its_resource_is_compared_waits_for_the_comparison() {
    let lasting = Lasting::new();
    let recorded = [created("res-1", &[]), added("res-1", 2, "ann-1", &[])];
    lasting.world.recorded(&recorded).await;
    let comparing = lasting.world.hold_the_next_annotations();
    let rig = Rig::begin(lasting);
    comparing.began().await;

    let later = [removed("res-1", 3, "ann-1")];
    rig.world.recorded(&later).await;
    rig.deliver(&later);
    a_while().await;
    // Applied now, it would leave the graph other than the annotations the comparison has read.
    assert_eq!(rig.annotations("res-1").await, ["ann-1"]);

    comparing.let_go();
    within(rig.weaver.reconciled()).await;
    rig.settled().await;
    assert_eq!(rig.reconciled(), summary(1, 0, 0, 0, 0));
    assert_eq!(rig.applied(), places([("res-1", 3)]));
    rig.same_as_the_views().await;
    rig.stop().await;
}

// ── Conversations ──────────────────────────────────────────────────────

/// A question, two answers to it, and a text the model that gave the second
/// was given: the whole log of a conversation, whose messages are resources
/// named by it.
fn conversing(conversation: &str) -> Vec<Value> {
    let message = |turn: &str| format!("{conversation}-{turn}");
    vec![
        turn_added(conversation, 1, "q", None, &message("q")),
        turn_added(conversation, 2, "a", Some("q"), &message("a")),
        run_started(conversation, 3, "q", &["res-text"]),
        conversation_named(conversation, 4),
        turn_added(conversation, 5, "b", Some("q"), &message("b")),
    ]
}

/// What a reconcile of `conversations` conversations and no resource found
/// and did.
fn of_conversations(conversations: u64, divergent: u64) -> WeaverHealthReconcileSummary {
    WeaverHealthReconcileSummary {
        conversations_checked: conversations,
        ..summary(0, divergent, divergent, 0, 0)
    }
}

#[tokio::test(start_paused = true)]
async fn a_conversation_s_log_is_followed_and_nothing_is_signalled_of_it() {
    let rig = Rig::start().await;
    rig.happened(&conversing("c-1")).await;
    rig.happened(&[created("res-text", &[])]).await;

    assert_eq!(
        rig.applied(),
        BTreeMap::from([
            (log_of_conversation("c-1"), 5),
            (log_of_resource("res-text"), 1)
        ])
    );
    assert_eq!(rig.signalled(), marks([("res-text", &[1])]));
    rig.same_as_the_views().await;
    let held = conversation_in(&rig.graph.memory, &conversation_id("c-1")).await;
    let held = held.expect("the graph holds it");
    assert_eq!(held.created, RECORDED);
    assert_eq!(held.turns.len(), 3);
    assert_eq!(rig.referring_to("res-text").await, ["c-1"]);
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_conversation_changed_behind_the_weaver_is_found_and_healed_from_its_log() {
    for changed in ["missing", "another message", "another text", "unreadable"] {
        let first = Rig::start().await;
        first.happened(&conversing("c-1")).await;
        first.happened(&conversing("c-2")).await;
        let lasting = first.stop().await;
        let (graph, c_1) = (&lasting.graph, conversation_id("c-1"));
        let done = match changed {
            "missing" => graph.memory.delete_conversation(&c_1).await,
            "another message" => {
                let turn = AddedTurn {
                    conversation_id: c_1.clone(),
                    turn_id: turn_id("b"),
                    turn: GraphTurn {
                        prior_turn_id: Some(turn_id("q")),
                        resource_id: id("res-another"),
                    },
                    created: RECORDED.to_owned(),
                };
                graph.memory.store_turn(&turn).await
            }
            "another text" => graph.memory.give_texts(&c_1, &[id("res-another")]).await,
            "unreadable" => {
                graph.hold_conversation_unreadably("c-1");
                Ok(())
            }
            other => unreachable!("{other} is no change here"),
        };
        done.expect("the graph in memory is written");

        let second = Rig::start_on(lasting).await;

        assert_eq!(second.reconciled(), of_conversations(2, 1), "{changed}");
        assert!(second.referring_to("res-another").await.is_empty());
        second.same_as_the_views().await;

        let third = Rig::start_on(second.stop().await).await;
        assert_eq!(third.reconciled(), of_conversations(2, 0), "{changed}");
        third.stop().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_conversation_whose_log_is_more_than_one_read_is_compared_to_its_end() {
    let first = Rig::start().await;
    first.happened(&conversing("c-1")).await;
    let lasting = first.stop().await;
    lasting.world.a_read_holds(2);

    let second = Rig::start_on(lasting).await;

    assert_eq!(second.reconciled(), of_conversations(1, 0));
    second.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_weaver_whose_cursors_name_no_conversation_takes_them_in_by_itself() {
    // As one made before it followed them: it kept a cursor for each resource, and its graph has no conversation.
    let first = Rig::start().await;
    first.happened(&[created("res-text", &[])]).await;
    first.happened(&conversing("c-1")).await;
    let lasting = first.stop().await;
    lasting
        .graph
        .memory
        .delete_conversation(&conversation_id("c-1"))
        .await
        .expect("the graph in memory is written");
    let cursors = Cursors::new(lasting.cursors.clone());
    cursors
        .keep(&places([("res-text", 1)]))
        .expect("the cursors are written");

    let second = Rig::start_on(lasting).await;

    second.same_as_the_views().await;
    assert_eq!(second.applied()[&log_of_conversation("c-1")], 5);
    // Its sweep took them in, and left its reconcile nothing to heal.
    assert_eq!(
        second.reconciled(),
        WeaverHealthReconcileSummary {
            conversations_checked: 1,
            ..summary(1, 0, 0, 0, 0)
        }
    );
    second.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_rebuild_of_a_message_keeps_its_turn_and_a_rebuild_of_everything_rebuilds_conversations()
{
    let rig = Rig::start().await;
    rig.happened(&[created("c-1-q", &[]), created("res-text", &[])])
        .await;
    rig.happened(&conversing("c-1")).await;

    for (rebuilt, command) in [
        (Some("c-1-q"), "c-message"),
        (Some("res-text"), "c-text"),
        (None, "c-all"),
    ] {
        rig.rebuild(rebuilt, command);
        rig.settled().await;

        assert_eq!(
            rig.answered("weave:rebuild-ok").last().expect("an answer"),
            command
        );
        rig.same_as_the_views().await;
        assert_eq!(rig.referring_to("c-1-q").await, ["c-1"], "{command}");
        assert_eq!(rig.referring_to("res-text").await, ["c-1"], "{command}");
    }
    assert!(rig.answered("weave:rebuild-failed").is_empty());
    rig.stop().await;
}

// ── Rebuild ────────────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_rebuild_of_one_resource_applies_its_record_again_and_leaves_another_s_link_to_it() {
    let rig = Rig::start().await;
    let mut dated = added("res-1", 2, "ann-1", &[tag("Person")]);
    dated["payload"]["annotation"]["created"] = json!("2019-01-02T03:04:05.000Z");
    rig.happened(&[
        created("res-1", &[]),
        created("res-2", &[]),
        dated,
        added("res-2", 2, "ann-2", &[link("res-1")]),
    ])
    .await;
    let graph = &rig.graph.memory;
    let retyped = ResourceChange::EntityTypes(vec!["Nothing the record says".to_owned()]);
    rig.graph.changed("res-1", retyped).await;
    rig.graph
        .changed("res-2", ResourceChange::Archived(true))
        .await;

    rig.rebuild(Some("res-1"), "c-1");
    rig.settled().await;

    assert_eq!(rig.answered("weave:rebuild-ok"), ["c-1"]);
    assert!(rig.answered("weave:rebuild-failed").is_empty());
    assert!(entity_types(&rig, "res-1").await.is_empty());
    // A rebuilt annotation was made when its event says, and not when it was rebuilt.
    let rebuilt = annotations_on(graph, &id("res-1")).await;
    let made: Vec<&str> = rebuilt.iter().map(|each| each.created.as_str()).collect();
    assert_eq!(made, ["2019-01-02T03:04:05.000Z"]);
    // The other resource was not touched: what was changed behind the Weaver there is still changed.
    assert!(is_archived(&rig, "res-2").await);
    assert_eq!(rig.referring_to("res-1").await, ["ann-2"]);
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_rebuild_of_everything_clears_the_graph_and_applies_the_whole_record() {
    let rig = Rig::start().await;
    let adding = json!({"op": "add", "item": tag("Person")});
    rig.happened(&[
        created("res-1", &[]),
        created("res-2", &[]),
        added("res-1", 2, "ann-1", &[link("res-2")]),
        at(
            body_updated("res-1", 3, "ann-1", &[adding]),
            "2021-01-02T03:04:05.000Z",
        ),
    ])
    .await;
    let graph = &rig.graph.memory;
    rig.graph
        .changed("res-2", ResourceChange::Archived(true))
        .await;
    // A resource the record never held: only a clearing takes it out.
    let mut stray = rig.resource("res-2").await.expect("the graph holds it");
    stray.id = id("res-stray");
    let stored = graph.create_resource(&stray).await;
    stored.expect("the graph in memory is written");

    rig.rebuild(None, "c-all");
    rig.settled().await;

    assert_eq!(rig.answered("weave:rebuild-ok"), ["c-all"]);
    assert!(rig.answered("weave:rebuild-failed").is_empty());
    rig.same_as_the_views().await;
    assert_eq!(rig.health().following.refused, 0);
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_rebuild_of_everything_clears_the_graph_once_no_resource_s_turn_is_under_way() {
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[]), created("res-2", &[])])
        .await;
    let archiving = rig.graph.hold_the_answer_to(Writes::Archiving);
    let later = [archived("res-1", 2)];
    rig.world.recorded(&later).await;
    rig.deliver(&later);
    archiving.began().await;

    rig.rebuild(None, "c-all");
    a_while().await;
    // The turn under way has its resource in the graph, and so does the resource that has none.
    assert_eq!(resources_of(&rig.graph.memory).await.len(), 2);
    assert!(rig.answered("weave:rebuild-ok").is_empty());

    archiving.let_go();
    rig.settled().await;
    assert_eq!(rig.answered("weave:rebuild-ok"), ["c-all"]);
    rig.same_as_the_views().await;
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_rebuild_that_meets_an_event_the_graph_cannot_take_takes_it_as_nothing_and_answers_that_it_rebuilt()
 {
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[])]).await;
    let nobodys = [added_by_nobody("res-1", 2, "ann-nobodys")];
    rig.world.recorded(&nobodys).await;

    rig.rebuild(Some("res-1"), "c-1");
    rig.settled().await;

    assert_eq!(rig.answered("weave:rebuild-ok"), ["c-1"]);
    assert_eq!(rig.applied(), places([("res-1", 2)]));
    assert_eq!(rig.health().following.refused, 1);
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_rebuild_command_that_is_none_is_passed_by_and_nothing_is_answered() {
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[])]).await;
    let signalled = rig.signalled();

    // One whose payload is not its channel's, and one the transport could not read: each names who asked.
    rig.carry("weave:rebuild", json!({"resourceId": 7}), Some("c-1"));
    rig.transport
        .deliver_refusal(refused("weave:rebuild", "payload", Some("c-2")));
    rig.settled().await;

    assert!(rig.answered("weave:rebuild-ok").is_empty());
    assert!(rig.answered("weave:rebuild-failed").is_empty());
    // Nothing was rebuilt: no log was taken again.
    assert_eq!(rig.signalled(), signalled);

    // And the next one that is a command is answered.
    rig.rebuild(Some("res-1"), "c-3");
    rig.settled().await;
    assert_eq!(rig.answered("weave:rebuild-ok"), ["c-3"]);
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_rebuild_that_stops_at_an_event_it_could_not_apply_answers_that_it_failed() {
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[]), archived("res-1", 2)])
        .await;
    rig.graph.fail(Writes::Archiving);

    rig.rebuild(Some("res-1"), "c-1");
    rig.rebuild(None, "c-2");
    rig.settled().await;

    assert!(rig.answered("weave:rebuild-ok").is_empty());
    assert_eq!(rig.answered("weave:rebuild-failed"), ["c-1", "c-2"]);
    assert_eq!(rig.health().following.stopped, 1);
    for failure in rig.failures() {
        assert!(
            failure.contains("the rebuild stopped at an event"),
            "{failure}"
        );
    }
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_rebuild_the_record_cannot_be_read_for_answers_that_it_failed() {
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[])]).await;
    rig.world.answers_for_the_record(false);

    // Of everything, it fails before the graph is cleared.
    rig.rebuild(None, "c-1");
    rig.settled().await;
    assert_eq!(rig.answered("weave:rebuild-failed"), ["c-1"]);
    rig.same_as_the_views().await;

    rig.rebuild(Some("res-1"), "c-2");
    rig.settled().await;
    assert!(rig.answered("weave:rebuild-ok").is_empty());
    assert_eq!(rig.answered("weave:rebuild-failed"), ["c-1", "c-2"]);
    assert_eq!(rig.health().following.stopped, 1);
    // The one says why the record could not be read. The other's log stopped at its first event.
    let [unread, stopped] = &rig.failures()[..] else {
        panic!("two rebuilds failed")
    };
    assert!(unread.contains("the Archivist did not answer"), "{unread}");
    assert!(
        stopped.contains("the rebuild stopped at an event"),
        "{stopped}"
    );
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_rebuild_whose_resource_the_graph_would_not_lose_answers_that_it_failed() {
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[]), tagged("res-1", 2, "Place")])
        .await;
    rig.graph.fail(Writes::Removing);
    rig.graph.fail(Writes::Clearing);

    rig.rebuild(Some("res-1"), "c-1");
    rig.rebuild(None, "c-2");
    rig.settled().await;

    assert!(rig.answered("weave:rebuild-ok").is_empty());
    assert_eq!(rig.answered("weave:rebuild-failed"), ["c-1", "c-2"]);
    rig.same_as_the_views().await;
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn an_event_that_arrives_while_its_resource_is_rebuilt_is_not_applied_into_the_middle_of_it()
{
    let rig = Rig::start().await;
    rig.happened(&[created("res-1", &[]), tagged("res-1", 2, "Place")])
        .await;
    let removing = rig.graph.hold_the_next_removal();
    rig.rebuild(Some("res-1"), "c-1");
    removing.began().await;

    let later = [archived("res-1", 3)];
    rig.world.recorded(&later).await;
    rig.deliver(&later);
    a_while().await;
    assert!(!is_archived(&rig, "res-1").await);

    removing.let_go();
    rig.settled().await;
    assert_eq!(rig.answered("weave:rebuild-ok"), ["c-1"]);
    rig.same_as_the_views().await;
    assert_eq!(rig.applied(), places([("res-1", 3)]));
    // The rebuild took the whole log, the event among it, and the event's own turn found it taken.
    assert_eq!(rig.signalled(), marks([("res-1", &[2, 3])]));
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_weaver_stopped_as_its_graph_loses_what_it_rebuilds_is_put_right_by_the_next_start_s_reconcile()
 {
    // A rebuild has the graph lose what it made of a log before the log's cursor goes back: a Weaver stopped
    // between the two leaves cursors that cover what its graph does not hold.
    for (asked, losing, divergent) in [
        (Some("res-1"), Writes::Removing, 1),
        (None, Writes::Clearing, 2),
    ] {
        let first = Rig::start().await;
        first
            .happened(&[
                created("res-1", &[]),
                tagged("res-1", 2, "Place"),
                created("res-2", &[]),
                added("res-2", 2, "ann-1", &[link("res-1")]),
            ])
            .await;
        let losing = first.graph.hold_the_answer_to(losing);
        first.rebuild(asked, "c-1");
        losing.began().await;
        let lasting = first.stop().await;
        assert!(resources_of(&lasting.graph.memory).await.len() < 2);
        let kept = Cursors::new(lasting.cursors.clone()).held();
        assert_eq!(kept, places([("res-1", 2), ("res-2", 2)]), "{asked:?}");

        let second = Rig::start_on(lasting).await;

        let healed = summary(2, divergent, divergent, 0, 0);
        assert_eq!(second.reconciled(), healed, "{asked:?}");
        second.same_as_the_views().await;
        assert_eq!(second.referring_to("res-1").await, ["ann-1"], "{asked:?}");
        second.stop().await;
    }
}

// ── What it says on the bus ────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn it_writes_nothing_of_the_record_back_into_it() {
    let first = Rig::start().await;
    first
        .happened(&[
            created("res-1", &[]),
            added("res-1", 2, "ann-1", &[tag("Person")]),
        ])
        .await;
    let lasting = first.stop().await;
    let cleared = lasting.graph.memory.clear_database().await;
    cleared.expect("the graph in memory is cleared");
    let rig = Rig::start_on(lasting).await;
    rig.rebuild(None, "c-1");
    rig.settled().await;

    // It asks two things of the record on the bus, says one, and answers one.
    let mut said: Vec<String> = rig
        .transport
        .emitted()
        .into_iter()
        .map(|frame| frame.bus_frame.channel)
        .collect();
    said.sort();
    said.dedup();
    assert_eq!(
        said,
        [CONVERSATIONS, CATALOG, "weave:applied", "weave:rebuild-ok"]
    );
    rig.stop().await;
}
