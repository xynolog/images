//! `POST /bus/subscribe`: one Server-Sent Events stream per connection,
//! carrying every frame on the channels and scopes it names — a correlated
//! reply only to the client and principal whose request it answers — after a
//! replay of each watermarked scope's persisted events and of the replies it
//! names in `pendingReplies`; then a ping every `heartbeatSeconds`. A stream is
//! answered once the signal plane holds its subscription, so it carries every
//! frame published after its answer.
//!
//! Two bounds hold a connection (the operation's `x-xynolog-limits`): a
//! subscriber that stops reading is disconnected once `pendingWriteBytes` are
//! waiting for it, and a replay that live frames outrun past
//! `replayBufferEvents` is abandoned. Opening and closing a stream is
//! presence: `session:joined` and `session:left`.

use crate::app::App;
use crate::http::{ApiError, Authenticated, typed_body};
use crate::ledger::DeliveryGate;
use crate::limits::{self, Limits};
use crate::metrics;
use crate::signal::{ClientSubscription, Frame, ScopedChannels, Subscription, publish_id};
use crate::stream_counts::StreamLease;
use axum::Extension;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use bytes::Bytes;
use opentelemetry::KeyValue;
use opentelemetry::trace::SpanKind;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use tokio::sync::Notify;
use xynolog::bus_log::bus_log;
use xynolog::channels::{self, Channel, SessionJoined, SessionLeft, TRACE_FIELD};
use xynolog::service_texts::{
    gateway_messages_messages_capacity, gateway_messages_messages_duplicate_scope,
    gateway_messages_messages_no_subscription, gateway_messages_messages_streams,
};
use xynolog::types::{
    BusFrame, BusResumeGap, BusResumeGapReason, BusSubscribeRequest, LimitRefusalCode, ResourceId,
    ServiceTelemetryLogLinesBusOpsItem, SessionJoinedEvent, SessionLeftEvent, TraceCarrier, UserId,
};
use xynolog_core::spec::spec;
use xynolog_http_service::ConnectionAbort;

/// Scopes on one connection past which the matrix is logged as large.
const SCOPE_WARN_THRESHOLD: usize = 128;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn bus(fields: Value) -> Value {
    let mut fields = fields;
    if let Value::Object(object) = &mut fields {
        object.insert("component".to_owned(), json!("bus"));
    }
    fields
}

struct Scoped {
    scope: ResourceId,
    channels: Vec<String>,
    last_event_id: Option<String>,
}

pub async fn subscribe(
    State(app): State<Arc<App>>,
    Authenticated(principal): Authenticated,
    Extension(abort): Extension<ConnectionAbort>,
    body: Body,
) -> Result<Response, ApiError> {
    let request: BusSubscribeRequest = typed_body(body, "POST /bus/subscribe").await?;
    let client_id = request.client_id;
    let global = request.global.unwrap_or_default();
    let scoped: Vec<Scoped> = request
        .scoped
        .unwrap_or_default()
        .into_iter()
        .map(|entry| Scoped {
            scope: entry.scope,
            channels: entry.channels,
            last_event_id: entry.last_event_id,
        })
        .collect();
    let pending_replies = request.pending_replies.unwrap_or_default();
    if global.is_empty() && scoped.is_empty() {
        return Err(ApiError::bad_request(
            gateway_messages_messages_no_subscription(),
        ));
    }
    let mut seen = HashSet::new();
    for entry in &scoped {
        if !seen.insert(entry.scope.clone()) {
            return Err(ApiError::bad_request(
                gateway_messages_messages_duplicate_scope(&entry.scope),
            ));
        }
    }
    if scoped.len() >= SCOPE_WARN_THRESHOLD {
        xynolog_logging::warn(
            "large scope matrix",
            bus(json!({ "scopeCount": scoped.len() })),
        );
    }

    let limits = limits::limits();
    if app.queued_bytes.load(Ordering::SeqCst) >= app.config.capacity.queued_bytes as usize {
        return Err(ApiError::limited(
            StatusCode::SERVICE_UNAVAILABLE,
            LimitRefusalCode::Capacity,
            gateway_messages_messages_capacity(),
            Duration::from_secs(limits.heartbeat_seconds),
        ));
    }
    let lease = app.bus.streams.admit(&principal).map_err(|retry_after| {
        ApiError::limited(
            StatusCode::TOO_MANY_REQUESTS,
            LimitRefusalCode::Streams,
            gateway_messages_messages_streams(),
            retry_after,
        )
    })?;
    let connection = Connection::new(
        app,
        principal.did,
        client_id,
        abort,
        !scoped.iter().all(|e| e.last_event_id.is_none()),
        lease,
    );
    let body = Body::from_stream(Outgoing {
        connection: connection.clone(),
    });
    if let Err(error) = connection.open(global, &scoped).await {
        connection.teardown("subscribe-failed");
        return Err(ApiError::internal("subscribing a stream", error));
    }
    tokio::spawn(connection.run(scoped, pending_replies));

    let mut response = Response::new(body);
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(response)
}

