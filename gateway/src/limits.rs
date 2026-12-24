//! What the gateway reads from the spec for itself: the limits its routes
//! enforce (each operation's `x-xynolog-limits`, `maxItems`, and how long an
//! `Idempotency-Key` may be), how long a connection waits for a request (the
//! document's `x-xynolog-limits`), the timings of its issuer's key set (the
//! bearer scheme's `x-xynolog-limits`), and what each operation that takes
//! JSON accepts.

use serde_json::Value;
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::OnceLock;
use xynolog_core::spec::{Spec, spec};

/// What an operation that takes JSON accepts: the component schema its body
/// must match, and its `x-xynolog-limits.maxBodyBytes`.
#[derive(Debug)]
pub struct JsonBody {
    pub schema: String,
    pub max_bytes: usize,
}

/// The limits the spec states: each operation's `x-xynolog-limits`, the
/// document's, the bearer scheme's, `maxItems`, and the length of each
/// operation's `Idempotency-Key`.
#[derive(Debug)]
pub struct Limits {
    pub request_head_seconds: u64,
    pub idle_connection_seconds: u64,
    pub key_set_max_age_seconds: u64,
    pub key_refetch_cooldown_seconds: u64,
    pub key_fetch_deadline_seconds: u64,
    pub heartbeat_seconds: u64,
    pub reply_retention_seconds: u64,
    pub pending_write_bytes: usize,
    pub replay_buffer_events: usize,
    pub claim_seconds: u64,
    pub idempotency_seconds: u64,
    /// The characters `POST /bus/emit`'s `Idempotency-Key` may have.
    pub emit_key_length: RangeInclusive<usize>,
    /// The characters `POST /resources`' `Idempotency-Key` may have.
    pub upload_key_length: RangeInclusive<usize>,
    /// The characters `POST /resources/{id}/representations`'
    /// `Idempotency-Key` may have.
    pub representation_key_length: RangeInclusive<usize>,
    pub pending_replies_max: usize,
    pub scoped_max: usize,
    pub streams_per_principal: PrincipalLimit<u64>,
    pub emits_per_principal: PrincipalLimit<EmitRate>,
    pub refusals: RefusalLimit,
}

/// What one holder may have refused (the bearer scheme's `x-xynolog-limits`):
/// `burst` at once, `per_second` after, and how many holders are counted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefusalLimit {
    pub per_second: u64,
    pub burst: u64,
    pub holders: usize,
}

/// A limit on a principal: a baseline, and a coefficient per role (`None`:
/// unlimited). Human or agent makes no difference; only a role does.
#[derive(Debug)]
pub struct PrincipalLimit<C> {
    baseline: C,
    roles: HashMap<String, Option<C>>,
}

/// An emit bucket's coefficient: its refill rate and its depth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmitRate {
    pub per_second: u64,
    pub burst: u64,
}

/// A coefficient that can be compared for generosity.
pub trait Coefficient: Copy {
    fn most_generous(self, other: Self) -> Self;
}

impl Coefficient for u64 {
    fn most_generous(self, other: Self) -> Self {
        self.max(other)
    }
}

impl Coefficient for EmitRate {
    fn most_generous(self, other: Self) -> Self {
        EmitRate {
            per_second: self.per_second.max(other.per_second),
            burst: self.burst.max(other.burst),
        }
    }
}

impl<C: Coefficient> PrincipalLimit<C> {
    /// The coefficient for a principal holding `roles`, `None` when unlimited:
    /// the baseline when it holds none the limit names, else the most
    /// generous of the ones it holds.
    pub fn for_roles(&self, roles: &[String]) -> Option<C> {
        let mut held = roles.iter().filter_map(|role| self.roles.get(role));
        let Some(first) = held.next() else {
            return Some(self.baseline);
        };
        held.fold(*first, |best, next| match (best, *next) {
            (Some(best), Some(next)) => Some(best.most_generous(next)),
            _ => None,
        })
    }
}

struct Gateway {
    limits: Limits,
    /// "METHOD path" → what that operation's JSON body must be.
    json_bodies: HashMap<String, JsonBody>,
}

