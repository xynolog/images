//! The Archivist on the bus: the channels it answers, a reply to each
//! request, and every appended event published as a fact.
//!
//! The rosters and the dispatch name each channel by its type, which exists
//! only for a channel the bus registry declares.

use crate::archivist::{Archivist, Refusal};
use crate::{browse, commands, conversations};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc::UnboundedReceiver;
use xynolog::bus::operation;
use xynolog::channels::{
    BindUpdateBody, BrowseAnnotationHistoryRequested, BrowseAnnotationRequested,
    BrowseConversationsRequested, BrowseDirectoryRequested, BrowseEnginesRequested,
    BrowseEntityTypesRequested, BrowseEventsRequested, BrowseKbRequested, BrowseProfilesRequested,
    BrowseResourceRequested, BrowseResourcesRequested, BrowseTagSchemasRequested, Channel,
    ConversationCallTools, ConversationEndRun, ConversationReturnTool, ConversationStartRun,
    FrameAddEntityType, FrameAddTagSchema, JobAssign, JobComplete, JobConclude, JobFail, JobStart,
    MarkArchive, MarkBodyUpdateFailed, MarkCommit, MarkCommitOk, MarkCreateRequest, MarkDelete,
    MarkNameConversation, MarkUnarchive, MarkUpdateBody, MarkUpdateEntityTypes, PrincipalProfile,
    SmeltSettled, YieldAddTurn, YieldCloneCreate, YieldClonePersist, YieldCloneResourceRequested,
    YieldCloneTokenRequested, YieldCreate, YieldUpdate,
};
use xynolog::errors::TransportError;
use xynolog::service_texts::{
    archivist_messages_unsent_not_sent, archivist_messages_unsent_too_large,
};
use xynolog::transport::{Frame, Frames, Transport};
use xynolog::types::Envelope;
use xynolog::types::{BrowseDirectoryFailed, CommandError, ResourceId};
use xynolog_archivist_record::{Object, ids};

/// The commands: each channel's frames are handled one at a time, in the
/// order they arrive.
pub const COMMANDS: [&str; 26] = [
    YieldCreate::NAME,
    YieldClonePersist::NAME,
    YieldUpdate::NAME,
    YieldCloneCreate::NAME,
    MarkCreateRequest::NAME,
    MarkCommit::NAME,
    MarkDelete::NAME,
    MarkUpdateBody::NAME,
    BindUpdateBody::NAME,
    MarkArchive::NAME,
    MarkUnarchive::NAME,
    MarkUpdateEntityTypes::NAME,
    FrameAddEntityType::NAME,
    FrameAddTagSchema::NAME,
    PrincipalProfile::NAME,
    JobStart::NAME,
    JobAssign::NAME,
    JobComplete::NAME,
    JobFail::NAME,
    JobConclude::NAME,
    YieldAddTurn::NAME,
    MarkNameConversation::NAME,
    ConversationStartRun::NAME,
    ConversationCallTools::NAME,
    ConversationReturnTool::NAME,
    ConversationEndRun::NAME,
];

/// The reads, and the Smelter's signal: answered as they arrive, in no
/// particular order.
pub const READS: [&str; 15] = [
    BrowseResourceRequested::NAME,
    BrowseResourcesRequested::NAME,
    BrowseConversationsRequested::NAME,
    BrowseAnnotationRequested::NAME,
    BrowseAnnotationHistoryRequested::NAME,
    BrowseEventsRequested::NAME,
    BrowseEntityTypesRequested::NAME,
    BrowseTagSchemasRequested::NAME,
    BrowseEnginesRequested::NAME,
    BrowseProfilesRequested::NAME,
    BrowseKbRequested::NAME,
    BrowseDirectoryRequested::NAME,
    YieldCloneTokenRequested::NAME,
    YieldCloneResourceRequested::NAME,
    SmeltSettled::NAME,
];

/// A reply: the channel it goes on, and what it carries.
pub struct Reply {
    pub channel: &'static str,
    pub payload: Value,
}

/// `reply`, as the payload of the frame that carries it.
fn payload_of(reply: &impl Serialize) -> Value {
    serde_json::to_value(reply).expect("a reply payload's type serializes")
}

/// What was answered, as its channel's payload.
fn replied(answered: Result<impl Serialize, Refusal>) -> Result<Value, Refusal> {
    answered.map(|reply| payload_of(&reply))
}

fn refused(refusal: Refusal) -> Value {
    payload_of(&CommandError {
        code: refusal.code,
        ..CommandError::new(refusal.message)
    })
}

