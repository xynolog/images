//! The lines logged of a model asked something that a reader of a service's
//! output relies on: the rows Protocol states under `logged` in
//! `worker/messages`.
//!
//! Each line is built as a value, at the level and in the message its row
//! states, and written by `Line::write`. Its facts are the row's fields, each
//! in the form the SDK's text of it gives, and the facts the row carries
//! beside them. Here are the lines of a limits report, and those more than
//! one provider's driver says alike; a line that is one provider's is its
//! driver's, through `line`.

use std::sync::LazyLock;

use serde_json::{Value, json};
use xynolog::errors::TransportError;
use xynolog::service_tables;
use xynolog::service_texts::{
    worker_messages_logged_answered_fields_model,
    worker_messages_logged_answered_fields_stop_reason,
    worker_messages_logged_answered_fields_text_length,
    worker_messages_logged_answered_structured_fields_items,
    worker_messages_logged_answered_structured_fields_model,
    worker_messages_logged_answered_structured_fields_stop_reason,
    worker_messages_logged_asked_fields_max_tokens, worker_messages_logged_asked_fields_model,
    worker_messages_logged_asked_fields_prompt_length,
    worker_messages_logged_asked_structured_fields_max_tokens,
    worker_messages_logged_asked_structured_fields_model,
    worker_messages_logged_asked_structured_fields_prompt_length,
    worker_messages_logged_generation_failed_fields_code,
    worker_messages_logged_generation_failed_fields_model,
    worker_messages_logged_generation_failed_fields_provider,
    worker_messages_logged_generation_refused_fields_model,
    worker_messages_logged_generation_refused_fields_provider,
    worker_messages_logged_generation_refused_fields_said,
    worker_messages_logged_generation_refused_fields_status,
    worker_messages_logged_generation_unanswered_fields_model,
    worker_messages_logged_generation_unanswered_fields_provider,
    worker_messages_logged_limits_late_fields_budget_ms,
    worker_messages_logged_limits_late_fields_engine,
    worker_messages_logged_limits_missed_fields_missed,
    worker_messages_logged_limits_unlearned_fields_engine,
    worker_messages_logged_limits_unsent_fields_operation,
    worker_messages_logged_not_an_object_fields_model,
    worker_messages_logged_not_an_object_fields_provider,
    worker_messages_logged_several_fields_answers, worker_messages_logged_several_fields_model,
    worker_messages_logged_several_fields_provider,
    worker_messages_logged_several_fields_stop_reason,
    worker_messages_logged_unreadable_fields_model,
    worker_messages_logged_unreadable_fields_stop_reason,
    worker_messages_logged_unreadable_fields_text_length,
    worker_messages_logged_withheld_fields_model,
    worker_messages_logged_withheld_fields_stop_reason,
};
use xynolog::timing::INFERENCE_LIMITS_TIMEOUT;
use xynolog::types::{Engine, InferenceProvider, WorkerMessages};
use xynolog_logging::Line;

use crate::error::{InferenceError, ProviderUnansweredError, StructuredReadError};

/// The line of the row named `name`, with `fields`.
pub fn line<const N: usize>(name: &str, fields: [(&str, Value); N]) -> Line {
    static MESSAGES: LazyLock<WorkerMessages> = LazyLock::new(|| {
        service_tables::worker_messages()
            .expect("the SDK embeds Protocol's worker messages, which read as their type")
    });
    let row = MESSAGES
        .logged
        .iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("Protocol's worker messages state no line {name}"));
    Line {
        level: row.level,
        message: row.message.clone(),
        fields: fields
            .into_iter()
            .map(|(field, fact)| (field.to_owned(), fact))
            .collect(),
    }
}

/// How long `text` is, in code points, in decimal digits.
fn length(text: &str) -> String {
    text.chars().count().to_string()
}

/// Text asked of `model`. `temperature` is the caller's, whether or not it
/// is sent.
pub fn asked(model: &str, prompt: &str, max_tokens: u64, temperature: f64) -> Line {
    line(
        "asked",
        [
            (
                "model",
                json!(worker_messages_logged_asked_fields_model(model)),
            ),
            (
                "promptLength",
                json!(worker_messages_logged_asked_fields_prompt_length(&length(
                    prompt
                ))),
            ),
            (
                "maxTokens",
                json!(worker_messages_logged_asked_fields_max_tokens(
                    &max_tokens.to_string()
                )),
            ),
            ("temperature", json!(temperature)),
        ],
    )
}

