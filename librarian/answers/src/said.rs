//! The lines the Librarian logs that a reader of its output relies on:
//! Protocol's `specs/src/librarian/messages.json`, which
//! `tests/answers/messages.rs` holds these to.
//!
//! Each line is built as a value, at the level and in the message its row
//! states, and written by `Line::write`. Its facts are the row's fields,
//! each in the form the SDK's text of it gives, and the facts the row
//! carries beside them.

use std::sync::LazyLock;

use serde_json::{Value, json};
use xynolog::service_tables::librarian_messages;
use xynolog::service_texts::{
    librarian_messages_logged_citations_sought_fields_motivation,
    librarian_messages_logged_citations_sought_fields_resource_id,
    librarian_messages_logged_citing_from_view_fields_resource_id,
    librarian_messages_logged_citing_undescribed_fields_resource_id,
    librarian_messages_logged_conversations_untitled_fields_resource_id,
    librarian_messages_logged_failure_unsent_fields_channel,
    librarian_messages_logged_graph_behind_fields_last_sequence,
    librarian_messages_logged_graph_behind_fields_resource_id,
    librarian_messages_logged_index_unsettled_fields_resource_id,
    librarian_messages_logged_neighbours_from_views_fields_count,
    librarian_messages_logged_preview_unread_fields_resource_id,
    librarian_messages_logged_reply_unsent_fields_channel,
    librarian_messages_logged_request_malformed_fields_channel,
    librarian_messages_logged_request_malformed_fields_fault,
    librarian_messages_logged_schema_unanswered_fields_actor,
    librarian_messages_logged_schema_unanswered_fields_model,
    librarian_messages_logged_signal_malformed_fields_channel,
    librarian_messages_logged_signal_malformed_fields_fault,
    librarian_messages_logged_text_hits_from_views_fields_count,
    librarian_messages_logged_text_scores_fields_above_floor,
    librarian_messages_logged_text_scores_fields_below_floor,
    librarian_messages_logged_text_scores_fields_chunk_hits,
    librarian_messages_logged_text_scores_fields_resources,
    librarian_messages_logged_vector_hits_from_views_fields_count,
    librarian_messages_logged_view_unread_fields_resource_id,
};
use xynolog::types::{
    Fault, FrameRefusal, LibrarianHealthActorsItem, LibrarianMessages, Motivation, ResourceId,
};
use xynolog_logging::Line;
use xynolog_service::follower::RecordUnread;

use crate::reads::ProfilesUnread;
use crate::resource_text::TextUnread;

/// The line of the row named `name`, with `fields`.
fn line<const N: usize>(name: &str, fields: [(&str, Value); N]) -> Line {
    static MESSAGES: LazyLock<LibrarianMessages> = LazyLock::new(|| {
        librarian_messages().expect("the SDK holds the table of what the Librarian logs")
    });
    let row = MESSAGES
        .logged
        .iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("the table of what the Librarian logs has no {name} row"));
    Line {
        level: row.level,
        message: row.message.clone(),
        fields: fields
            .into_iter()
            .map(|(field, fact)| (field.to_owned(), fact))
            .collect(),
    }
}

/// A frame's first fault, in the SDK's words.
fn fault(refusal: &FrameRefusal) -> String {
    Fault {
        member: refusal.member.clone(),
        reason: refusal.reason,
    }
    .to_string()
}

/// The model of `actor`, of which it is not known whether it holds a reply
/// to a schema, and `why` it is not.
pub(crate) fn schema_unanswered(actor: LibrarianHealthActorsItem, model: &str, why: &str) -> Line {
    let actor = librarian_messages_logged_schema_unanswered_fields_actor(actor.as_str());
    let model = librarian_messages_logged_schema_unanswered_fields_model(model);
    line(
        "schema-unanswered",
        [
            ("actor", json!(actor)),
            ("model", json!(model)),
            ("error", json!(why)),
        ],
    )
}