/// Handle one frame, and answer what is to be sent back, if anything.
pub async fn handle(archivist: &Archivist, channel: &str, payload: &Object) -> Option<Reply> {
    // The channels that are no operation's request.
    match channel {
        SmeltSettled::NAME => {
            if let (Some(resource), Some(checksum)) = (
                payload.get("resourceId").and_then(Value::as_str),
                payload.get("contentChecksum").and_then(Value::as_str),
            ) {
                archivist.smelt.settle(resource, checksum);
            }
            return None;
        }
        MarkUpdateBody::NAME => {
            return match commands::mark_update_body(archivist, payload).await {
                Ok(()) => None,
                Err(refusal) => Some(Reply {
                    channel: MarkBodyUpdateFailed::NAME,
                    payload: refused(refusal),
                }),
            };
        }
        PrincipalProfile::NAME
        | JobStart::NAME
        | JobAssign::NAME
        | JobComplete::NAME
        | JobFail::NAME
        | JobConclude::NAME => {
            let outcome = match channel {
                PrincipalProfile::NAME => commands::principal_profile(archivist, payload).await,
                JobConclude::NAME => commands::job_conclude(archivist, payload).await,
                _ => commands::job(archivist, channel, payload).await,
            };
            if let Err(refusal) = outcome {
                xynolog_logging::error(
                    "A command was not recorded",
                    json!({ "component": "stower", "channel": channel, "error": refusal.message }),
                );
            }
            return None;
        }
        _ => {}
    }

    let operation = operation(channel)?;
    if channel == BrowseDirectoryRequested::NAME {
        return Some(match browse::directory(archivist, payload).await {
            Ok(listed) => Reply {
                channel: operation.result,
                payload: payload_of(&listed),
            },
            Err(failed) => Reply {
                channel: operation.failure,
                payload: payload_of(&failed),
            },
        });
    }
    // Those that take a file into the record.
    let _held = match channel {
        YieldCreate::NAME
        | YieldClonePersist::NAME
        | YieldUpdate::NAME
        | YieldCloneCreate::NAME => {
            let named = archivist.hold_named(payload).await;
            Some((named, archivist.files.read().await))
        }
        _ => None,
    };
    let answered = match channel {
        YieldCreate::NAME => {
            replied(commands::yield_create(archivist, payload, &ids::mint()).await)
        }
        YieldClonePersist::NAME => replied(commands::yield_clone_persist(archivist, payload).await),
        YieldUpdate::NAME => replied(commands::yield_update(archivist, payload).await),
        YieldCloneCreate::NAME => {
            replied(commands::clone_create(archivist, payload, &ids::mint()).await)
        }
        YieldCloneTokenRequested::NAME => replied(commands::clone_token(archivist, payload).await),
        YieldCloneResourceRequested::NAME => {
            replied(commands::clone_resource(archivist, payload).await)
        }
        MarkCreateRequest::NAME => replied(commands::mark_create_request(archivist, payload).await),
        MarkCommit::NAME => replied(commands::mark_commit(archivist, payload).await),
        MarkDelete::NAME => replied(commands::mark_delete(archivist, payload).await),
        BindUpdateBody::NAME => replied(commands::bind_update_body(archivist, payload).await),
        MarkArchive::NAME => replied(commands::mark_archive(archivist, payload).await),
        MarkUnarchive::NAME => replied(commands::mark_unarchive(archivist, payload).await),
        MarkUpdateEntityTypes::NAME => {
            replied(commands::mark_update_entity_types(archivist, payload).await)
        }
        FrameAddEntityType::NAME => {
            replied(commands::frame_add_entity_type(archivist, payload).await)
        }
        FrameAddTagSchema::NAME => {
            replied(commands::frame_add_tag_schema(archivist, payload).await)
        }
        YieldAddTurn::NAME => replied(conversations::add_turn(archivist, payload).await),
        MarkNameConversation::NAME => replied(conversations::name(archivist, payload).await),
        ConversationStartRun::NAME => replied(conversations::start_run(archivist, payload).await),
        ConversationCallTools::NAME => replied(conversations::call_tools(archivist, payload).await),
        ConversationReturnTool::NAME => {
            replied(conversations::return_tool(archivist, payload).await)
        }
        ConversationEndRun::NAME => replied(conversations::end_run(archivist, payload).await),
        BrowseResourceRequested::NAME => replied(browse::resource(archivist, payload).await),
        BrowseResourcesRequested::NAME => replied(browse::resources(archivist, payload).await),
        BrowseConversationsRequested::NAME => {
            replied(browse::conversations(archivist, payload).await)
        }
        BrowseAnnotationRequested::NAME => replied(browse::annotation(archivist, payload).await),
        BrowseAnnotationHistoryRequested::NAME => {
            replied(browse::annotation_history(archivist, payload).await)
        }
        BrowseEventsRequested::NAME => replied(browse::events(archivist, payload).await),
        BrowseEntityTypesRequested::NAME => replied(browse::entity_types(archivist, payload).await),
        BrowseTagSchemasRequested::NAME => replied(browse::tag_schemas(archivist, payload).await),
        BrowseEnginesRequested::NAME => replied(browse::engines(archivist, payload).await),
        BrowseProfilesRequested::NAME => replied(browse::profiles(archivist, payload).await),
        BrowseKbRequested::NAME => replied(browse::knowledge_base(archivist, payload).await),
        _ => return None,
    };
    Some(match answered {
        Ok(payload) => Reply {
            channel: operation.result,
            payload,
        },
        Err(refusal) => Reply {
            channel: operation.failure,
            payload: refused(refusal),
        },
    })
}

