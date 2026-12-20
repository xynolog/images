//! What the driver of a hosted provider, one asked over the internet with a
//! key, does as every other's does: it asks again by one policy
//! (WORKER-SERVICE.md F10, F11), fails in the same words (F3, F14), and
//! makes, counts and logs the same of what it read of an answer (O2, T3).
//!
//! What a driver does itself is state each request and read what its
//! provider answers it with.

use std::error::Error;
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::header::HeaderMap;
use reqwest::{RequestBuilder, Response, StatusCode};
use serde_json::Value;
use xynolog::service_texts::{
    worker_messages_details_not_an_object, worker_messages_details_several,
    worker_messages_errors_catalogue_no_structured_outputs,
    worker_messages_errors_generation_failed, worker_messages_errors_generation_unanswered,
    worker_messages_errors_limits_refused, worker_messages_errors_limits_unanswered,
    worker_messages_errors_limits_unstated, worker_messages_errors_refused,
    worker_messages_errors_wait_stated, worker_messages_errors_withheld,
    worker_messages_stop_details_explanation, worker_messages_waits_delay,
    worker_messages_waits_milliseconds, worker_messages_waits_seconds,
};
use xynolog::types::InferenceProvider;
use xynolog_inference::client::{InferenceResponse, StructuredResponse};
use xynolog_inference::error::{
    InferenceError, LimitsUnstatedError, ProviderFailedError, ProviderStatusError,
    ProviderUnansweredError, ProviderWithheldError, StructuredReadError,
    StructuredUnsupportedError,
};
use xynolog_inference::said::{
    answered, answered_structured, asked, asked_structured, generation_failed, generation_refused,
    generation_unanswered, not_an_object, several, unreadable, withheld,
};
use xynolog_inference::telemetry::{Generation, Outcome};
use xynolog_inference::tokens::Counts;

use crate::keys::keys;
use crate::requests::{self, Again, Failed, GaveUp, Stated, StatedWait, Timeouts};

/// Why the model stopped, and why a generation failed, where the provider
/// does not say.
pub(crate) const UNKNOWN: &str = "unknown";

/// Three askings in all, of a request refused for now or left unanswered.
const AGAIN: Again = Again {
    waits: &[Duration::from_millis(375), Duration::from_millis(750)],
    refused: |status| matches!(status.as_u16(), 408 | 409 | 429 | 500..),
    unanswered: true,
    longest_stated: Duration::from_secs(120),
};

/// How long a provider a model catalogue tells of is given to take a
/// connection.
pub(crate) const REACH: Duration = Duration::from_secs(10);

/// What a generation answered whole is bounded by. Nothing of it is sent
/// until it is all written, so a bound on its answer would be one on its
/// length that no caller chose.
pub(crate) const WHOLE: Timeouts = Timeouts {
    reach: REACH,
    read: None,
};

/// What a model's name keeps as it is in a path: the characters an address
/// reserves for nothing.
const IN_A_PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// `name` as one segment of a path, whatever it holds.
pub(crate) fn segment(name: &str) -> impl fmt::Display {
    utf8_percent_encode(name, IN_A_PATH)
}

