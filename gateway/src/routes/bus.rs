//! `POST /bus/emit`: answer a repeat by its key, admit only an emitter the
//! channel's `mayEmit` admits, validate a frame, stamp who sent it, name a
//! principal on the record when it writes, claim a request's reply for its
//! client, and publish it on the plane.

use crate::app::App;
use crate::composition::Composition;
use crate::http::{ApiError, Authenticated, conforming, idempotency_key, json_body};
use crate::ledger::ClaimOutcome;
use crate::principal::Principal;
use crate::signal::{Meta, SignalPlane, Unavailable};
use crate::{limits, metrics};
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use opentelemetry::trace::SpanKind;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use xynolog::bus_log::bus_log;
use xynolog::channels::{Channel, MayEmit, PrincipalProfile};
use xynolog::service_texts::{
    gateway_messages_failures_peer_unavailable, gateway_messages_messages_correlation_claimed,
    gateway_messages_messages_correlation_without_client, gateway_messages_messages_emit_forbidden,
    gateway_messages_messages_emit_rate, gateway_messages_messages_invalid_payload,
    gateway_messages_messages_not_emitted, gateway_messages_messages_unanswered_requests,
    gateway_messages_messages_unknown_channel,
};
use xynolog::types::TraceCarrier;
use xynolog::types::{
    BusEmitAccepted, BusEmitRequest, CommandError, CommandErrorCode, LimitRefusalCode,
    PrincipalProfileCommand, ServiceTelemetryLogLinesBusOpsItem,
};
use xynolog_core::spec::spec;
use xynolog_observability::telemetry;

const OPERATION: &str = "POST /bus/emit";

fn bus(fields: Value) -> Value {
    let mut fields = fields;
    if let Value::Object(object) = &mut fields {
        object.insert("component".to_owned(), json!("bus"));
    }
    fields
}

/// The envelope a frame is published under: its correlation id, and the
/// trace the publishing runs in, so every plane delivers both alike.
pub fn envelope(correlation_id: Option<&str>) -> Option<Meta> {
    let mut meta = Meta::new();
    if let Some(TraceCarrier {
        traceparent,
        tracestate,
    }) = xynolog::trace::active_trace()
    {
        meta.insert("traceparent".to_owned(), traceparent);
        if let Some(state) = tracestate {
            meta.insert("tracestate".to_owned(), state);
        }
    }
    if let Some(cid) = correlation_id {
        meta.insert("correlationId".to_owned(), cid.to_owned());
    }
    (!meta.is_empty()).then_some(meta)
}

/// A principal's name, for a write it is making: `principal:profile`, a
/// person's and an agent's alike. Silent for a token that carries no name.
pub async fn publish_profile(
    plane: &dyn SignalPlane,
    principal: &Principal,
) -> Result<(), Unavailable> {
    let Some(name) = principal.name.as_ref() else {
        return Ok(());
    };
    #[allow(
        clippy::expect_used,
        reason = "a PrincipalProfileCommand is a DID and a name, which serde_json always writes"
    )]
    let command = serde_json::to_value(PrincipalProfileCommand {
        _user_id: Some(principal.did.clone()),
        name: name.clone(),
    })
    .expect("a PrincipalProfileCommand serializes");
    plane
        .ingest(PrincipalProfile::NAME.to_owned(), command, None, None)
        .await?;
    Ok(())
}

pub async fn emit(
    State(app): State<Arc<App>>,
    Authenticated(principal): Authenticated,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    // Before the body is read, and before any correlation claim: a refused
    // emit costs little and claims nothing, so its retry is no conflict.
    if let Err(retry_after) = app.emit_rates.admit(&principal) {
        return Err(ApiError::limited(
            StatusCode::TOO_MANY_REQUESTS,
            LimitRefusalCode::EmitRate,
            gateway_messages_messages_emit_rate(),
            retry_after,
        ));
    }
    let key = idempotency_key(&headers, &limits::limits().emit_key_length)?;
    let request = json_body(body, OPERATION).await?;
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let parent = xynolog::trace::continued(get("traceparent"), get("tracestate"));
    // The emit runs as a task of its own once its key is in hand: it owns what it reads.
    let (owner, emitter) = (app.clone(), principal.clone());
    Ok(app
        .bus
        .keys
        .answer(&principal.did, key, request, move |request| async move {
            carry_out(&owner.bus, &emitter, request, parent).await
        })
        .await)
}