/// Why a reply was not sent.
enum Unsent {
    /// Its JSON is of `bytes`, more than the `largest` the gateway takes.
    TooLarge { bytes: usize, largest: usize },
    /// The transport gave up on it, for this reason.
    GivenUp(String),
}

impl Unsent {
    fn message(&self) -> String {
        match self {
            Unsent::TooLarge { bytes, largest } => {
                archivist_messages_unsent_too_large(&bytes.to_string(), &largest.to_string())
            }
            Unsent::GivenUp(reason) => archivist_messages_unsent_not_sent(reason),
        }
    }
}

/// What a requester is told when the answer to its request, on `replied`, was
/// not sent, and `why`: on the operation's failure channel, so it fails at
/// once rather than when it stops waiting. None for a reply that is not the
/// operation's result: a failure that could not be sent is not answered again.
/// None for a batch of annotations whose answer the transport gave up on: it
/// is recorded, where the failure channel would say that it was refused, and
/// whoever hears nothing of it sends it again.
fn unsent(channel: &str, request: &Object, replied: &str, why: &Unsent) -> Option<Reply> {
    let operation = operation(channel)?;
    if replied != operation.result
        || (replied == MarkCommitOk::NAME && matches!(why, Unsent::GivenUp(_)))
    {
        return None;
    }
    let message = why.message();
    let payload = match channel {
        BrowseDirectoryRequested::NAME => payload_of(&BrowseDirectoryFailed {
            code: None,
            message,
            details: None,
            path: request
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }),
        _ => payload_of(&CommandError::new(message)),
    };
    Some(Reply {
        channel: operation.failure,
        payload,
    })
}

async fn send(
    transport: &dyn Transport,
    reply: Reply,
    envelope: Envelope,
) -> Result<(), TransportError> {
    let Value::Object(payload) = reply.payload else {
        return Ok(());
    };
    transport
        .emit(reply.channel, payload, envelope)
        .await
        .map(|_| ())
}

async fn answer(archivist: &Archivist, transport: &dyn Transport, frame: Frame) {
    let trace = frame.trace.clone();
    xynolog::trace::continuing(trace.as_ref(), async {
        let Some(reply) = handle(archivist, &frame.bus_frame.channel, &frame.bus_frame.payload).await else {
            return;
        };
        let envelope = Envelope {
            correlation_id: frame.bus_frame.correlation_id.clone(),
            scope: None,
        };
        let channel = reply.channel;
        let largest = archivist.largest_bus_message;
        let bytes = xynolog::json_number::to_string(&reply.payload)
            .expect("a JSON value holds only finite numbers")
            .len();
        let why = if bytes > largest {
            Unsent::TooLarge { bytes, largest }
        } else {
            match send(transport, reply, envelope.clone()).await {
                Ok(()) => return,
                Err(error) => Unsent::GivenUp(error.to_string()),
            }
        };
        xynolog_logging::error(
            "A reply was not sent",
            json!({ "component": "archivist", "channel": channel, "correlationId": frame.bus_frame.correlation_id, "error": why.message() }),
        );
        if let Some(told) = unsent(&frame.bus_frame.channel, &frame.bus_frame.payload, channel, &why)
            && let Err(error) = send(transport, told, envelope).await
        {
            xynolog_logging::error(
                "Nor was the failure that says so",
                json!({ "component": "archivist", "channel": channel, "correlationId": frame.bus_frame.correlation_id, "error": error.to_string() }),
            );
        }
    })
    .await
}

