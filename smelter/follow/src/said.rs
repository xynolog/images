//! The lines the Smelter logs that a reader of its output relies on, and the
//! words of its refusals: Protocol's `specs/src/smelter/messages.json`,
//! which `tests/messages.rs` holds these to.
//!
//! Each line is built as a value, at the level and in the message its row
//! states, and written by `Line::write`. Its facts are the row's fields,
//! each in the form the SDK's text of it gives, and the facts the row
//! carries beside them.

use serde_json::{Map, Value, json};
use xynolog::service_tables::smelter_messages;
use xynolog::service_texts::{
    smelter_messages_logged_content_unread_fields_resource_id,
    smelter_messages_logged_event_failed_fields_model,
    smelter_messages_logged_event_failed_fields_provider,
    smelter_messages_logged_event_failed_fields_resource_id,
    smelter_messages_logged_event_failed_fields_status,
    smelter_messages_logged_not_indexed_fields_content_checksum,
    smelter_messages_logged_not_indexed_fields_content_type,
    smelter_messages_logged_not_indexed_fields_reason,
    smelter_messages_logged_not_indexed_fields_resource_id,
    smelter_messages_refusals_rebuild_incomplete,
};
use xynolog::types::{LogLevel, ResourceId, SmeltSettledReason, StoredEventResponse};
use xynolog_observability::logging;
use xynolog_vectors::embedding::EmbeddingError;

use crate::failed::Failed;

/// A line of the log: its level, its message and its facts.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub level: LogLevel,
    pub message: String,
    pub fields: Map<String, Value>,
}

impl Line {
    /// The line of the row named `name`, with `fields`.
    fn of(name: &str, fields: Map<String, Value>) -> Line {
        let messages =
            smelter_messages().expect("the SDK holds the table of what the Smelter logs");
        let row = messages
            .logged
            .into_iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("the table of what the Smelter logs has no {name} row"));
        Line {
            level: row.level,
            message: row.message,
            fields,
        }
    }

    /// Write the line to the process's log.
    pub fn write(&self) {
        logging::log(
            self.level,
            &self.message,
            Value::Object(self.fields.clone()),
        );
    }
}

/// A failure, in a line: it and what caused it.
pub fn words_of(failure: &dyn std::error::Error) -> String {
    logging::chain(failure)
}

/// A resource the Smelter decided not to index: `reason` is what its
/// `smelt:settled` carries, and its bytes, whose checksum is `checksum`,
/// were read as `media_type`.
pub fn not_indexed(
    resource: &ResourceId,
    reason: SmeltSettledReason,
    media_type: &str,
    checksum: &str,
) -> Line {
    let mut fields = Map::new();
    fields.insert(
        "resourceId".into(),
        json!(smelter_messages_logged_not_indexed_fields_resource_id(
            resource.as_str()
        )),
    );
    fields.insert(
        "reason".into(),
        json!(smelter_messages_logged_not_indexed_fields_reason(
            reason.as_str()
        )),
    );
    fields.insert(
        "contentType".into(),
        json!(smelter_messages_logged_not_indexed_fields_content_type(
            media_type
        )),
    );
    fields.insert(
        "contentChecksum".into(),
        json!(smelter_messages_logged_not_indexed_fields_content_checksum(
            checksum
        )),
    );
    Line::of("not-indexed", fields)
}

/// A resource whose bytes the Smelter could not read, for `error`.
pub fn content_unread(resource: &ResourceId, error: &dyn std::error::Error) -> Line {
    let mut fields = Map::new();
    fields.insert(
        "resourceId".into(),
        json!(smelter_messages_logged_content_unread_fields_resource_id(
            resource.as_str()
        )),
    );
    fields.insert("error".into(), json!(words_of(error)));
    Line::of("content-unread", fields)
}

/// An event of `resource`'s log the Smelter could not apply, for `failure`.
/// A failure of the embedding provider says which provider was asked, for
/// which model, what it answered (`null` where no answer came), and which
/// request of a batch it was: each a fact of its own, so that none is read
/// out of a message.
pub fn event_failed(resource: &ResourceId, event: &StoredEventResponse, failure: &Failed) -> Line {
    let mut fields = Map::new();
    fields.insert("type".into(), json!(event.r#type));
    fields.insert(
        "resourceId".into(),
        json!(smelter_messages_logged_event_failed_fields_resource_id(
            resource.as_str()
        )),
    );
    fields.insert(
        "sequenceNumber".into(),
        json!(event.metadata.sequence_number),
    );
    if let Failed::Embedding(EmbeddingError::Provider(refused)) = failure {
        fields.insert(
            "provider".into(),
            json!(smelter_messages_logged_event_failed_fields_provider(
                refused.provider
            )),
        );
        fields.insert(
            "model".into(),
            json!(smelter_messages_logged_event_failed_fields_model(
                &refused.model
            )),
        );
        let status = refused
            .status
            .map(|status| smelter_messages_logged_event_failed_fields_status(&status.to_string()));
        fields.insert("status".into(), json!(status));
        if let Some(slice) = refused.slice {
            fields.insert(
                "slice".into(),
                json!({"index": slice.index, "start": slice.start, "end": slice.end}),
            );
        }
    }
    fields.insert("error".into(), json!(words_of(failure)));
    Line::of("event-failed", fields)
}

/// The message of a rebuild of anchored text that could not do `failed` of
/// the `total` resources it set out to.
pub fn rebuild_incomplete(failed: usize, total: usize) -> String {
    smelter_messages_refusals_rebuild_incomplete(&failed.to_string(), &total.to_string())
}