/// Bytes waiting for the client, and what they cost.
struct Outbox {
    queue: VecDeque<Bytes>,
    /// Bytes written for this subscriber and not yet taken by its connection.
    pending: usize,
    waker: Option<Waker>,
}

/// A frame that arrived while the replay ran, waiting for it to finish.
struct Queued {
    /// Its publication's; a frame handed to this connection alone (a replayed
    /// event, a retained reply) is given one here.
    publish_id: String,
    channel: String,
    payload: Arc<Value>,
    scope: Option<ResourceId>,
    correlation_id: Option<String>,
    trace: Option<(String, Option<String>)>,
}

struct Delivery {
    buffering: bool,
    buffer: Vec<Queued>,
    /// The last persisted sequence delivered per scope: live frames a replay
    /// already delivered are not delivered twice.
    last_sequence: HashMap<ResourceId, u64>,
}

struct Connection {
    app: Arc<App>,
    id: String,
    did: UserId,
    client_id: String,
    limits: &'static Limits,
    abort: ConnectionAbort,
    outbox: Mutex<Outbox>,
    delivery: Mutex<Delivery>,
    torn_down: AtomicBool,
    ended: Notify,
    subscription: Mutex<Option<Subscription>>,
    gate: Arc<DeliveryGate>,
    /// This stream's place in its principal's count, renewed each heartbeat.
    lease: Mutex<Option<StreamLease>>,
}

/// The response body: whatever the connection has written, as the client takes it.
struct Outgoing {
    connection: Arc<Connection>,
}