/// A request whose payload is not its channel's.
pub(crate) fn request_malformed(refusal: &FrameRefusal) -> Line {
    let channel = librarian_messages_logged_request_malformed_fields_channel(&refusal.channel);
    let fault = librarian_messages_logged_request_malformed_fields_fault(&fault(refusal));
    line(
        "request-malformed",
        [("channel", json!(channel)), ("fault", json!(fault))],
    )
}

/// A signal whose payload is not its channel's.
pub(crate) fn signal_malformed(refusal: &FrameRefusal) -> Line {
    let channel = librarian_messages_logged_signal_malformed_fields_channel(&refusal.channel);
    let fault = librarian_messages_logged_signal_malformed_fields_fault(&fault(refusal));
    line(
        "signal-malformed",
        [("channel", json!(channel)), ("fault", json!(fault))],
    )
}

/// The view of a resource, which only adds to an answer, that could not be
/// read.
pub(crate) fn view_unread(resource_id: &ResourceId, unread: &RecordUnread) -> Line {
    let resource = librarian_messages_logged_view_unread_fields_resource_id(resource_id.as_str());
    line(
        "view-unread",
        [
            ("resourceId", json!(resource)),
            ("error", json!(unread.to_string())),
        ],
    )
}

/// The profiles of those a reply mentions, that could not be read.
pub(crate) fn profiles_unread(unread: &ProfilesUnread) -> Line {
    line("profiles-unread", [("error", json!(unread.to_string()))])
}

/// How many neighbours a reference search described from their views.
pub(crate) fn neighbours_from_views(count: usize) -> Line {
    let count = librarian_messages_logged_neighbours_from_views_fields_count(&count.to_string());
    line("neighbours-from-views", [("count", json!(count))])
}

/// How many resources the vector index answered a reference search
/// described from their views.
pub(crate) fn vector_hits_from_views(count: usize) -> Line {
    let count = librarian_messages_logged_vector_hits_from_views_fields_count(&count.to_string());
    line("vector-hits-from-views", [("count", json!(count))])
}

/// How many resources of its page a text search described from their views.
pub(crate) fn text_hits_from_views(count: usize) -> Line {
    let count = librarian_messages_logged_text_hits_from_views_fields_count(&count.to_string());
    line("text-hits-from-views", [("count", json!(count))])
}

/// How the scores of a text search answered by meaning fell about the
/// semantic floor.
pub(crate) struct TextScores {
    /// How many chunks the index answered, and of how many resources.
    pub(crate) chunks: usize,
    pub(crate) resources: usize,
    /// How many of those resources are kept.
    pub(crate) kept: usize,
    /// The highest and the lowest score of a resource. `None` where the
    /// index answered none.
    pub(crate) top: Option<f64>,
    pub(crate) bottom: Option<f64>,
    pub(crate) floor: f64,
}

impl TextScores {
    pub(crate) fn line(&self) -> Line {
        let chunks = self.chunks.to_string();
        let resources = self.resources.to_string();
        let above = self.kept.to_string();
        let below = (self.resources - self.kept).to_string();
        line(
            "text-scores",
            [
                (
                    "chunkHits",
                    json!(librarian_messages_logged_text_scores_fields_chunk_hits(
                        &chunks
                    )),
                ),
                (
                    "resources",
                    json!(librarian_messages_logged_text_scores_fields_resources(
                        &resources
                    )),
                ),
                (
                    "aboveFloor",
                    json!(librarian_messages_logged_text_scores_fields_above_floor(
                        &above
                    )),
                ),
                (
                    "belowFloor",
                    json!(librarian_messages_logged_text_scores_fields_below_floor(
                        &below
                    )),
                ),
                ("topScore", json!(self.top)),
                ("bottomScore", json!(self.bottom)),
                ("floor", json!(self.floor)),
            ],
        )
    }
}

/// A text search that could not be answered by meaning, and why.
pub(crate) fn text_unanswered_by_meaning(reason: &str) -> Line {
    line("text-unanswered-by-meaning", [("reason", json!(reason))])
}

