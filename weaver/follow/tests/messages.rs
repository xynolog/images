//! The lines the Weaver logs that a reader of its output relies on, against
//! the rows of Protocol's `specs/src/weaver/messages.json`.
//!
//! One test has a Weaver meet what each row is said of, and the other reads
//! what that one wrote, run alone (`xynolog_logging::testing`). The table's
//! other rows, the refusals to start, are the binary's to say. Two more hold
//! the Weaver to why it could not read what the graph holds, which the row of
//! the divergence it finds there does not say.

mod rig;

use std::collections::BTreeSet;
use std::path::Path;

use rig::{
    ADA, Lasting, Rig, added, added_by_nobody, annotation_id, at, conversation_id, created, id,
    run_started, tag, turn_added,
};
use serde_json::{Map, Value, json};
use xynolog::channels::{Channel, WeaveRebuild};
use xynolog::protocol_data::weaver_messages;
use xynolog::types::{Annotation, Fault, FrameRefusal, FrameRefusalReason};
use xynolog_graph::store::{GraphDatabase, ResourceChange};
use xynolog_logging::testing::{line_of, logged_by, logging};

/// A resource for each way a graph comes to differ from the record, named by
/// the row of the line a reconcile says it in.
const DIVERGENT: [&str; 6] = [
    "divergent-missing-node",
    "divergent-archived-mismatch",
    "divergent-entity-types-mismatch",
    "divergent-annotation-set-mismatch",
    "divergent-annotation-creator-unrecorded",
    "divergent-annotation-content-mismatch",
];

/// A conversation for each way a graph comes to differ from its log, named
/// the same, in the order a reconcile meets them.
const DIVERGENT_CONVERSATIONS: [&str; 3] = [
    "divergent-conversation-given-mismatch",
    "divergent-conversation-turns-mismatch",
    "divergent-missing-conversation",
];

/// A channel of the record.
const CHANNEL: &str = "mark:added";

/// What a transport delivers in place of a frame of `channel` whose payload
/// it cannot read.
fn unread(channel: &str) -> FrameRefusal {
    FrameRefusal {
        channel: channel.to_owned(),
        member: "payload".to_owned(),
        reason: FrameRefusalReason::Malformed,
        payload: None,
        scope: None,
        correlation_id: None,
    }
}

/// The annotation a scenario makes on a resource.
fn on(resource: &str) -> String {
    format!("ann-{resource}")
}

/// Change what the graph holds of the resource named by `row`, behind the
/// Weaver, so that a reconcile says that row of it.
async fn diverge(lasting: &Lasting, row: &str) {
    let graph = &lasting.graph;
    let annotation = annotation_id(&on(row));
    match row {
        "divergent-missing-node" => graph.lost(row).await,
        "divergent-archived-mismatch" => graph.changed(row, ResourceChange::Archived(true)).await,
        "divergent-entity-types-mismatch" => {
            let unrecorded = vec!["Nothing the record says".to_owned()];
            graph
                .changed(row, ResourceChange::EntityTypes(unrecorded))
                .await;
        }
        "divergent-annotation-set-mismatch" => {
            let removed = graph.memory.delete_annotation(&annotation).await;
            removed.expect("the graph in memory is written");
        }
        "divergent-annotation-creator-unrecorded" => {
            // The graph is given one the record states no creator of, with a creator made up for it.
            let nobodys = added_by_nobody(row, 3, "ann-nobodys");
            lasting.world.recorded(std::slice::from_ref(&nobodys)).await;
            let mut made_up = nobodys["payload"]["annotation"].clone();
            made_up["creator"] = json!({"@type": "Person", "@id": ADA});
            let made_up: Annotation = xynolog::read_as(made_up).expect("an annotation");
            let stored = graph.memory.create_annotation(&made_up).await;
            stored.expect("the graph in memory is written");
        }
        "divergent-annotation-content-mismatch" => {
            let updates = Map::from_iter([("body".to_owned(), json!([tag("Place")]))]);
            let updated = graph.memory.update_annotation(&annotation, &updates).await;
            updated.expect("the graph holds the annotation");
        }
        other => unreachable!("{other} is no divergence here"),
    }
}

/// The same, of the conversation named by `row`.
async fn diverge_in_conversation(lasting: &Lasting, row: &str) {
    let (graph, conversation) = (&lasting.graph.memory, conversation_id(row));
    let done = match row {
        "divergent-missing-conversation" => graph.delete_conversation(&conversation).await,
        "divergent-conversation-given-mismatch" => {
            graph.give_texts(&conversation, &[id("res-another")]).await
        }
        "divergent-conversation-turns-mismatch" => {
            // The graph holds a turn its log does not.
            let turn: xynolog::types::StoredEventResponse =
                xynolog::read_as(turn_added(row, 3, "t-another", None, "res-another"))
                    .expect("a recorded event");
            let applied = xynolog_weaver_follow::apply::apply(graph, &turn).await;
            applied.expect("the graph in memory is written");
            Ok(())
        }
        other => unreachable!("{other} is no divergence here"),
    };
    done.expect("the graph in memory is written");
}