/// One emit, once its key is in hand: whatever it returns is the emit's
/// answer, and settles its key.
async fn carry_out(
    composition: &Composition,
    principal: &Principal,
    request: Value,
    parent: opentelemetry::Context,
) -> Result<BusEmitAccepted, ApiError> {
    let BusEmitRequest {
        channel,
        mut payload,
        scope,
        correlation_id,
        client_id,
    } = conforming(request, OPERATION)?;
    // An empty clientId is no clientId.
    let client_id = client_id.filter(|c| !c.is_empty());

    let Some(declared) = spec().channel(&channel) else {
        return Err(ApiError::bad_request(
            gateway_messages_messages_unknown_channel(&channel),
        ));
    };
    admit(principal, &channel, declared.may_emit)?;
    if let Some(schema) = declared.schema {
        let candidate = Value::Object(payload.clone());
        if let Some(problems) = xynolog_core::spec::problems(schema, &candidate) {
            xynolog_logging::warn(
                "Bus emit validation failed",
                bus(
                    json!({ "channel": channel, "scope": scope, "schemaName": schema, "errorMessage": problems }),
                ),
            );
            return Err(ApiError::bad_request(
                gateway_messages_messages_invalid_payload(&channel, &problems),
            ));
        }
    }

    // Refused before anything is recorded: a claim made now would stand for a
    // request the plane cannot carry.
    let plane = composition.plane.as_ref();
    if !plane.available() {
        return Err(Unavailable.into());
    }

    // The verified emitter, over whatever the caller wrote.
    payload.remove("_roles");
    payload.insert("_userId".to_owned(), json!(principal.did));
    if let Some(roles) = principal.roles.as_ref().filter(|r| !r.is_empty()) {
        payload.insert("_roles".to_owned(), json!(roles));
    }
    // A principal writing is when the record learns what it is called.
    if spec().writes(&channel) {
        publish_profile(plane, principal).await?;
    }

    let operation = xynolog::bus::operation(&channel);
    let mut claimed = None;
    if let (Some(_), Some(cid)) = (&operation, &correlation_id) {
        let Some(client) = &client_id else {
            return Err(ApiError::bad_request(
                gateway_messages_messages_correlation_without_client(&channel),
            ));
        };
        match composition
            .ledger
            .claim(cid, client, Some(&principal.did))
            .await
            .map_err(|e| ApiError::unrecorded("claiming a correlationId", e))?
        {
            ClaimOutcome::Ok => claimed = Some(cid.clone()),
            ClaimOutcome::Conflict => {
                xynolog_logging::warn(
                    "[bus CLAIM-CONFLICT] correlationId already claimed",
                    bus(json!({ "channel": channel, "correlationId": cid })),
                );
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    gateway_messages_messages_correlation_claimed(cid),
                ));
            }
            ClaimOutcome::AtCapacity { retry_after } => {
                let max = limits::limits().pending_replies_max;
                return Err(ApiError::limited(
                    StatusCode::TOO_MANY_REQUESTS,
                    LimitRefusalCode::UnansweredRequests,
                    gateway_messages_messages_unanswered_requests(&max.to_string()),
                    retry_after,
                ));
            }
        }
    }

    let attributes = xynolog::telemetry::on_the_bus(&channel, scope.as_deref());
    let dispatched = xynolog_telemetry::in_span(format!("bus.dispatch:{channel}"), SpanKind::Server, attributes, parent, async {
        let payload = Value::Object(payload);
        let echo = payload.clone();
        bus_log(
            ServiceTelemetryLogLinesBusOpsItem::EMIT,
            &channel,
            &payload,
            scope.as_deref(),
            correlation_id.as_deref(),
            xynolog::trace::active_trace().as_ref(),
        );
        // A request the gateway answers for when nobody hears it asks the plane to observe that.
        let answered_if_unheard = operation.is_some() && correlation_id.is_some();
        let meta = envelope(correlation_id.as_deref());
        let receipt = if answered_if_unheard {
            plane
                .ingest_request(channel.clone(), payload, scope.clone().map(String::from), meta)
                .await?
        } else {
            plane
                .ingest(channel.clone(), payload, scope.clone().map(String::from), meta)
                .await?
        };
        telemetry::record_bus_emit(&channel, scope.as_deref());
        xynolog_logging::info(
            "emit",
            bus(json!({ "channel": channel, "scope": scope, "subscribers": receipt.observers, "clientId": client_id, "correlationId": correlation_id })),
        );
        if receipt.observers == Some(0) {
            xynolog_logging::warn(
                "emit reached no subscribers",
                bus(json!({ "channel": channel, "scope": scope, "hint": "Nothing on this gateway subscribes to that channel. For a UI signal meant to cross to a participant, check that a client subscribed to it." })),
            );
            if let (Some(operation), Some(cid)) = (&operation, &correlation_id) {
                answer_unanswerable(plane, &channel, operation.failure, cid, echo).await?;
            }
        }
        Ok::<_, Unavailable>(receipt.observers)
    })
    .await;

    match dispatched {
        Ok(observers) => Ok(BusEmitAccepted {
            subscribers: observers.map(|n| n as u64),
        }),
        Err(unavailable) => {
            // So the attempt after this 503 may claim the id again.
            if let Some(cid) = claimed
                && let Err(error) = composition.ledger.let_go(&cid).await
            {
                xynolog_logging::warn(
                    "[bus CLAIM-KEPT] a claim whose request was not carried out could not be let go",
                    bus(json!({ "channel": channel, "correlationId": cid, "error": error })),
                );
            }
            Err(unavailable.into())
        }
    }
}

