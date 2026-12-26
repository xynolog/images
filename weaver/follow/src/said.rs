//! The lines the Weaver logs that a reader of its output relies on:
//! Protocol's `specs/src/weaver/messages.json`, which `tests/messages.rs`
//! holds these to.
//!
//! Each line is built as a value, at the level and in the message its row
//! states, and written by `Line::write`. Its facts are the row's fields,
//! each in the form the SDK's text of it gives, or as the row states it
//! where nothing in it varies, and the facts the row carries beside them.

use serde_json::{Map, Value, json};
use xynolog::service_tables::weaver_messages;
use xynolog::service_texts::{
    weaver_messages_logged_divergent_annotation_content_mismatch_fields_resource_id,
    weaver_messages_logged_divergent_annotation_creator_unrecorded_fields_resource_id,
    weaver_messages_logged_divergent_annotation_set_mismatch_fields_resource_id,
    weaver_messages_logged_divergent_archived_mismatch_fields_resource_id,
    weaver_messages_logged_divergent_conversation_given_mismatch_fields_conversation_id,
    weaver_messages_logged_divergent_conversation_turns_mismatch_fields_conversation_id,
    weaver_messages_logged_divergent_entity_types_mismatch_fields_resource_id,
    weaver_messages_logged_divergent_missing_conversation_fields_conversation_id,
    weaver_messages_logged_divergent_missing_node_fields_resource_id,
    weaver_messages_logged_frame_unrecorded_fields_channel,
    weaver_messages_logged_rebuild_malformed_fields_error,
};
use xynolog::types::{Fault, FrameRefusal, SmelterMessagesLoggedItem};
use xynolog_logging::Line;

use crate::reconcile::Divergence;

/// The row named `name`.
fn row(name: &str) -> SmelterMessagesLoggedItem {
    let messages = weaver_messages().expect("the SDK holds the table of what the Weaver logs");
    messages
        .logged
        .into_iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("the table of what the Weaver logs has no {name} row"))
}

/// The line of a row, with `fields`.
fn line(row: SmelterMessagesLoggedItem, fields: Map<String, Value>) -> Line {
    Line {
        level: row.level,
        message: row.message,
        fields,
    }
}

/// A frame on `channel`, one of the record's, that carries no recorded
/// event: `error` says why it carries none.
pub fn frame_unrecorded(channel: &str, error: &str) -> Line {
    let fields = Map::from_iter([
        (
            "channel".to_owned(),
            json!(weaver_messages_logged_frame_unrecorded_fields_channel(
                channel
            )),
        ),
        ("error".to_owned(), json!(error)),
    ]);
    line(row("frame-unrecorded"), fields)
}

/// The resource, or the conversation, of this id, which the graph holds
/// otherwise than the record says, before it is healed. Its `reason` is its
/// row's own.
pub fn divergent(id: &str, divergence: Divergence) -> Line {
    let (name, member, text): (&str, &str, fn(&str) -> String) = match divergence {
        Divergence::MissingNode => (
            "divergent-missing-node",
            "resourceId",
            weaver_messages_logged_divergent_missing_node_fields_resource_id,
        ),
        Divergence::ArchivedMismatch => (
            "divergent-archived-mismatch",
            "resourceId",
            weaver_messages_logged_divergent_archived_mismatch_fields_resource_id,
        ),
        Divergence::EntityTypesMismatch => (
            "divergent-entity-types-mismatch",
            "resourceId",
            weaver_messages_logged_divergent_entity_types_mismatch_fields_resource_id,
        ),
        Divergence::AnnotationSetMismatch => (
            "divergent-annotation-set-mismatch",
            "resourceId",
            weaver_messages_logged_divergent_annotation_set_mismatch_fields_resource_id,
        ),
        Divergence::AnnotationCreatorUnrecorded => (
            "divergent-annotation-creator-unrecorded",
            "resourceId",
            weaver_messages_logged_divergent_annotation_creator_unrecorded_fields_resource_id,
        ),
        Divergence::AnnotationContentMismatch => (
            "divergent-annotation-content-mismatch",
            "resourceId",
            weaver_messages_logged_divergent_annotation_content_mismatch_fields_resource_id,
        ),
        Divergence::MissingConversation => (
            "divergent-missing-conversation",
            "conversationId",
            weaver_messages_logged_divergent_missing_conversation_fields_conversation_id,
        ),
        Divergence::ConversationTurnsMismatch => (
            "divergent-conversation-turns-mismatch",
            "conversationId",
            weaver_messages_logged_divergent_conversation_turns_mismatch_fields_conversation_id,
        ),
        Divergence::ConversationGivenMismatch => (
            "divergent-conversation-given-mismatch",
            "conversationId",
            weaver_messages_logged_divergent_conversation_given_mismatch_fields_conversation_id,
        ),
    };
    let row = row(name);
    let reason = row
        .fields
        .get("reason")
        .unwrap_or_else(|| panic!("the {name} row states no reason"));
    let fields = Map::from_iter([
        (member.to_owned(), json!(text(id))),
        ("reason".to_owned(), json!(reason)),
    ]);
    line(row, fields)
}

/// A `weave:rebuild` whose payload is not its channel's, by the refusal of
/// its frame.
pub fn rebuild_malformed(refusal: &FrameRefusal) -> Line {
    // A refusal names the way to its fault from the frame, and the line the
    // way from the payload.
    let member = match refusal.member.as_str() {
        "payload" => "",
        member => member.strip_prefix("payload.").unwrap_or(member),
    };
    let fault = Fault {
        member: member.to_owned(),
        reason: refusal.reason,
    };
    let fields = Map::from_iter([(
        "error".to_owned(),
        json!(weaver_messages_logged_rebuild_malformed_fields_error(
            &fault.to_string()
        )),
    )]);
    line(row("rebuild-malformed"), fields)
}