/// An array asked of `model`. `temperature` is the caller's, whether or not
/// it is sent.
pub fn asked_structured(model: &str, prompt: &str, max_tokens: u64, temperature: f64) -> Line {
    line(
        "asked-structured",
        [
            (
                "model",
                json!(worker_messages_logged_asked_structured_fields_model(model)),
            ),
            (
                "promptLength",
                json!(
                    worker_messages_logged_asked_structured_fields_prompt_length(&length(prompt))
                ),
            ),
            (
                "maxTokens",
                json!(worker_messages_logged_asked_structured_fields_max_tokens(
                    &max_tokens.to_string()
                )),
            ),
            ("temperature", json!(temperature)),
        ],
    )
}

/// `text` answered by `model`, which stopped for `stop_reason`, in the
/// answer its provider names `provider_request_id`, where it names it.
pub fn answered(
    model: &str,
    text: &str,
    stop_reason: &str,
    provider_request_id: Option<&str>,
) -> Line {
    line(
        "answered",
        [
            (
                "model",
                json!(worker_messages_logged_answered_fields_model(model)),
            ),
            (
                "textLength",
                json!(worker_messages_logged_answered_fields_text_length(&length(
                    text
                ))),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_answered_fields_stop_reason(
                    stop_reason
                )),
            ),
            ("providerRequestId", json!(provider_request_id)),
        ],
    )
}

/// An array of `items` elements answered by `model`, which stopped for
/// `stop_reason`, in the answer its provider names `provider_request_id`,
/// where it names it.
pub fn answered_structured(
    model: &str,
    items: usize,
    stop_reason: &str,
    provider_request_id: Option<&str>,
) -> Line {
    line(
        "answered-structured",
        [
            (
                "model",
                json!(worker_messages_logged_answered_structured_fields_model(
                    model
                )),
            ),
            (
                "items",
                json!(worker_messages_logged_answered_structured_fields_items(
                    &items.to_string()
                )),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_answered_structured_fields_stop_reason(stop_reason)),
            ),
            ("providerRequestId", json!(provider_request_id)),
        ],
    )
}

/// An answer of `model`'s that its provider withheld for `reason`, and the
/// `category` it states of the refusal, where it states one.
pub fn withheld(model: &str, reason: &str, category: Option<&str>) -> Line {
    line(
        "withheld",
        [
            (
                "model",
                json!(worker_messages_logged_withheld_fields_model(model)),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_withheld_fields_stop_reason(reason)),
            ),
            ("category", json!(category)),
        ],
    )
}

/// A generation of `model` that `provider` refused with `status`, and the
/// `message` it refused it in.
pub fn generation_refused(
    provider: InferenceProvider,
    model: &str,
    status: &str,
    message: &str,
) -> Line {
    line(
        "generation-refused",
        [
            (
                "provider",
                json!(worker_messages_logged_generation_refused_fields_provider(
                    provider.as_str()
                )),
            ),
            (
                "model",
                json!(worker_messages_logged_generation_refused_fields_model(
                    model
                )),
            ),
            (
                "status",
                json!(worker_messages_logged_generation_refused_fields_status(
                    status
                )),
            ),
            (
                "said",
                json!(worker_messages_logged_generation_refused_fields_said(
                    message
                )),
            ),
        ],
    )
}

/// A generation of `model` that `provider` left unanswered, for `failure`.
pub fn generation_unanswered(
    provider: InferenceProvider,
    model: &str,
    failure: &ProviderUnansweredError,
) -> Line {
    line(
        "generation-unanswered",
        [
            (
                "provider",
                json!(
                    worker_messages_logged_generation_unanswered_fields_provider(provider.as_str())
                ),
            ),
            (
                "model",
                json!(worker_messages_logged_generation_unanswered_fields_model(
                    model
                )),
            ),
            ("reason", json!(xynolog_logging::chain(failure))),
        ],
    )
}