static GATEWAY: OnceLock<Gateway> = OnceLock::new();

/// Read once from the embedded spec, which was checked when the gateway was built.
#[allow(
    clippy::panic,
    reason = "the spec is compiled into the binary, and boot reads the limits before the gateway listens: a spec they cannot be read from stops it at boot, never while it serves"
)]
fn gateway() -> &'static Gateway {
    GATEWAY.get_or_init(|| {
        let document = &spec().document;
        let read = || -> Result<Gateway, String> {
            Ok(Gateway {
                limits: Limits::of(document)?,
                json_bodies: JsonBody::of_each(document)?,
            })
        };
        read().unwrap_or_else(|e| panic!("the embedded spec: {e}"))
    })
}

pub fn limits() -> &'static Limits {
    &gateway().limits
}

/// What `operation` ("POST /bus/emit") accepts as its JSON body, if it takes one.
pub fn json_body(operation: &str) -> Option<&'static JsonBody> {
    gateway().json_bodies.get(operation)
}

impl JsonBody {
    /// Every operation in `document` that takes a JSON body.
    fn of_each(document: &Value) -> Result<HashMap<String, JsonBody>, String> {
        let mut out = HashMap::new();
        for (method, path) in Spec::operations_of(document) {
            let Some(op) = document
                .get("paths")
                .and_then(|paths| paths.get(&path))
                .and_then(|item| item.get(method.to_lowercase()))
            else {
                continue;
            };
            let Some(json) = op
                .get("requestBody")
                .and_then(|body| body.get("content"))
                .and_then(|content| content.get("application/json"))
            else {
                continue;
            };
            let operation = format!("{method} {path}");
            let schema = json
                .pointer("/schema/$ref")
                .and_then(Value::as_str)
                .and_then(|r| r.strip_prefix("#/components/schemas/"))
                .ok_or_else(|| format!("{operation}'s JSON body is not a component schema"))?;
            let max_bytes = op
                .pointer("/x-xynolog-limits/maxBodyBytes")
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("{operation} states no x-xynolog-limits.maxBodyBytes"))?;
            out.insert(
                operation,
                JsonBody {
                    schema: schema.to_owned(),
                    max_bytes: max_bytes as usize,
                },
            );
        }
        Ok(out)
    }
}

impl<C> PrincipalLimit<C> {
    fn parse(limit: &Value, coefficient: impl Fn(&Value) -> Option<C>) -> Result<Self, String> {
        let baseline = limit
            .get("baseline")
            .and_then(&coefficient)
            .ok_or_else(|| format!("a principal limit's baseline is malformed: {limit}"))?;
        let mut roles = HashMap::new();
        if let Some(named) = limit.get("roles").and_then(Value::as_object) {
            for (role, value) in named {
                let parsed = if value == "unlimited" {
                    None
                } else {
                    Some(coefficient(value).ok_or_else(|| {
                        format!("a principal limit's coefficient for {role} is malformed: {value}")
                    })?)
                };
                roles.insert(role.clone(), parsed);
            }
        }
        Ok(PrincipalLimit { baseline, roles })
    }
}

