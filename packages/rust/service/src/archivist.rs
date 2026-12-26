//! What a service reads from the Archivist's own surface, as the service's
//! own account: a resource's bytes and its annotations
//! (`GET /resources/{id}/content`, `GET /resources/{id}/annotations`), and
//! the record by position (`GET /events`, and a read of a stream of each
//! kind under it).
//!
//! The Archivist serves the bytes of a resource's display as they are stored,
//! under the content type they are stored with
//! (protocol/specs/src/archivist/openapi.json). Nothing between changes them,
//! so the checksum a service takes of what it reads is the one the record
//! states. A resource's annotations are read here too, not over the bus:
//! their number follows the document's, and a bus message is bounded. So is
//! the record, for a service that follows it (`follower`): every stream of
//! the event log with the sequence number of its last event, and one answer
//! of a stream's events after a sequence number. A stream is a follower's
//! log.
//!
//! Whatever keeps the bytes from being read is a `ContentUnread`, which says
//! what it was: the account could not sign in, the Archivist did not answer
//! or answered with a failure, or it has no such bytes. A 404 says which half
//! of the lookup failed, the resource or its bytes, and that is said too.
//! Whatever keeps the annotations from being read is an `AnnotationsUnread`,
//! and the record a `RecordUnread`, which say the same. A failure to sign in
//! names the service by its one word, which it hands in.
//!
//! The token is the service account's own, kept and renewed by the SDK
//! (`ServiceToken`), which is handed in. No request follows a proxy of the
//! environment: the address the document names is the address asked.

use crate::content::{Content, ContentReads, ContentUnread};
use crate::follower::{Record, RecordUnread};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use xynolog::archivist_http::{
    CONNECT_SECONDS, GET_CONVERSATION_EVENTS, GET_PRINCIPAL_EVENTS, GET_RESOURCE_ANNOTATIONS,
    GET_RESOURCE_CONTENT, GET_RESOURCE_EVENTS, GET_VOCABULARY_EVENTS, LIST_STREAMS, READ_SECONDS,
};
use xynolog::identity::encode_uri_component;
use xynolog::types::{
    ArchivistEventsResponse, ArchivistStreamsResponse, GetAnnotationsResponse,
    RepresentationNotFound, RepresentationNotFoundCode, ResourceId, StoredEventResponse,
};
use xynolog::{Held, read_as};
use xynolog_core::streams::{NoStream, StreamName};
use xynolog_http_transport::service_account::{ServiceToken, SignInError};

/// A resource's annotations could not be read: the account could not sign
/// in, the Archivist did not answer or refused, or it holds no such
/// resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationsUnread(pub String);

impl fmt::Display for AnnotationsUnread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AnnotationsUnread {}

/// What reads a resource's annotations: `Archivist` is one.
pub trait AnnotationReads: Send + Sync {
    /// Every annotation on a resource, as the record's view holds them.
    fn read_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<GetAnnotationsResponse, AnnotationsUnread>> + Send;
}

/// What says who asks: the SDK's `ServiceToken` is one.
pub trait Authorizes: Send + Sync {
    /// The `Authorization` header's value.
    fn authorization(&self) -> impl Future<Output = Result<String, SignInError>> + Send;
}

impl Authorizes for ServiceToken {
    async fn authorization(&self) -> Result<String, SignInError> {
        ServiceToken::authorization(self).await
    }
}

/// One account, shared by each client that asks as it: one sign-in, and one
/// token kept fresh, for all of them.
impl<A: Authorizes> Authorizes for Arc<A> {
    async fn authorization(&self) -> Result<String, SignInError> {
        A::authorization(self).await
    }
}

/// The Archivist at an address, asked as a service's account is, for the
/// service whose word it is.
pub struct Archivist<A> {
    service: String,
    origin: String,
    account: A,
    http: reqwest::Client,
}

/// An answer the Archivist gave: found, or not found.
struct Answered {
    status: StatusCode,
    content_type: Option<String>,
    body: Vec<u8>,
}

impl<A: Authorizes> Archivist<A> {
    /// The Archivist at `host` and `port`, asked as `account` is, for the
    /// service whose word is `service`. It is waited for as its document's
    /// `x-xynolog-limits` say: `connectSeconds` to take a connection, and
    /// `readSeconds` for each part of an answer. No bound is put on a whole
    /// answer: a large document takes as long as it takes, as long as it
    /// keeps coming.
    ///
    /// The process installs rustls's crypto provider first, as each
    /// service's binary does at its start: reqwest is built with none of its
    /// own, and making a client without one panics.
    pub fn new(service: &str, host: &str, port: u16, account: A) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(CONNECT_SECONDS))
            .read_timeout(Duration::from_secs(READ_SECONDS))
            .no_proxy()
            .build()?;
        Ok(Archivist {
            service: service.to_owned(),
            origin: format!("http://{host}:{port}"),
            account,
            http,
        })
    }

    /// The Archivist's answer to a GET of `path`, asked for `what`, when it
    /// is found or is not; anything else is `unread`.
    async fn answer<E>(
        &self,
        path: &str,
        what: &str,
        unread: fn(String) -> E,
    ) -> Result<Answered, E> {
        let authorization = self.account.authorization().await.map_err(|failure| {
            unread(format!(
                "{what} were not asked for: the {} could not sign in ({failure})",
                self.service
            ))
        })?;
        let unanswered = |failure: reqwest::Error| {
            unread(format!(
                "the Archivist did not answer for {what}: {}",
                xynolog_logging::chain(&failure)
            ))
        };
        let answer = self
            .http
            .get(format!("{}{path}", self.origin))
            .header(AUTHORIZATION, authorization)
            .send()
            .await
            .map_err(unanswered)?;
        let status = answer.status();
        if status != StatusCode::OK && status != StatusCode::NOT_FOUND {
            return Err(unread(format!(
                "the Archivist answered {} for {what}",
                status.as_u16()
            )));
        }
        let content_type = answer.headers().get(CONTENT_TYPE).map(latin_1);
        let body = answer.bytes().await.map_err(unanswered)?;
        Ok(Answered {
            status,
            content_type,
            body: body.into(),
        })
    }

    /// The Archivist's answer to a read of the record at `path`, asked for
    /// `what`. Anything but a 200 is a `RecordUnread`.
    async fn record(&self, path: &str, what: &str) -> Result<Vec<u8>, RecordUnread> {
        let answered = self.answer(path, what, RecordUnread).await?;
        if answered.status != StatusCode::OK {
            return Err(RecordUnread(format!(
                "the Archivist answered {} for {what}",
                answered.status.as_u16()
            )));
        }
        Ok(answered.body)
    }
}