#[tokio::test(start_paused = true)]
async fn a_weaver_meets_what_each_row_is_said_of() {
    logging();
    let first = Rig::start().await;
    for (day, resource) in (10..).zip(DIVERGENT.iter().rev()) {
        // The catalog lists the newest first.
        let made = at(
            created(resource, &[]),
            &format!("2020-03-{day}T05:06:07.000Z"),
        );
        first
            .happened(&[made, added(resource, 2, &on(resource), &[])])
            .await;
    }
    for conversation in DIVERGENT_CONVERSATIONS {
        first
            .happened(&[
                turn_added(conversation, 1, "t-1", None, "res-asked"),
                run_started(conversation, 2, "t-1", &["res-text"]),
            ])
            .await;
    }
    let lasting = first.stop().await;
    for row in DIVERGENT {
        diverge(&lasting, row).await;
    }
    for row in DIVERGENT_CONVERSATIONS {
        diverge_in_conversation(&lasting, row).await;
    }

    let rig = Rig::start_on(lasting).await;
    assert_eq!(
        rig.reconciled().divergent,
        (DIVERGENT.len() + DIVERGENT_CONVERSATIONS.len()) as u64
    );
    rig.carry(CHANNEL, json!({"not": "an event"}), None);
    rig.transport.deliver_refusal(unread(CHANNEL));
    rig.settled().await;
    rig.carry(WeaveRebuild::NAME, json!({"resourceId": 7}), Some("c-1"));
    rig.transport.deliver_refusal(unread(WeaveRebuild::NAME));
    rig.settled().await;
    rig.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_weaver_meets_what_reads_back_as_none() {
    logging();
    let first = Rig::start().await;
    for resource in ["res-1", "res-2"] {
        first
            .happened(&[
                created(resource, &[]),
                added(resource, 2, &on(resource), &[]),
            ])
            .await;
    }
    first
        .happened(&[turn_added("c-1", 1, "t-1", None, "res-1")])
        .await;
    let lasting = first.stop().await;
    lasting.graph.hold_unreadably("res-1", None);
    lasting.graph.hold_unreadably("res-2", Some(&on("res-2")));
    lasting.graph.hold_conversation_unreadably("c-1");

    let rig = Rig::start_on(lasting).await;
    assert_eq!(rig.reconciled().healed, 3);
    rig.stop().await;
}

#[test]
fn what_reads_back_as_none_is_said_with_what_is_wrong_with_it() {
    let mut written = Vec::new();
    for line in logged_by("a_weaver_meets_what_reads_back_as_none") {
        let id = match line["message"].as_str() {
            Some("What the graph holds of a resource cannot be read") => &line["resourceId"],
            Some("What the graph holds of a conversation cannot be read") => {
                &line["conversationId"]
            }
            _ => continue,
        };
        written.push(format!("{} {id}: {}", line["level"], line["error"]));
    }
    written.sort();
    assert_eq!(
        written,
        [
            r#""warn" "c-1": "Conversation c-1 is not one the protocol states: its first turn has no message""#,
            r#""warn" "res-1": "Resource res-1 is not one the protocol states: its generator is no agent""#,
            r#""warn" "res-2": "Annotation ann-res-2 is not one the protocol states: its generator is no agent""#,
        ]
    );
}

#[test]
fn each_line_the_table_states_is_written_where_its_row_says() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let rows = weaver_messages(&protocol)
        .expect("the Weaver's messages are read as their type")
        .logged;
    assert!(
        !rows.is_empty(),
        "the table states no line: a gate that runs nothing passes on silence"
    );
    let mut said = BTreeSet::new();
    let mut line = |name: &str, facts: &[(&str, &str)], carried: Value| {
        let row = rows.iter().find(|row| row.name == name);
        let row = row.unwrap_or_else(|| panic!("the table has no {name} row"));
        said.insert(name.to_owned());
        let Value::Object(carried) = carried else {
            panic!("what a line carries is an object")
        };
        line_of(row, facts, carried)
    };
    let fault = |member: &str| {
        let member = member.to_owned();
        let reason = FrameRefusalReason::Malformed;
        Fault { member, reason }.to_string()
    };

    let mut to_write: Vec<_> = DIVERGENT
        .iter()
        .map(|row| line(row, &[("resourceId", row)], json!({})))
        .collect();
    for row in DIVERGENT_CONVERSATIONS {
        to_write.push(line(row, &[("conversationId", row)], json!({})));
    }
    let no_event =
        xynolog::read_as::<xynolog::types::StoredEventResponse>(json!({"not": "an event"}))
            .expect_err("no recorded event");
    for error in [no_event, unread(CHANNEL).to_string()] {
        let channel = [("channel", CHANNEL)];
        to_write.push(line("frame-unrecorded", &channel, json!({"error": error})));
    }
    for fault in [fault("resourceId"), fault("")] {
        to_write.push(line("rebuild-malformed", &[("fault", &fault)], json!({})));
    }

    // What else a Weaver logs is in words of its own, which no row states.
    let stated: BTreeSet<&str> = rows.iter().map(|row| row.message.as_str()).collect();
    let mut written = logged_by("a_weaver_meets_what_each_row_is_said_of");
    written.retain(|line| {
        let message = line["message"].as_str().expect("a line has a message");
        stated.contains(message)
    });
    assert_eq!(written, to_write);

    // A row the table gains fails here until a Weaver is seen to write it.
    let every: BTreeSet<String> = rows.iter().map(|row| row.name.clone()).collect();
    assert_eq!(said, every);
}