/// A resource the record holds, its last event numbered `last_sequence`,
/// that the graph did not come to hold within the wait for it.
pub(crate) fn graph_behind(resource_id: &ResourceId, last_sequence: u64) -> Line {
    let resource = librarian_messages_logged_graph_behind_fields_resource_id(resource_id.as_str());
    let sequence =
        librarian_messages_logged_graph_behind_fields_last_sequence(&last_sequence.to_string());
    line(
        "graph-behind",
        [
            ("resourceId", json!(resource)),
            ("lastSequence", json!(sequence)),
        ],
    )
}

/// A resource whose bytes the Smelter decided nothing of within the settle
/// bound.
pub(crate) fn index_unsettled(resource_id: &ResourceId) -> Line {
    let resource =
        librarian_messages_logged_index_unsettled_fields_resource_id(resource_id.as_str());
    line("index-unsettled", [("resourceId", json!(resource))])
}

/// What a request for what refers to a resource asks for.
pub(crate) fn citations_sought(resource_id: &ResourceId, motivation: Option<Motivation>) -> Line {
    let resource =
        librarian_messages_logged_citations_sought_fields_resource_id(resource_id.as_str());
    let motivation = motivation.map_or("all", |motivation| motivation.as_str());
    let motivation = librarian_messages_logged_citations_sought_fields_motivation(motivation);
    line(
        "citations-sought",
        [
            ("resourceId", json!(resource)),
            ("motivation", json!(motivation)),
        ],
    )
}

/// A resource a page's annotations are on, described from its view.
pub(crate) fn citing_from_view(resource_id: &ResourceId) -> Line {
    let resource =
        librarian_messages_logged_citing_from_view_fields_resource_id(resource_id.as_str());
    line("citing-from-view", [("resourceId", json!(resource))])
}

/// A resource a page's annotations are on that nothing describes.
pub(crate) fn citing_undescribed(resource_id: &ResourceId) -> Line {
    let resource =
        librarian_messages_logged_citing_undescribed_fields_resource_id(resource_id.as_str());
    line("citing-undescribed", [("resourceId", json!(resource))])
}

/// What the conversations that refer to a resource are called, that could not
/// be read.
pub(crate) fn conversations_untitled(resource_id: &ResourceId, unread: &RecordUnread) -> Line {
    let resource =
        librarian_messages_logged_conversations_untitled_fields_resource_id(resource_id.as_str());
    line(
        "conversations-untitled",
        [
            ("resourceId", json!(resource)),
            ("error", json!(unread.to_string())),
        ],
    )
}

/// A resource of a lexical page whose text could not be read.
pub(crate) fn preview_unread(resource_id: &ResourceId, unread: &TextUnread) -> Line {
    let resource =
        librarian_messages_logged_preview_unread_fields_resource_id(resource_id.as_str());
    line(
        "preview-unread",
        [
            ("resourceId", json!(resource)),
            ("error", json!(unread.to_string())),
        ],
    )
}

/// A reply to a request of `channel` that could not be sent, and why.
pub(crate) fn reply_unsent(channel: &str, correlation_id: Option<&str>, error: &str) -> Line {
    let channel = librarian_messages_logged_reply_unsent_fields_channel(channel);
    line(
        "reply-unsent",
        [
            ("channel", json!(channel)),
            ("correlationId", json!(correlation_id)),
            ("error", json!(error)),
        ],
    )
}

/// The failure that says so, that could not be sent either, and why.
pub(crate) fn failure_unsent(channel: &str, correlation_id: Option<&str>, error: &str) -> Line {
    let channel = librarian_messages_logged_failure_unsent_fields_channel(channel);
    line(
        "failure-unsent",
        [
            ("channel", json!(channel)),
            ("correlationId", json!(correlation_id)),
            ("error", json!(error)),
        ],
    )
}

/// A reference search that went without the vector index, and why.
pub(crate) fn search_without_vectors(error: &str) -> Line {
    line("search-without-vectors", [("error", json!(error))])
}

/// A reference search that went without its model's scores, and why.
pub(crate) fn search_without_scores(error: &str) -> Line {
    line("search-without-scores", [("error", json!(error))])
}