impl futures::Stream for Outgoing {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let connection = &self.connection;
        if connection.torn_down.load(Ordering::SeqCst) {
            return Poll::Ready(Some(Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "the stream was closed",
            ))));
        }
        let mut outbox = locked(&connection.outbox);
        match outbox.queue.pop_front() {
            Some(chunk) => {
                let taken = chunk.len().min(outbox.pending);
                outbox.pending = outbox.pending.saturating_sub(taken);
                connection
                    .app
                    .queued_bytes
                    .fetch_sub(taken, Ordering::SeqCst);
                Poll::Ready(Some(Ok(chunk)))
            }
            None => {
                outbox.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

impl Drop for Outgoing {
    fn drop(&mut self) {
        self.connection.teardown("stream-abort");
    }
}

fn sequence_of(payload: &Value) -> Option<u64> {
    payload
        .pointer("/metadata/sequenceNumber")
        .and_then(Value::as_u64)
}

/// A persisted id, `p-<scope>-<sequence>`.
fn parse_persisted(raw: &str) -> Option<(String, u64)> {
    let (scope, sequence) = raw.strip_prefix("p-")?.rsplit_once('-')?;
    if scope.is_empty() || sequence.is_empty() {
        return None;
    }
    Some((scope.to_owned(), sequence.parse().ok()?))
}

/// The `data` line of a `bus-event`: the BusFrame of `payload` on `channel`,
/// the payload carrying the trace it is sent under.
fn framed(
    channel: &str,
    payload: &Value,
    scope: Option<ResourceId>,
    correlation_id: Option<String>,
    trace: Option<&TraceCarrier>,
) -> serde_json::Result<String> {
    let mut payload: Map<String, Value> = serde_json::from_value(payload.clone())?;
    if let Some(trace) = trace {
        payload.insert(TRACE_FIELD.to_owned(), serde_json::to_value(trace)?);
    }
    serde_json::to_string(&BusFrame {
        channel: channel.to_owned(),
        correlation_id,
        payload,
        scope,
    })
}

fn trace_of(meta: Option<&HashMap<String, String>>) -> Option<(String, Option<String>)> {
    let meta = meta?;
    Some((
        meta.get("traceparent")?.clone(),
        meta.get("tracestate").cloned(),
    ))
}

impl Connection {
    fn new(
        app: Arc<App>,
        did: UserId,
        client_id: String,
        abort: ConnectionAbort,
        buffering: bool,
        lease: Option<StreamLease>,
    ) -> Arc<Connection> {
        let gate = app.bus.ledger.gate(&client_id, Some(did.as_str()));
        Arc::new(Connection {
            limits: limits::limits(),
            id: uuid::Uuid::new_v4().to_string(),
            app,
            did,
            client_id,
            abort,
            outbox: Mutex::new(Outbox {
                queue: VecDeque::new(),
                pending: 0,
                waker: None,
            }),
            delivery: Mutex::new(Delivery {
                buffering,
                buffer: Vec::new(),
                last_sequence: HashMap::new(),
            }),
            torn_down: AtomicBool::new(false),
            ended: Notify::new(),
            subscription: Mutex::new(None),
            gate,
            lease: Mutex::new(lease),
        })
    }

    fn torn_down(&self) -> bool {
        self.torn_down.load(Ordering::SeqCst)
    }

    /// Every message leaves through here, so `pending` counts exactly what
    /// this subscriber makes the gateway hold. Past the bound it is disconnected.
    fn write(self: &Arc<Self>, event: &str, data: &str, id: Option<&str>) {
        let mut message = format!("event: {event}\n");
        for line in data.split('\n') {
            message.push_str("data: ");
            message.push_str(line);
            message.push('\n');
        }
        if let Some(id) = id {
            message.push_str(&format!("id: {id}\n"));
        }
        message.push('\n');
        let message = Bytes::from(message);
        let overflow = {
            let mut outbox = locked(&self.outbox);
            if self.torn_down() {
                return;
            }
            outbox.pending = outbox.pending.saturating_add(message.len());
            self.app
                .queued_bytes
                .fetch_add(message.len(), Ordering::SeqCst);
            if outbox.pending > self.limits.pending_write_bytes {
                Some(outbox.pending)
            } else {
                outbox.queue.push_back(message);
                if let Some(waker) = outbox.waker.take() {
                    waker.wake();
                }
                None
            }
        };
        if let Some(pending) = overflow {
            xynolog_logging::warn(
                "SSE pending-write overflow — disconnecting dead or stalled subscriber",
                bus(
                    json!({ "connectionId": self.id, "pendingBytes": pending, "cap": self.limits.pending_write_bytes }),
                ),
            );
            self.cut("pending-write-overflow");
        }
    }

    /// One frame, stamped with its id: persisted when it is scoped and carries
    /// a sequence number, `e-<channel>:<correlationId>` when it is a reply
    /// (the same on every connection it reaches), otherwise its publication's,
    /// `e-<publishId>`, as every connection and replica that carries it stamps
    /// it. A reply's delivery is a span; the frame carries the trace on.
    fn deliver(self: &Arc<Self>, delivery: &mut Delivery, frame: Queued) {
        let Queued {
            publish_id,
            channel,
            payload,
            scope,
            correlation_id,
            trace,
        } = frame;
        let id = match (sequence_of(&payload), &scope) {
            (Some(sequence), Some(scope)) => {
                if delivery
                    .last_sequence
                    .get(scope)
                    .is_some_and(|delivered| sequence <= *delivered)
                {
                    return;
                }
                delivery.last_sequence.insert(scope.clone(), sequence);
                format!("p-{scope}-{sequence}")
            }
            _ => match correlation_id.as_deref().filter(|c| !c.is_empty()) {
                Some(cid) => format!("e-{channel}:{cid}"),
                None => format!("e-{publish_id}"),
            },
        };
        let parent = match &trace {
            Some((traceparent, tracestate)) => {
                xynolog::trace::continued(Some(traceparent), tracestate.as_deref())
            }
            None => opentelemetry::Context::current(),
        };
        let write = || {
            let traced = xynolog::trace::active_trace();
            bus_log(
                ServiceTelemetryLogLinesBusOpsItem::SSE,
                &channel,
                &payload,
                scope.as_ref().map(ResourceId::as_str),
                correlation_id.as_deref(),
                traced.as_ref(),
            );
            let frame = framed(
                &channel,
                &payload,
                scope.clone(),
                correlation_id.clone(),
                traced.as_ref(),
            );
            match frame {
                Ok(data) => self.write("bus-event", &data, Some(&id)),
                Err(error) => xynolog_logging::error(
                    "[bus FRAME-UNWRITTEN] a frame is no BusFrame",
                    bus(
                        json!({ "connectionId": self.id, "channel": channel, "error": error.to_string() }),
                    ),
                ),
            }
        };
        match correlation_id.as_deref().filter(|c| !c.is_empty()) {
            Some(cid) => {
                let mut attributes = vec![
                    KeyValue::new("bus.channel", channel.clone()),
                    KeyValue::new("bus.cid", cid.to_owned()),
                ];
                if let Some(scope) = &scope {
                    attributes.push(KeyValue::new("bus.scope", scope.to_string()));
                }
                xynolog_telemetry::in_span_now(
                    format!("sse.deliver:{channel}"),
                    SpanKind::Producer,
                    attributes,
                    &parent,
                    write,
                );
            }
            None => {
                let _attached = parent.attach();
                write();
            }
        }
    }

    /// A live frame: buffered while a replay runs — the replay abandoned when
    /// too many outrun it — and delivered otherwise.
    fn arrive(self: &Arc<Self>, frame: Queued) {
        let mut delivery = locked(&self.delivery);
        if !delivery.buffering {
            self.deliver(&mut delivery, frame);
            return;
        }
        if delivery.buffer.len() >= self.limits.replay_buffer_events {
            drop(delivery);
            xynolog_logging::warn(
                "SSE replay-buffer overflow — disconnecting stalled subscriber",
                bus(json!({ "connectionId": self.id, "cap": self.limits.replay_buffer_events })),
            );
            self.cut("replay-buffer-overflow");
            return;
        }
        delivery.buffer.push(frame);
    }

    fn resume_gap(
        self: &Arc<Self>,
        reason: BusResumeGapReason,
        scope: &ResourceId,
        last_seen_id: &str,
    ) {
        metrics::record_resume_gap(reason);
        let gap = BusResumeGap {
            scope: scope.clone(),
            last_seen_id: last_seen_id.to_owned(),
            reason,
        };
        let frame = serde_json::to_value(gap)
            .and_then(|payload| framed(channels::BusResumeGap::NAME, &payload, None, None, None));
        match frame {
            Ok(data) => {
                let id = format!("e-{}", publish_id());
                let _delivery = locked(&self.delivery);
                self.write("bus-event", &data, Some(&id));
            }
            Err(error) => xynolog_logging::error(
                "[bus FRAME-UNWRITTEN] a resume gap is no BusFrame",
                bus(json!({ "connectionId": self.id, "scope": scope, "error": error.to_string() })),
            ),
        }
    }

    /// `payload` on `C`: a frame of this connection's presence.
    async fn announce<C: Channel>(app: Arc<App>, payload: C::Payload, connection_id: String) {
        let carried = match serde_json::to_value(payload) {
            Ok(presence) => app
                .bus
                .plane
                .ingest(C::NAME.to_owned(), presence, None, None)
                .await
                .map_err(|_| "the signal plane could not carry it".to_owned()),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = carried {
            xynolog_logging::warn(
                "[bus PRESENCE-DROPPED] a presence frame was not carried",
                bus(json!({ "channel": C::NAME, "connectionId": connection_id, "error": error })),
            );
        }
    }

    /// One teardown, whichever detector notices first: the client gone, or a bound crossed.
    fn teardown(self: &Arc<Self>, reason: &str) {
        if self.torn_down.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(subscription) = locked(&self.subscription).take() {
            subscription.close();
        }
        drop(locked(&self.lease).take());
        self.gate.close();
        metrics::subscriber_disconnected();
        tokio::spawn(Self::announce::<SessionLeft>(
            self.app.clone(),
            SessionLeftEvent {
                participant: self.did.clone(),
                connection_id: self.id.clone(),
            },
            self.id.clone(),
        ));
        let pending = {
            let mut outbox = locked(&self.outbox);
            outbox.queue.clear();
            if let Some(waker) = outbox.waker.take() {
                waker.wake();
            }
            let pending = std::mem::take(&mut outbox.pending);
            self.app.queued_bytes.fetch_sub(pending, Ordering::SeqCst);
            pending
        };
        xynolog_logging::info(
            "SSE disconnect",
            bus(json!({ "connectionId": self.id, "reason": reason, "pendingBytes": pending })),
        );
        self.ended.notify_one();
    }

    /// Teardown of a stream whose client is not taking it, so its connection
    /// is closed from this side.
    fn cut(self: &Arc<Self>, reason: &str) {
        self.teardown(reason);
        self.abort.abort();
    }

    /// The stream announced, and its subscription held by the signal plane.
    async fn open(self: &Arc<Self>, global: Vec<String>, scoped: &[Scoped]) -> Result<(), String> {
        xynolog_logging::info(
            "SSE subscribe",
            bus(json!({
                "connectionId": self.id,
                "channels": global,
                "scopes": scoped.iter().map(|s| json!({ "scope": s.scope, "channels": s.channels, "lastEventId": s.last_event_id })).collect::<Vec<_>>(),
            })),
        );
        metrics::subscriber_connected();
        Self::announce::<SessionJoined>(
            self.app.clone(),
            SessionJoinedEvent {
                participant: self.did.clone(),
                connection_id: self.id.clone(),
            },
            self.id.clone(),
        )
        .await;

        let connection = self.clone();
        let on_frame = Arc::new(move |frame: Frame| {
            let correlation_id = frame
                .meta
                .as_ref()
                .and_then(|m| m.get("correlationId"))
                .cloned();
            let trace = trace_of(frame.meta.as_ref());
            let scope = match frame.scope.map(ResourceId::new).transpose() {
                Ok(scope) => scope,
                Err(error) => {
                    xynolog_logging::error(
                        "[bus FRAME-UNWRITTEN] a frame's scope is no ResourceId",
                        bus(
                            json!({ "connectionId": connection.id, "channel": frame.channel, "error": error.to_string() }),
                        ),
                    );
                    return;
                }
            };
            let unscoped = scope.is_none();
            let queued = Queued {
                publish_id: frame.publish_id,
                channel: frame.channel.clone(),
                payload: frame.payload,
                scope,
                correlation_id: correlation_id.clone(),
                trace,
            };
            if unscoped && spec().is_correlated(&frame.channel) {
                let target = connection.clone();
                connection.gate.offer(
                    &frame.channel,
                    correlation_id.as_deref(),
                    Box::new(move || target.arrive(queued)),
                );
            } else {
                connection.arrive(queued);
            }
        });
        let subscription = self
            .app
            .bus
            .plane
            .subscribe_client(ClientSubscription {
                global,
                scoped: scoped
                    .iter()
                    .map(|s| ScopedChannels {
                        scope: s.scope.to_string(),
                        channels: s.channels.clone(),
                    })
                    .collect(),
                on_frame,
            })
            .await?;
        if self.torn_down() {
            subscription.close();
        } else {
            *locked(&self.subscription) = Some(subscription);
        }
        Ok(())
    }

    /// What the client missed, then every frame as it comes.
    async fn run(self: Arc<Self>, scoped: Vec<Scoped>, pending_replies: Vec<String>) {
        // Each watermarked scope replays on its own; a watermark that cannot
        // be honoured gaps only its own scope.
        for entry in &scoped {
            if self.torn_down() {
                break;
            }
            let Some(last) = &entry.last_event_id else {
                continue;
            };
            match parse_persisted(last) {
                None => self.resume_gap(
                    BusResumeGapReason::UnparseableLastEventId,
                    &entry.scope,
                    last,
                ),
                Some((scope, _)) if entry.scope != scope.as_str() => {
                    self.resume_gap(BusResumeGapReason::ScopeMismatch, &entry.scope, last)
                }
                Some((_, sequence)) => match sequence.checked_add(1) {
                    // The last sequence a u64 holds names none after it to replay from.
                    None => self.resume_gap(
                        BusResumeGapReason::UnparseableLastEventId,
                        &entry.scope,
                        last,
                    ),
                    Some(from) => match self.app.archivist.replay(&entry.scope, from).await {
                        Ok(events) => {
                            if events
                                .first()
                                .and_then(sequence_of)
                                .is_some_and(|first| first > from)
                            {
                                self.resume_gap(
                                    BusResumeGapReason::RetentionExceeded,
                                    &entry.scope,
                                    last,
                                );
                            }
                            let mut delivery = locked(&self.delivery);
                            for event in events {
                                let Some(kind) =
                                    event.get("type").and_then(Value::as_str).map(str::to_owned)
                                else {
                                    continue;
                                };
                                if entry.channels.contains(&kind) {
                                    let frame = Queued {
                                        publish_id: publish_id(),
                                        channel: kind,
                                        payload: Arc::new(event),
                                        scope: Some(entry.scope.clone()),
                                        correlation_id: None,
                                        trace: None,
                                    };
                                    self.deliver(&mut delivery, frame);
                                }
                            }
                        }
                        Err(error) => {
                            xynolog_logging::warn(
                                "bus resume query failed",
                                bus(
                                    json!({ "scope": entry.scope, "fromSequence": from, "error": error }),
                                ),
                            );
                            self.resume_gap(BusResumeGapReason::QueryError, &entry.scope, last);
                        }
                    },
                },
            }
        }

        // Replies retained while this client was away, to their owner only.
        for cid in &pending_replies {
            if self.torn_down() {
                break;
            }
            if let Some(reply) = self
                .app
                .bus
                .ledger
                .lookup_reply(cid, &self.client_id, Some(self.did.as_str()))
                .await
            {
                let frame = Queued {
                    publish_id: publish_id(),
                    channel: reply.channel,
                    payload: Arc::new(reply.payload),
                    scope: None,
                    correlation_id: Some(reply.correlation_id),
                    trace: None,
                };
                let mut delivery = locked(&self.delivery);
                self.deliver(&mut delivery, frame);
            }
        }

        {
            let mut delivery = locked(&self.delivery);
            for frame in std::mem::take(&mut delivery.buffer) {
                self.deliver(&mut delivery, frame);
            }
            delivery.buffering = false;
        }

        let heartbeat = Duration::from_secs(self.limits.heartbeat_seconds);
        while !self.torn_down() {
            if let Some(lease) = locked(&self.lease).as_ref() {
                lease.renew();
            }
            self.write("ping", "", None);
            tokio::select! {
                () = tokio::time::sleep(heartbeat) => {}
                () = self.ended.notified() => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archivist::Archivist;
    use crate::composition::compose;
    use crate::limits::limits;
    use crate::principal::Principal;
    use crate::rates::EmitRates;
    use crate::refusals::Refusals;
    use crate::signal::in_process::InProcessPlane;
    use crate::signal::{IngestReceipt, Meta, SharedTable, SignalPlane, Unavailable};
    use crate::tokens::KeyRing;
    use axum::Router;
    use axum::routing::post;
    use futures::FutureExt;
    use futures::future::BoxFuture;
    use std::net::SocketAddr;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::Semaphore;
    use xynolog::channels::BeckonFocus;
    use xynolog::identity::{kb_resource, person_did};
    use xynolog_http_service::{IssuerVerifier, KeyTimings, serve};
    use xynolog_http_transport::service_account::{Credential, SecretCredential};

    const DOMAIN: &str = "example.org";
    const ISSUER: &str = "http://issuer.test";
    /// Longer than anything here takes, so a wait for what never comes ends.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// What the plane makes of a subscription.
    #[derive(Clone, Copy)]
    enum Subscribing {
        /// Held at once.
        AtOnce,
        /// Held when the test lets it be, as by a broker that is slow to hear of it.
        WhenReleased,
        /// Never held.
        Refused,
    }

    /// The in-process plane, taking subscriptions as `subscribing` says.
    struct Plane {
        inner: InProcessPlane,
        subscribing: Mutex<Subscribing>,
        asked: Semaphore,
        released: Semaphore,
    }

    impl SignalPlane for Plane {
        fn available(&self) -> bool {
            self.inner.available()
        }

        fn ingest(
            &self,
            channel: String,
            payload: Value,
            scope: Option<String>,
            meta: Option<Meta>,
        ) -> BoxFuture<'_, Result<IngestReceipt, Unavailable>> {
            self.inner.ingest(channel, payload, scope, meta)
        }

        fn ingest_request(
            &self,
            channel: String,
            payload: Value,
            scope: Option<String>,
            meta: Option<Meta>,
        ) -> BoxFuture<'_, Result<IngestReceipt, Unavailable>> {
            self.inner.ingest_request(channel, payload, scope, meta)
        }

        fn subscribe_client(
            &self,
            subscription: ClientSubscription,
        ) -> BoxFuture<'_, Result<Subscription, String>> {
            let subscribing = *locked(&self.subscribing);
            async move {
                match subscribing {
                    Subscribing::AtOnce => {}
                    Subscribing::WhenReleased => {
                        self.asked.add_permits(1);
                        let _released = self.released.acquire().await.expect("never closed");
                    }
                    Subscribing::Refused => return Err("the broker is gone".to_owned()),
                }
                self.inner.subscribe_client(subscription).await
            }
            .boxed()
        }

        fn flush(&self) -> BoxFuture<'_, Result<(), String>> {
            self.inner.flush()
        }

        fn table(
            &self,
            name: String,
            ttl: Duration,
        ) -> BoxFuture<'_, Result<Arc<dyn SharedTable>, String>> {
            self.inner.table(name, ttl)
        }
    }

    /// `POST /bus/subscribe` served over `plane`, asked by one person.
    async fn served(plane: &Arc<Plane>) -> SocketAddr {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::new();
        let app = Arc::new(App {
            config: serde_json::from_value(json!({
                "kb": { "name": "A knowledge base", "domain": DOMAIN },
                "port": 4000,
                "publicUrl": "http://localhost:4000",
                "identity": { "issuer": ISSUER, "subjectClaim": "sub" },
                "archivist": { "host": "archivist.test", "port": 4001 },
                "signal": { "type": "in-process" },
                "logLevel": "error",
                "logFormat": "json",
                "capacity": { "queuedBytes": 1_000_000, "connections": 10 },
            }))
            .expect("a GatewayConfig"),
            keys: KeyRing::new(vec!["k".repeat(64)], DOMAIN.to_owned()).expect("a key that signs"),
            issuer: IssuerVerifier::new(
                ISSUER.to_owned(),
                kb_resource(DOMAIN),
                KeyTimings {
                    max_age: Duration::from_secs(limits().key_set_max_age_seconds),
                    refetch_cooldown: Duration::from_secs(limits().key_refetch_cooldown_seconds),
                    fetch_deadline: Duration::from_secs(limits().key_fetch_deadline_seconds),
                },
                http.clone(),
            ),
            archivist: Archivist::new(
                "archivist.test",
                4001,
                Credential::Secret(SecretCredential {
                    issuer: ISSUER.to_owned(),
                    client_id: "gateway".to_owned(),
                    client_secret: "unused".to_owned(),
                }),
                http,
            )
            .expect("an Archivist client"),
            bus: compose(plane.clone()).await.expect("the plane composes"),
            emit_rates: EmitRates::default(),
            refusals: Refusals::default(),
            queued_bytes: AtomicUsize::new(0),
        });
        let asking = move |abort: Extension<ConnectionAbort>, body: Body| {
            let app = app.clone();
            async move {
                let principal = Principal {
                    did: UserId::new(person_did(DOMAIN, "alice")).expect("a DID"),
                    email: None,
                    name: None,
                    image: None,
                    domain: DOMAIN.to_owned(),
                    roles: None,
                };
                subscribe(State(app), Authenticated(principal), abort, body).await
            }
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bound");
        let address = listener.local_addr().expect("an address");
        tokio::spawn(serve(
            listener,
            Router::new().route("/bus/subscribe", post(asking)),
            10,
            PATIENCE,
            PATIENCE,
            || {},
            std::future::pending(),
        ));
        address
    }

    fn taking_at_once() -> Arc<Plane> {
        Arc::new(Plane {
            inner: InProcessPlane::new(),
            subscribing: Mutex::new(Subscribing::AtOnce),
            asked: Semaphore::new(0),
            released: Semaphore::new(0),
        })
    }

    /// A stream on `beckon:focus`, asked for and not yet answered.
    async fn asked(address: SocketAddr) -> TcpStream {
        let body = json!({ "clientId": "client-1", "global": [BeckonFocus::NAME] }).to_string();
        let mut stream = TcpStream::connect(address).await.expect("connected");
        let request = format!(
            "POST /bus/subscribe HTTP/1.1\r\nhost: gateway\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.expect("sent");
        stream
    }

    /// What `stream` sends, up to and with `end`.
    async fn read_to(stream: &mut TcpStream, end: &str) -> String {
        let mut read = Vec::new();
        tokio::time::timeout(PATIENCE, async {
            while !String::from_utf8_lossy(&read).contains(end) {
                read.push(stream.read_u8().await.expect("the connection is open"));
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no {end:?} in {:?}", String::from_utf8_lossy(&read)));
        String::from_utf8(read).expect("text")
    }

    #[tokio::test]
    async fn a_stream_carries_what_is_published_as_soon_as_it_is_answered() {
        let plane = taking_at_once();
        let address = served(&plane).await;
        *locked(&plane.subscribing) = Subscribing::WhenReleased;
        let slow = plane.clone();
        tokio::spawn(async move {
            slow.asked.acquire().await.expect("never closed").forget();
            tokio::time::sleep(Duration::from_millis(200)).await;
            slow.released.add_permits(1);
        });

        let mut stream = asked(address).await;
        let head = read_to(&mut stream, "\r\n\r\n").await;
        assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
        plane
            .ingest(
                BeckonFocus::NAME.to_owned(),
                json!({ "annotationId": "published-at-once" }),
                None,
                None,
            )
            .await
            .expect("published");

        read_to(&mut stream, "published-at-once").await;
    }

    #[tokio::test]
    async fn a_stream_the_plane_will_not_subscribe_is_refused() {
        let plane = taking_at_once();
        let address = served(&plane).await;
        *locked(&plane.subscribing) = Subscribing::Refused;

        let mut stream = asked(address).await;
        let head = read_to(&mut stream, "\r\n\r\n").await;
        assert!(head.starts_with("HTTP/1.1 500 "), "{head}");
    }

    #[tokio::test]
    async fn a_client_that_leaves_before_its_stream_is_answered_has_left() {
        let plane = taking_at_once();
        let address = served(&plane).await;
        let left = Arc::new(Semaphore::new(0));
        let ear = left.clone();
        let _listening = plane
            .subscribe_client(ClientSubscription {
                global: vec![SessionLeft::NAME.to_owned()],
                scoped: Vec::new(),
                on_frame: Arc::new(move |_| ear.add_permits(1)),
            })
            .await
            .expect("subscribed");
        *locked(&plane.subscribing) = Subscribing::WhenReleased;

        let stream = asked(address).await;
        plane.asked.acquire().await.expect("never closed").forget();
        drop(stream);
        let _left = tokio::time::timeout(PATIENCE, left.acquire())
            .await
            .expect("session:left is published")
            .expect("never closed");
    }
}