impl<A: Authorizes> ContentReads for Archivist<A> {
    async fn read(&self, resource_id: &ResourceId) -> Result<Content, ContentUnread> {
        let path = GET_RESOURCE_CONTENT
            .path
            .replace("{id}", resource_id.as_str());
        let what = format!("the bytes of {resource_id}");
        let answered = self.answer(&path, &what, ContentUnread).await?;
        if answered.status == StatusCode::NOT_FOUND {
            return Err(ContentUnread(format!(
                "the Archivist has no bytes for {resource_id}: {}",
                missing(&answered.body)
            )));
        }
        let content_type = answered.content_type.ok_or_else(|| {
            ContentUnread(format!(
                "the Archivist stated no content type for the bytes of {resource_id}"
            ))
        })?;
        Ok(Content {
            data: answered.body,
            content_type,
        })
    }
}

impl<A: Authorizes> AnnotationReads for Archivist<A> {
    async fn read_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<GetAnnotationsResponse, AnnotationsUnread> {
        let path = GET_RESOURCE_ANNOTATIONS
            .path
            .replace("{id}", resource_id.as_str());
        let what = format!("the annotations of {resource_id}");
        let answered = self.answer(&path, &what, AnnotationsUnread).await?;
        if answered.status == StatusCode::NOT_FOUND {
            return Err(AnnotationsUnread(format!(
                "the Archivist has no annotations of {resource_id}: the record holds no such resource"
            )));
        }
        decoded(&answered.body).map_err(|failure| {
            AnnotationsUnread(format!(
                "the Archivist's answer for {what} is no list of annotations: {failure}"
            ))
        })
    }
}

impl<A: Authorizes + 'static> Record for Archivist<A> {
    async fn logs(&self) -> Result<BTreeMap<StreamName, u64>, RecordUnread> {
        let what = "the streams of the record";
        let answer = self.record(LIST_STREAMS.path, what).await?;
        let unlisted = |failure: String| {
            RecordUnread(format!(
                "the Archivist's answer for {what} is no list of streams: {failure}"
            ))
        };
        let listed: ArchivistStreamsResponse = decoded(&answer).map_err(unlisted)?;
        listed
            .streams
            .into_iter()
            .map(|stream| {
                let name = stream
                    .name
                    .0
                    .parse()
                    .map_err(|e: NoStream| unlisted(e.to_string()))?;
                Ok((name, stream.last_sequence))
            })
            .collect()
    }

    async fn after(
        &self,
        log: &StreamName,
        sequence: u64,
    ) -> Result<Vec<StoredEventResponse>, RecordUnread> {
        let what = format!("the events of {log}");
        // The route reads from a sequence number on; a follower asks for what
        // follows the one it has taken.
        let path = format!("{}?fromSequence={}", read_of(log), sequence + 1);
        let answer = self.record(&path, &what).await?;
        let page: ArchivistEventsResponse = decoded(&answer).map_err(|failure| {
            RecordUnread(format!(
                "the Archivist's answer for {what} is no page of events: {failure}"
            ))
        })?;
        Ok(page.events)
    }
}

/// The path of the read of a log.
fn read_of(log: &StreamName) -> String {
    match log {
        StreamName::Resource(id) => GET_RESOURCE_EVENTS.path.replace("{resourceId}", id),
        StreamName::Vocabulary => GET_VOCABULARY_EVENTS.path.to_owned(),
        // A DID holds colons, and percent-encoded text of its own: it is one segment.
        StreamName::Principal(did) => GET_PRINCIPAL_EVENTS
            .path
            .replace("{principalDid}", &encode_uri_component(did)),
        StreamName::Conversation(id) => {
            GET_CONVERSATION_EVENTS.path.replace("{conversationId}", id)
        }
    }
}

/// Which half of the lookup an Archivist's 404 says failed.
fn missing(answer: &[u8]) -> &'static str {
    match decoded::<RepresentationNotFound>(answer).map(|not_found| not_found.code) {
        Ok(RepresentationNotFoundCode::Resource) => "the record holds no such resource",
        Ok(RepresentationNotFoundCode::Representation) => {
            "the record holds the resource and not its bytes"
        }
        Err(_) => {
            "the Archivist answered 404, and did not say whether the resource or its bytes are missing"
        }
    }
}

/// An answer's body as the type its schema states.
fn decoded<T: Held + DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    serde_json::from_slice(body)
        .map_err(|failure| failure.to_string())
        .and_then(read_as)
}

/// A header's value, its bytes each the character of that number: what
/// Latin-1 reads them as, as HTTP's headers were first read.
fn latin_1(value: &HeaderValue) -> String {
    value.as_bytes().iter().copied().map(char::from).collect()
}