/// The text `value` is, where it is one and says anything.
pub(crate) fn stated(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

/// What a failure's words end with where the provider explained it, in the
/// words `explanation`, and nothing where it did not.
pub(crate) fn explained(explanation: Option<&str>) -> String {
    explanation.map_or_else(String::new, worker_messages_stop_details_explanation)
}

/// The provider's own name for a request, in the header `named` of its
/// answer.
pub(crate) fn request_id(headers: &HeaderMap, named: &str) -> Option<String> {
    Some(headers.get(named)?.to_str().ok()?.to_owned())
}

/// One asking of a request: what it was answered, or how it failed.
pub(crate) type Asking<T> = Result<T, Failed<Failure>>;

/// How one asking of a request failed.
pub(crate) enum Failure {
    /// The provider refused it, in the words `message`.
    Refused { status: StatusCode, message: String },
    /// It ended with no status refusing it, for this.
    Unanswered(Arc<dyn Error + Send + Sync>),
}

impl Failure {
    /// The failure of a request that `ended` ended.
    pub(crate) fn unanswered(ended: impl Error + Send + Sync + 'static) -> Failure {
        Failure::Unanswered(Arc::new(ended))
    }
}

/// The failure of an asking that `ended` ended. One that could not be made
/// into a request is the same however often it is asked.
pub(crate) fn unanswered(ended: reqwest::Error) -> Failed<Failure> {
    let unsendable = ended.is_builder();
    let failure = Failure::unanswered(ended);
    if unsendable {
        Failed::Final(failure)
    } else {
        Failed::Unanswered(failure)
    }
}

/// What a generation was answered with, as the driver that asked it read it.
pub(crate) struct Answered {
    /// The text, or why there is none to use, which the driver has logged.
    pub(crate) text: Result<String, InferenceError>,
    /// Why the model stopped.
    pub(crate) stop_reason: String,
    /// The provider's own name for the answer, in its logs.
    pub(crate) request_id: Option<String>,
    pub(crate) counts: Counts,
}

/// A model of a hosted provider, as its driver asks it.
pub(crate) struct Hosted {
    pub(crate) provider: InferenceProvider,
    pub(crate) model: String,
    /// The wait the body of a refusal states, where this provider states one
    /// there.
    pub(crate) wait_in: fn(&[u8]) -> Option<StatedWait>,
}

impl Hosted {
    /// Nothing where the model catalogue says the model holds a reply to a
    /// schema, given what it says of it, `stated`. It fails as no array can
    /// be asked for where the catalogue says otherwise, or does not say.
    pub(crate) fn catalogued_to_hold(&self, stated: Option<bool>) -> Result<(), InferenceError> {
        if stated == Some(true) {
            return Ok(());
        }
        let refusal = worker_messages_errors_catalogue_no_structured_outputs(&self.model);
        Err(StructuredUnsupportedError::new(refusal).into())
    }

    /// A text the model is asked for, by `asking`.
    pub(crate) async fn text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        asking: impl Future<Output = Result<Answered, InferenceError>>,
    ) -> Result<InferenceResponse, InferenceError> {
        let model = &self.model;
        asked(model, prompt, max_tokens, temperature).write();
        self.generated(asking, |text, stop_reason, request_id, counts| {
            answered(model, &text, stop_reason, request_id).write();
            Ok(InferenceResponse {
                text,
                stop_reason: stop_reason.to_owned(),
                usage: counts.usage(),
            })
        })
        .await
    }

    /// An array the model is asked for, by `asking`, which `read` reads of
    /// its text, given why the model stopped.
    pub(crate) async fn array(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        asking: impl Future<Output = Result<Answered, InferenceError>>,
        read: impl FnOnce(&str, &str) -> Result<Vec<Value>, StructuredReadError>,
    ) -> Result<StructuredResponse, InferenceError> {
        let model = &self.model;
        asked_structured(model, prompt, max_tokens, temperature).write();
        self.generated(asking, |text, stop_reason, request_id, counts| {
            let items = read(&text, stop_reason).inspect_err(|unread| {
                unreadable(model, &text, unread).write();
            })?;
            answered_structured(model, items.len(), stop_reason, request_id).write();
            Ok(StructuredResponse {
                items,
                stop_reason: stop_reason.to_owned(),
                usage: counts.usage(),
            })
        })
        .await
    }

    /// What `read` makes of what `asking` is answered with, as one
    /// generation, counted once however many times it is asked.
    async fn generated<T>(
        &self,
        asking: impl Future<Output = Result<Answered, InferenceError>>,
        read: impl FnOnce(String, &str, Option<&str>, Counts) -> Result<T, InferenceError>,
    ) -> Result<T, InferenceError> {
        let generation = Generation::begun(self.provider, &self.model);
        let Answered {
            text,
            stop_reason,
            request_id,
            counts,
        } = asking.await?;
        let read = text.and_then(|text| read(text, &stop_reason, request_id.as_deref(), counts));
        generation.ended(Outcome::of(&read), counts);
        read
    }

    /// What `read` reads of the answer to `request`, a generation's, asked
    /// for again as every hosted provider is.
    pub(crate) async fn generation<T, F>(
        &self,
        request: impl Fn() -> RequestBuilder,
        read: impl Fn(Response) -> F,
    ) -> Result<T, InferenceError>
    where
        F: Future<Output = Asking<T>>,
    {
        requests::answered(&AGAIN, || async { read(self.sent(request()).await?).await })
            .await
            .map_err(|gave_up| self.unwritten(gave_up))
    }

    /// The JSON object the generation `request` asks for is answered with,
    /// whole, and the headers of that answer.
    pub(crate) async fn whole(
        &self,
        request: impl Fn() -> RequestBuilder,
    ) -> Result<(Value, HeaderMap), InferenceError> {
        let (said, headers) = self
            .generation(request, |mut response| async move {
                let headers = std::mem::take(response.headers_mut());
                let said = object(response).await.map_err(unanswered)?;
                Ok((said, headers))
            })
            .await?;
        let said = said.map_err(|unread| self.no_object(unread))?;
        Ok((said, headers))
    }

    /// What the provider states of the model in its answer to `request`,
    /// which learns the model's limits of `source`. An answer that is not
    /// JSON states nothing.
    pub(crate) async fn facts(
        &self,
        source: &str,
        request: impl Fn() -> RequestBuilder,
    ) -> Result<Value, InferenceError> {
        let body = requests::answered(&AGAIN, || async {
            let response = self.sent(request()).await?;
            response.bytes().await.map_err(unanswered)
        })
        .await
        .map_err(|gave_up| self.unlearned(source, gave_up))?;
        Ok(serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// The failure of a `source` that did not state the model's limits.
    pub(crate) fn unstated(&self, source: &str) -> InferenceError {
        let unstated = worker_messages_errors_limits_unstated(&self.model, source);
        LimitsUnstatedError::new(unstated).into()
    }

    /// The failure of a generation answered whole with what is no JSON
    /// object, as `unread` says.
    pub(crate) fn no_object(&self, unread: serde_json::Error) -> InferenceError {
        not_an_object(self.provider, &self.model).write();
        let detail = worker_messages_details_not_an_object();
        StructuredReadError::caused_by(&detail, UNKNOWN, unread).into()
    }

    /// The failure of an answer the provider withheld for `reason`, of the
    /// `category` it states, where it states one. `why` is what more it says
    /// of it, in the words of Protocol's `stopDetails` rows.
    pub(crate) fn withheld(
        &self,
        reason: &str,
        category: Option<&str>,
        why: &str,
    ) -> InferenceError {
        withheld(&self.model, reason, category).write();
        let refusal = worker_messages_errors_withheld(reason, why);
        ProviderWithheldError::new(refusal, reason.to_owned()).into()
    }

    /// The failure of a generation the provider answered as failed, with
    /// the `code` and the `explanation` it states, where it states either.
    pub(crate) fn failed(&self, code: Option<&str>, explanation: Option<&str>) -> InferenceError {
        let code = code.unwrap_or(UNKNOWN);
        generation_failed(self.provider, &self.model, code).write();
        ProviderFailedError::new(worker_messages_errors_generation_failed(
            &keys(self.provider).called,
            code,
            &explained(explanation),
        ))
        .into()
    }

    /// The failure of a reply that holds this many `answers` where one was
    /// asked for, and stopped for `stop_reason`: none of them is chosen.
    pub(crate) fn several(&self, stop_reason: &str, answers: usize) -> InferenceError {
        several(self.provider, &self.model, stop_reason, answers).write();
        let detail = worker_messages_details_several(&answers.to_string());
        StructuredReadError::new(&detail, stop_reason).into()
    }

    /// The provider's answer to `request`, where its status refuses nothing.
    async fn sent(&self, request: RequestBuilder) -> Asking<Response> {
        let mut response = request.send().await.map_err(unanswered)?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        // Its status is its refusal, however much of its body comes.
        let mut body = Vec::new();
        while let Ok(Some(more)) = response.chunk().await {
            body.extend_from_slice(&more);
        }
        Err(Failed::Refused {
            status,
            stated: Stated::by(response.headers(), (self.wait_in)(&body)),
            failure: Failure::Refused {
                status,
                message: requests::refused_in(&body),
            },
        })
    }

    /// Why the model's limits were not learned of `source`.
    fn unlearned(&self, source: &str, gave_up: GaveUp<Failure>) -> InferenceError {
        match gave_up.failure {
            Failure::Refused { status, message } => {
                let refusal = worker_messages_errors_limits_refused(
                    &self.model,
                    source,
                    status.as_str(),
                    &message,
                );
                refused(status, refusal, gave_up.unwaited)
            }
            Failure::Unanswered(ended) => ProviderUnansweredError::new(
                worker_messages_errors_limits_unanswered(&self.model, source),
                ended,
            )
            .into(),
        }
    }

    /// Why a generation came to no answer.
    fn unwritten(&self, gave_up: GaveUp<Failure>) -> InferenceError {
        let called = &keys(self.provider).called;
        match gave_up.failure {
            Failure::Refused { status, message } => {
                generation_refused(self.provider, &self.model, status.as_str(), &message).write();
                let refusal = worker_messages_errors_refused(called, status.as_str(), &message);
                refused(status, refusal, gave_up.unwaited)
            }
            Failure::Unanswered(ended) => {
                let failure = ProviderUnansweredError::new(
                    worker_messages_errors_generation_unanswered(&self.model, called),
                    ended,
                );
                generation_unanswered(self.provider, &self.model, &failure).write();
                failure.into()
            }
        }
    }
}

/// A refusal of `status`, in the words `refusal`, and in those of the wait
/// it stated where that was too long to wait.
fn refused(status: StatusCode, refusal: String, unwaited: Option<StatedWait>) -> InferenceError {
    let stated = unwaited.map(|wait| match wait {
        StatedWait::RetryAfterMs(milliseconds) => worker_messages_waits_milliseconds(&milliseconds),
        StatedWait::RetryAfter(seconds) => worker_messages_waits_seconds(&seconds),
        StatedWait::RetryDelay(delay) => worker_messages_waits_delay(&delay),
    });
    let message = match stated {
        Some(stated) => worker_messages_errors_wait_stated(&refusal, &stated),
        None => refusal,
    };
    ProviderStatusError::new(message, status.as_u16()).into()
}

/// The JSON object `response` is answered with, whole, or why that is none.
pub(crate) async fn object(
    response: Response,
) -> Result<Result<Value, serde_json::Error>, reqwest::Error> {
    let body = response.bytes().await?;
    Ok(serde_json::from_slice(&body).map(Value::Object))
}