async fn next(frames: &mut Frames, channel: &str) -> Option<Frame> {
    loop {
        match frames.next().await? {
            Ok(Ok(frame)) => return Some(frame),
            Ok(Err(refusal)) => xynolog_logging::error(
                "A frame refused",
                json!({ "component": "archivist", "channel": channel, "member": refusal.member, "reason": refusal.reason.as_str() }),
            ),
            Err(lagged) => xynolog_logging::error(
                "Frames missed",
                json!({ "component": "archivist", "channel": channel, "missed": lagged.0 }),
            ),
        }
    }
}

/// Answer `channel`'s frames one at a time, in the order they arrive.
pub fn in_order(
    archivist: Arc<Archivist>,
    transport: Arc<dyn Transport>,
    channel: &'static str,
    mut frames: Frames,
) {
    tokio::spawn(async move {
        while let Some(frame) = next(&mut frames, channel).await {
            answer(&archivist, transport.as_ref(), frame).await;
        }
    });
}

/// Answer `channel`'s frames as they arrive.
pub fn as_they_arrive(
    archivist: Arc<Archivist>,
    transport: Arc<dyn Transport>,
    channel: &'static str,
    mut frames: Frames,
) {
    tokio::spawn(async move {
        while let Some(frame) = next(&mut frames, channel).await {
            let (archivist, transport) = (archivist.clone(), transport.clone());
            tokio::spawn(async move { answer(&archivist, transport.as_ref(), frame).await });
        }
    });
}

/// Publish every appended event, one at a time in the order appended: with
/// no scope, and, for a resource's event, scoped to its resource. A publish
/// that fails is logged, and the services that follow the facts catch up
/// from the log.
pub fn publish_facts(
    archivist: Arc<Archivist>,
    transport: Arc<dyn Transport>,
    mut facts: UnboundedReceiver<Object>,
) {
    tokio::spawn(async move {
        while let Some(event) = facts.recv().await {
            let kind = event
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let resource = event
                .get("resourceId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let scope = resource.as_deref().and_then(|id| ResourceId::new(id).ok());
            let unscoped = transport.emit(&kind, event.clone(), Envelope::default());
            let outcomes = match scope {
                Some(scope) => {
                    let scoped = transport.emit(
                        &kind,
                        event.clone(),
                        Envelope {
                            correlation_id: None,
                            scope: Some(scope),
                        },
                    );
                    let (a, b) = tokio::join!(unscoped, scoped);
                    vec![a, b]
                }
                None => vec![unscoped.await],
            };
            for error in outcomes.into_iter().filter_map(Result::err) {
                xynolog_logging::error(
                    "Fact publish failed — projectors will heal on their next catch-up",
                    json!({
                        "component": "archivist", "type": kind, "resourceId": resource,
                        "sequenceNumber": event["metadata"]["sequenceNumber"], "error": error.to_string(),
                    }),
                );
            }
            archivist.unpublished.fetch_sub(1, Ordering::SeqCst);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{Unsent, unsent};
    use xynolog::channels::{Channel, MarkCommit, MarkCommitOk, MarkDelete, MarkDeleteOk};
    use xynolog_archivist_record::Object;

    /// The one that is sent again is the batch. Whoever sent anything else is told at once, and so is whoever sent a
    /// batch whose answer is too large, since the next would be as large.
    #[test]
    fn an_answer_that_was_not_sent_is_a_failure_but_that_of_a_batch_the_transport_gave_up_on() {
        let given_up = Unsent::GivenUp("the gateway is gone".to_owned());
        let too_large = Unsent::TooLarge {
            bytes: 2,
            largest: 1,
        };
        for (channel, replied, why, told) in [
            (MarkCommit::NAME, MarkCommitOk::NAME, &given_up, None),
            (
                MarkCommit::NAME,
                MarkCommitOk::NAME,
                &too_large,
                Some("mark:commit-failed"),
            ),
            (
                MarkDelete::NAME,
                MarkDeleteOk::NAME,
                &given_up,
                Some("mark:delete-failed"),
            ),
        ] {
            let reply = unsent(channel, &Object::new(), replied, why);
            assert_eq!(
                reply.map(|reply| reply.channel),
                told,
                "{channel}: {}",
                why.message()
            );
        }
    }
}
