//! Which knowledge base a service serves: the one its document names, once
//! the knowledge base has said it is that one.
//!
//! A service is told its knowledge base by its document, and signing in at
//! that knowledge base's issuer proves it may act there. Before it touches
//! anything it keeps for the knowledge base, it asks the knowledge base which
//! it is (`browse:kb-requested`, which the Archivist answers from the
//! committed `.xynolog/config.yaml`), on a stream that names the answer's
//! replies and nothing the service answers, and refuses to start where the
//! answer is another domain than its document's. A document naming one
//! knowledge base beside a gateway that serves another would have the
//! service keep the second's data under the first's name.
//!
//! Two refusals are told apart. One the knowledge base answered, another
//! domain or a failure, is its verdict, and asking again gets it again. One
//! where it never said (`Unanswered`) is that nothing answered in time: a
//! service of one knowledge base refuses to start all the same, and one of
//! several may ask that knowledge base again later.

use crate::until_answered::{self, nobody_answers};
use serde_json::json;
use std::fmt;
use tokio_util::sync::CancellationToken;
use xynolog::bus::{Bus, reply_channels_for};
use xynolog::channels::{BrowseKbRequested, Channel};
use xynolog::errors::RequestFailure;
use xynolog::identity::kb_did;
use xynolog::service_tables::service_telemetry_messages;
use xynolog::service_texts::{
    service_telemetry_messages_logged_confirmed_fields_did,
    service_telemetry_messages_logged_confirmed_fields_domain,
};
use xynolog::types::BrowseKbRequest;
use xynolog_observability::logging;

/// What the stream a service confirms its knowledge base on names: the
/// answer's replies, and nothing the service answers.
///
/// A request reaches every stream that names its channel, and is answered at
/// once that nothing answers only where it reaches none. A service whose own
/// stream named what it answers before it could answer would take what is
/// sent meanwhile, and leave whoever sent it to wait out its deadline.
pub fn confirming_channels() -> Vec<&'static str> {
    reply_channels_for(&[BrowseKbRequested::NAME])
}

/// Why the knowledge base was not confirmed. Its words are what the service
/// says before it exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unconfirmed {
    /// The knowledge base answered as another, or with a failure: its
    /// verdict, which asking again gets again.
    Refused(String),
    /// The knowledge base did not say which it is: no answer in time, or
    /// none however long it was asked again.
    Unanswered(String),
}

impl fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unconfirmed::Refused(said) | Unconfirmed::Unanswered(said) => f.write_str(said),
        }
    }
}

impl std::error::Error for Unconfirmed {}

/// Whether the knowledge base at the other end of `bus` said it is the one
/// of `domain` before `stopping` was cancelled.
///
/// It is asked again while the Archivist is not there to answer
/// (`crate::until_answered`), and not once `stopping` is cancelled.
pub async fn confirmed(
    bus: &Bus,
    domain: &str,
    stopping: &CancellationToken,
) -> Result<bool, Unconfirmed> {
    let answered = until_answered::asked(stopping, || {
        bus.request::<BrowseKbRequested>(&BrowseKbRequest {}, None)
    })
    .await;
    let answered = match answered {
        Ok(answered) => answered.response,
        Err(_) if stopping.is_cancelled() => return Ok(false),
        Err(unsaid) => {
            let answered_with_a_failure = matches!(&unsaid, RequestFailure::Bus(failure) if failure.failure.is_some())
                && !nobody_answers(&unsaid);
            return Err(if answered_with_a_failure {
                Unconfirmed::Refused(format!(
                    "The knowledge base answered which it is with a failure (browse:kb-failed): {unsaid}"
                ))
            } else {
                Unconfirmed::Unanswered(format!(
                    "The knowledge base did not answer which it is (browse:kb-requested): {unsaid}"
                ))
            });
        }
    };
    if answered.domain != domain {
        return Err(Unconfirmed::Refused(format!(
            "The knowledge base at the gateway is {}, and the document names {}",
            did_of(&answered.domain),
            did_of(domain)
        )));
    }
    Ok(true)
}

/// A domain's knowledge base, as a refusal names it: by its DID, or by the
/// domain and why it names none.
fn did_of(domain: &str) -> String {
    match kb_did(domain) {
        Ok(did) => did.to_string(),
        Err(invalid) => format!("{domain}, which names no knowledge base ({invalid})"),
    }
}

/// Log that the knowledge base of `domain` is the one served, and `did` its
/// name for the service's agent.
///
/// The line is service-telemetry/messages.json's `confirmed` row, at its
/// level and in its words.
pub fn log_confirmed(domain: &str, did: &str) {
    let messages =
        service_telemetry_messages().expect("the SDK holds the table of what a service logs");
    let confirmed = messages
        .logged
        .iter()
        .find(|row| row.name == "confirmed")
        .expect("the table of what a service logs has a confirmed row");
    logging::log(
        confirmed.level,
        &confirmed.message,
        json!({
            "domain": service_telemetry_messages_logged_confirmed_fields_domain(domain),
            "did": service_telemetry_messages_logged_confirmed_fields_did(did),
        }),
    );
}