impl Limits {
    fn of(document: &Value) -> Result<Limits, String> {
        // A path carries `/`, so it is looked up by name, not by JSON Pointer.
        let operation = |path: &str, method: &str| {
            document
                .get("paths")
                .and_then(|paths| paths.get(path))
                .and_then(|item| item.get(method))
        };
        let operation_limit = |path: &str, method: &str, key: &str| {
            operation(path, method)
                .and_then(|op| op.get("x-xynolog-limits"))
                .and_then(|limits| limits.get(key))
        };
        let limit = |path: &str, method: &str, key: &str| -> Result<u64, String> {
            operation_limit(path, method, key)
                .and_then(Value::as_u64)
                .ok_or_else(|| {
                    format!(
                        "{} {path} states no x-xynolog-limits.{key}",
                        method.to_uppercase()
                    )
                })
        };
        let principal = |path: &str, method: &str, key: &str| -> Result<&Value, String> {
            operation_limit(path, method, key)
                .filter(|limit| limit.get("baseline").is_some_and(|b| !b.is_null()))
                .ok_or_else(|| {
                    format!(
                        "{} {path} states no x-xynolog-limits.{key} baseline",
                        method.to_uppercase()
                    )
                })
        };
        let max_items = |property: &str| -> Result<usize, String> {
            document
                .pointer("/components/schemas/BusSubscribeRequest/properties")
                .and_then(|properties| properties.get(property))
                .and_then(|schema| schema.get("maxItems"))
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .ok_or_else(|| format!("BusSubscribeRequest.{property} states no maxItems"))
        };
        let document_limit = |key: &str| -> Result<u64, String> {
            document
                .get("x-xynolog-limits")
                .and_then(|limits| limits.get(key))
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("the document states no x-xynolog-limits.{key}"))
        };
        let key_length = |path: &str| -> Result<RangeInclusive<usize>, String> {
            let schema = operation(path, "post")
                .and_then(|op| op.get("parameters"))
                .and_then(Value::as_array)
                .and_then(|parameters| {
                    parameters.iter().find(|p| {
                        p.get("in").is_some_and(|v| v == "header")
                            && p.get("name").is_some_and(|v| v == "Idempotency-Key")
                    })
                })
                .and_then(|parameter| parameter.get("schema"))
                .ok_or_else(|| format!("POST {path} declares no Idempotency-Key header"))?;
            let length = |bound: &str| schema.get(bound).and_then(Value::as_u64);
            match (length("minLength"), length("maxLength")) {
                (Some(min), Some(max)) => Ok(min as usize..=max as usize),
                _ => Err(format!(
                    "POST {path}'s Idempotency-Key states no minLength and maxLength"
                )),
            }
        };
        let key_set = |key: &str| -> Result<u64, String> {
            document
                .pointer("/components/securitySchemes/bearerAuth/x-xynolog-limits")
                .and_then(|limits| limits.get(key))
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("the bearerAuth scheme states no x-xynolog-limits.{key}"))
        };
        Ok(Limits {
            request_head_seconds: document_limit("requestHeadSeconds")?,
            idle_connection_seconds: document_limit("idleConnectionSeconds")?,
            key_set_max_age_seconds: key_set("keySetMaxAgeSeconds")?,
            key_refetch_cooldown_seconds: key_set("keyRefetchCooldownSeconds")?,
            key_fetch_deadline_seconds: key_set("keyFetchDeadlineSeconds")?,
            heartbeat_seconds: limit("/bus/subscribe", "post", "heartbeatSeconds")?,
            reply_retention_seconds: limit("/bus/subscribe", "post", "replyRetentionSeconds")?,
            pending_write_bytes: limit("/bus/subscribe", "post", "pendingWriteBytes")? as usize,
            replay_buffer_events: limit("/bus/subscribe", "post", "replayBufferEvents")? as usize,
            claim_seconds: limit("/bus/emit", "post", "claimSeconds")?,
            idempotency_seconds: limit("/bus/emit", "post", "idempotencySeconds")?,
            emit_key_length: key_length("/bus/emit")?,
            upload_key_length: key_length("/resources")?,
            representation_key_length: key_length("/resources/{id}/representations")?,
            pending_replies_max: max_items("pendingReplies")?,
            scoped_max: max_items("scoped")?,
            streams_per_principal: PrincipalLimit::parse(
                principal("/bus/subscribe", "post", "streamsPerPrincipal")?,
                |v| v.as_u64(),
            )?,
            emits_per_principal: PrincipalLimit::parse(
                principal("/bus/emit", "post", "emitsPerPrincipal")?,
                |v| {
                    Some(EmitRate {
                        per_second: v.get("perSecond")?.as_u64()?,
                        burst: v.get("burst")?.as_u64()?,
                    })
                },
            )?,
            refusals: RefusalLimit {
                per_second: key_set("refusalsPerSecond")?,
                burst: key_set("refusalBurst")?,
                holders: key_set("refusalHolders")? as usize,
            },
        })
    }
}