/// Refuses an emit by a principal the channel does not admit, before its
/// payload is read: 400 on a channel nobody emits through the gateway, 403
/// by a principal whose token does not carry the channel's role.
fn admit(principal: &Principal, channel: &str, may_emit: MayEmit) -> Result<(), ApiError> {
    match may_emit {
        MayEmit::Anyone => Ok(()),
        MayEmit::Role(role) if principal.holds(role) => Ok(()),
        MayEmit::Role(role) => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            gateway_messages_messages_emit_forbidden(role, channel),
        )),
        MayEmit::Nobody => Err(ApiError::bad_request(
            gateway_messages_messages_not_emitted(channel),
        )),
    }
}

/// A request nobody subscribes to can never be answered: its operation's
/// failure is published at once, echoing the request's fields, so the caller
/// learns in milliseconds that the service that answers it is not connected.
async fn answer_unanswerable(
    plane: &dyn SignalPlane,
    channel: &str,
    failure_channel: &str,
    cid: &str,
    request: Value,
) -> Result<(), Unavailable> {
    let mut failure: Map<String, Value> = match request {
        Value::Object(fields) => fields,
        _ => Map::new(),
    };
    failure.remove("_userId");
    failure.remove("_roles");
    #[allow(
        clippy::expect_used,
        reason = "a CommandError is a code and a message, which serde_json always writes as an object"
    )]
    let refusal: Map<String, Value> = serde_json::to_value(CommandError {
        code: Some(CommandErrorCode::PeerUnavailable),
        message: gateway_messages_failures_peer_unavailable(channel),
        details: None,
    })
    .and_then(serde_json::from_value)
    .expect("a CommandError serializes as an object");
    failure.extend(refusal);
    metrics::record_unanswerable(channel);
    xynolog_logging::warn(
        "[bus UNANSWERABLE] synthesizing failure for an unsubscribed request",
        bus(json!({ "channel": channel, "failureChannel": failure_channel, "correlationId": cid })),
    );
    plane
        .ingest(
            failure_channel.to_owned(),
            Value::Object(failure),
            None,
            envelope(Some(cid)),
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::compose;
    use crate::signal::in_process::InProcessPlane;
    use crate::signal::{ClientSubscription, IngestReceipt, SharedTable, Subscription};
    use futures::FutureExt;
    use futures::future::BoxFuture;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use xynolog::identity::{agent_did, person_did};
    use xynolog::protocol_data::{BusRegistry, bus_registry, principals_roles};
    use xynolog::types::UserId;

    /// The in-process plane, which refuses its next publish as a plane whose
    /// broker went away does.
    struct RefusesNextPublish {
        inner: InProcessPlane,
        refuse: AtomicBool,
    }

    impl RefusesNextPublish {
        fn refused(&self) -> bool {
            self.refuse.swap(false, Ordering::SeqCst)
        }
    }

    impl SignalPlane for RefusesNextPublish {
        fn available(&self) -> bool {
            true
        }

        fn ingest(
            &self,
            channel: String,
            payload: Value,
            scope: Option<String>,
            meta: Option<Meta>,
        ) -> BoxFuture<'_, Result<IngestReceipt, Unavailable>> {
            if self.refused() {
                return async { Err(Unavailable) }.boxed();
            }
            self.inner.ingest(channel, payload, scope, meta)
        }

        fn ingest_request(
            &self,
            channel: String,
            payload: Value,
            scope: Option<String>,
            meta: Option<Meta>,
        ) -> BoxFuture<'_, Result<IngestReceipt, Unavailable>> {
            if self.refused() {
                return async { Err(Unavailable) }.boxed();
            }
            self.inner.ingest_request(channel, payload, scope, meta)
        }

        fn subscribe_client(
            &self,
            subscription: ClientSubscription,
        ) -> BoxFuture<'_, Result<Subscription, String>> {
            self.inner.subscribe_client(subscription)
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

    /// An emit as `emit` answers it once its body is read, under `key`.
    async fn send(
        composition: &Arc<Composition>,
        principal: &Principal,
        key: &str,
        request: Value,
    ) -> Response {
        let (owner, emitter) = (composition.clone(), principal.clone());
        composition
            .keys
            .answer(&principal.did, key, request, move |request| async move {
                carry_out(&owner, &emitter, request, opentelemetry::Context::new()).await
            })
            .await
    }

    #[tokio::test]
    async fn a_request_whose_publish_failed_is_published_when_sent_again_with_its_key() {
        let plane = Arc::new(RefusesNextPublish {
            inner: InProcessPlane::new(),
            refuse: AtomicBool::new(false),
        });
        let composition = Arc::new(compose(plane.clone()).await.expect("the plane composes"));
        let channel = "browse:kb-requested";
        let heard: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let ear = heard.clone();
        let _listening = plane
            .subscribe_client(ClientSubscription {
                global: vec![channel.to_owned()],
                scoped: Vec::new(),
                on_frame: Arc::new(move |frame| {
                    let cid = frame
                        .meta
                        .and_then(|meta| meta.get("correlationId").cloned());
                    ear.lock().expect("not poisoned").push(cid);
                }),
            })
            .await
            .expect("subscribed");
        let principal = holding(person_did(DOMAIN, "alice"), &[]);
        let request = json!({ "channel": channel, "payload": {}, "correlationId": "c-1", "clientId": "client-1" });

        plane.refuse.store(true, Ordering::SeqCst);
        let refused = send(&composition, &principal, "key-1", request.clone()).await;
        assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(heard.lock().expect("not poisoned").is_empty());

        let accepted = send(&composition, &principal, "key-1", request).await;
        assert_eq!(
            accepted.status(),
            StatusCode::ACCEPTED,
            "the claim was let go with the 503, so its id is no conflict"
        );
        assert_eq!(
            *heard.lock().expect("not poisoned"),
            vec![Some("c-1".to_owned())]
        );
    }

    const DOMAIN: &str = "example.org";

    /// A principal of `did` whose token carries `roles`: none is a token with
    /// no `roles` claim, as `roles_of` reads one.
    fn holding(did: String, roles: &[String]) -> Principal {
        Principal {
            did: UserId::new(did).expect("a DID"),
            email: None,
            name: None,
            image: None,
            domain: DOMAIN.to_owned(),
            roles: (!roles.is_empty()).then(|| roles.to_vec()),
        }
    }

    /// Protocol's printed tree, which `make test-rust` lays over images' `protocol/`.
    fn protocol() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../protocol")
    }

    fn registry() -> BusRegistry {
        bus_registry(&protocol()).expect("bus/registry.json is read as its type")
    }

    /// Who may emit a channel through `POST /bus/emit`, as the registry's
    /// table states it: read apart from the SDK's `MayEmit`, which the
    /// gateway reads.
    enum Stated {
        Anyone,
        Role(String),
        Nobody,
    }

    /// Every channel, with who may emit it as the registry's `mayEmit` says:
    /// each channel its lists name, each operation's result and failure (the
    /// role that lists it, or where none does the one `mayEmit.replies`
    /// names), and each in-process channel (nobody).
    fn decided(registry: &BusRegistry) -> Vec<(String, Stated)> {
        let may_emit = &registry.may_emit;
        let mut decided: Vec<(String, Stated)> = Vec::new();
        decided.extend(may_emit.anyone.iter().map(|c| (c.clone(), Stated::Anyone)));
        for listed in &may_emit.roles {
            decided.extend(
                listed
                    .channels
                    .iter()
                    .map(|c| (c.clone(), Stated::Role(listed.role.clone()))),
            );
        }
        decided.extend(may_emit.nobody.iter().map(|c| (c.clone(), Stated::Nobody)));
        for operation in &registry.operations {
            for reply in [&operation.result, &operation.failure] {
                let listed = may_emit
                    .roles
                    .iter()
                    .any(|listed| listed.channels.contains(reply));
                if !listed {
                    decided.push((reply.clone(), Stated::Role(may_emit.replies.clone())));
                }
            }
        }
        decided.extend(
            registry
                .in_process
                .channels
                .iter()
                .map(|c| (c.clone(), Stated::Nobody)),
        );
        decided
    }

    async fn answered(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("the answer's body is read");
        (
            status,
            serde_json::from_slice(&body).expect("the answer is JSON"),
        )
    }

    /// `principal`'s emit of an empty payload on `channel`, under a key of its
    /// own. Who may emit is decided before the payload is read, so a channel
    /// that admits its emitter publishes it or refuses the payload.
    async fn emit_on(
        composition: &Arc<Composition>,
        principal: &Principal,
        channel: &str,
    ) -> (StatusCode, Value) {
        let key = uuid::Uuid::new_v4().to_string();
        let request = json!({ "channel": channel, "payload": {} });
        answered(send(composition, principal, &key, request).await).await
    }

    /// Not refused for who sent it: published, or refused for its payload.
    fn admitted(what: &str, channel: &str, (status, body): &(StatusCode, Value)) {
        let payload_refused = gateway_messages_messages_invalid_payload(channel, "");
        let for_its_payload = *status == StatusCode::BAD_REQUEST
            && body["error"]
                .as_str()
                .is_some_and(|error| error.starts_with(&payload_refused));
        assert!(
            *status == StatusCode::ACCEPTED || for_its_payload,
            "{what}: refused for who sent it: {status} {body}"
        );
    }

    fn forbidden(what: &str, channel: &str, role: &str, (status, body): &(StatusCode, Value)) {
        assert_eq!(*status, StatusCode::FORBIDDEN, "{what}: {body}");
        assert_eq!(
            body["error"],
            json!(gateway_messages_messages_emit_forbidden(role, channel)),
            "{what}"
        );
    }

    fn not_emitted(what: &str, channel: &str, (status, body): &(StatusCode, Value)) {
        assert_eq!(*status, StatusCode::BAD_REQUEST, "{what}: {body}");
        assert_eq!(
            body["error"],
            json!(gateway_messages_messages_not_emitted(channel)),
            "{what}"
        );
    }

    /// RBAC.md § Who may emit a channel: an emit by a principal its channel
    /// does not admit is refused before its payload is read, 403 without the
    /// channel's role and 400 on a channel nobody may emit; a principal the
    /// channel admits is not refused for who it is.
    #[tokio::test]
    async fn an_emit_is_refused_by_a_principal_its_channel_does_not_admit() {
        let composition = Arc::new(
            compose(Arc::new(InProcessPlane::new()))
                .await
                .expect("the plane composes"),
        );
        let every_role: Vec<String> = principals_roles(&protocol())
            .expect("principals/roles.json is read as its type")
            .roles
            .into_iter()
            .map(|r| r.role)
            .collect();
        let person = holding(person_did(DOMAIN, "emitter"), &[]);
        let unroled = holding(agent_did(DOMAIN, "holds-no-role"), &[]);
        let every = holding(agent_did(DOMAIN, "holds-every-role"), &every_role);
        let decided = decided(&registry());
        assert!(
            !decided.is_empty(),
            "bus/registry.json's mayEmit decides no channel"
        );
        for (channel, stated) in decided {
            match stated {
                Stated::Anyone => admitted(
                    &format!("{channel}, by a person"),
                    &channel,
                    &emit_on(&composition, &person, &channel).await,
                ),
                Stated::Role(role) => {
                    forbidden(
                        &format!("{channel}, by a person"),
                        &channel,
                        &role,
                        &emit_on(&composition, &person, &channel).await,
                    );
                    forbidden(
                        &format!("{channel}, by an agent holding no role"),
                        &channel,
                        &role,
                        &emit_on(&composition, &unroled, &channel).await,
                    );
                    let others: Vec<String> = every_role
                        .iter()
                        .filter(|other| **other != role)
                        .cloned()
                        .collect();
                    let lacking =
                        holding(agent_did(DOMAIN, &format!("holds-all-but-{role}")), &others);
                    forbidden(
                        &format!("{channel}, by an agent holding every role but {role}"),
                        &channel,
                        &role,
                        &emit_on(&composition, &lacking, &channel).await,
                    );
                    let holder = holding(
                        agent_did(DOMAIN, &format!("holds-{role}")),
                        std::slice::from_ref(&role),
                    );
                    admitted(
                        &format!("{channel}, by an agent holding {role}"),
                        &channel,
                        &emit_on(&composition, &holder, &channel).await,
                    );
                }
                Stated::Nobody => {
                    not_emitted(
                        &format!("{channel}, by a person"),
                        &channel,
                        &emit_on(&composition, &person, &channel).await,
                    );
                    not_emitted(
                        &format!("{channel}, by an agent holding every role"),
                        &channel,
                        &emit_on(&composition, &every, &channel).await,
                    );
                }
            }
        }
    }

    /// RBAC.md § Who may emit a channel: a 403 holds no `Idempotency-Key`, so
    /// once its principal holds the role, the same emit under the same key is
    /// carried out afresh, not refused again for who sent it.
    #[tokio::test]
    async fn a_403_holds_no_key() {
        let composition = Arc::new(
            compose(Arc::new(InProcessPlane::new()))
                .await
                .expect("the plane composes"),
        );
        let (role, channel) = registry()
            .may_emit
            .roles
            .into_iter()
            .find_map(|listed| {
                let channel = listed.channels.into_iter().next()?;
                Some((listed.role, channel))
            })
            .expect("bus/registry.json's mayEmit names no role with a channel");
        let request = json!({ "channel": channel, "payload": {} });
        let did = agent_did(DOMAIN, "granted-later");

        let before = holding(did.clone(), &[]);
        forbidden(
            "the emit before the grant",
            &channel,
            &role,
            &answered(send(&composition, &before, "key-1", request.clone()).await).await,
        );
        let after = holding(did, std::slice::from_ref(&role));
        admitted(
            "the same emit under the same key, after the grant",
            &channel,
            &answered(send(&composition, &after, "key-1", request).await).await,
        );
    }
}