/// A generation of `model` that `provider` answered as failed, with `code`.
pub fn generation_failed(provider: InferenceProvider, model: &str, code: &str) -> Line {
    line(
        "generation-failed",
        [
            (
                "provider",
                json!(worker_messages_logged_generation_failed_fields_provider(
                    provider.as_str()
                )),
            ),
            (
                "model",
                json!(worker_messages_logged_generation_failed_fields_model(model)),
            ),
            (
                "code",
                json!(worker_messages_logged_generation_failed_fields_code(code)),
            ),
        ],
    )
}

/// A whole answer of `provider`'s to a generation of `model` whose body is
/// no JSON object.
pub fn not_an_object(provider: InferenceProvider, model: &str) -> Line {
    line(
        "not-an-object",
        [
            (
                "provider",
                json!(worker_messages_logged_not_an_object_fields_provider(
                    provider.as_str()
                )),
            ),
            (
                "model",
                json!(worker_messages_logged_not_an_object_fields_model(model)),
            ),
        ],
    )
}

/// So many `answers` of `provider`'s to one generation of `model`, where one
/// was asked for, the first of which stopped for `stop_reason`.
pub fn several(
    provider: InferenceProvider,
    model: &str,
    stop_reason: &str,
    answers: usize,
) -> Line {
    line(
        "several",
        [
            (
                "provider",
                json!(worker_messages_logged_several_fields_provider(
                    provider.as_str()
                )),
            ),
            (
                "model",
                json!(worker_messages_logged_several_fields_model(model)),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_several_fields_stop_reason(
                    stop_reason
                )),
            ),
            (
                "answers",
                json!(worker_messages_logged_several_fields_answers(
                    &answers.to_string()
                )),
            ),
        ],
    )
}

/// The answer `text` of `model`, asked for as an array, that could not be
/// read as one, for `failure`.
pub fn unreadable(model: &str, text: &str, failure: &StructuredReadError) -> Line {
    line(
        "unreadable",
        [
            (
                "model",
                json!(worker_messages_logged_unreadable_fields_model(model)),
            ),
            (
                "textLength",
                json!(worker_messages_logged_unreadable_fields_text_length(
                    &length(text)
                )),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_unreadable_fields_stop_reason(
                    &failure.stop_reason
                )),
            ),
            ("reason", json!(xynolog_logging::chain(failure))),
        ],
    )
}

/// `engine`, left out of a limits report because its limits could not be
/// learned, for `failure`.
pub(crate) fn limits_unlearned(engine: &Engine, failure: &InferenceError) -> Line {
    line(
        "limits-unlearned",
        [
            (
                "engine",
                json!(worker_messages_logged_limits_unlearned_fields_engine(
                    engine.provider.as_str(),
                    &engine.model
                )),
            ),
            ("reason", json!(xynolog_logging::chain(failure))),
        ],
    )
}

/// `engine`, left out of a limits report because its limits were not
/// learned in time.
pub(crate) fn limits_late(engine: &Engine) -> Line {
    line(
        "limits-late",
        [
            (
                "engine",
                json!(worker_messages_logged_limits_late_fields_engine(
                    engine.provider.as_str(),
                    &engine.model
                )),
            ),
            (
                "budgetMs",
                json!(worker_messages_logged_limits_late_fields_budget_ms(
                    &INFERENCE_LIMITS_TIMEOUT.as_millis().to_string()
                )),
            ),
        ],
    )
}

/// So many requests for limits that were never read, and are not answered.
pub(crate) fn limits_missed(missed: u64) -> Line {
    line(
        "limits-missed",
        [(
            "missed",
            json!(worker_messages_logged_limits_missed_fields_missed(
                &missed.to_string()
            )),
        )],
    )
}

/// The answer to a request on the channel `operation` that the bus did not
/// take, for `failure`.
pub(crate) fn limits_unsent(operation: &str, failure: &TransportError) -> Line {
    line(
        "limits-unsent",
        [
            (
                "operation",
                json!(worker_messages_logged_limits_unsent_fields_operation(
                    operation
                )),
            ),
            ("error", json!(xynolog_logging::chain(failure))),
        ],
    )
}
