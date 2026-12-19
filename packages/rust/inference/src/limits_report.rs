//! The limits report: how a service that holds inference clients tells
//! everyone else what its engines can take.
//!
//! A service with a provider's key is the only one that can ask the provider
//! about a model. It answers a request for limits with the discovered limits
//! of its own engines, and a client reads them beside the knowledge base's
//! engines.
//!
//! Nothing is kept here. A client keeps the limits it learned, shares one
//! asking among the callers that ask at once, and forgets a failure, so a
//! provider that was down for a moment is asked again at the next report. A
//! report never fails and never waits long on a provider: an engine whose
//! limits could not be learned, or were not learned in time, is left out of
//! it, and said in the log.
//!
//! The request is one of the bus's limits operations, one for each service
//! that holds a key: the Worker answers `job:limits-requested`, and the
//! Librarian `gather:limits-requested` and `match:limits-requested`.

use futures::StreamExt;
use futures::future::join_all;
use futures::stream::FuturesUnordered;
use xynolog::bus::{Bus, HandlerError, StreamError};
use xynolog::channels::{Channel, Request, Unscoped};
use xynolog::errors::BusRequestError;
use xynolog::timing::INFERENCE_LIMITS_TIMEOUT;
use xynolog::types::{
    CommandError, Delivered, Engine, EngineLimits, FrameRefusal, InferenceLimits,
    InferenceLimitsRequest, InferenceLimitsResult, InferenceLimitsResultResponse,
};

use crate::client::InferenceClient;
use crate::said;

/// The limits of `engine`, as the wire carries them, asked of its `client`,
/// or `None` where they were not learned in time.
///
/// A discovery states no bound of its own that is as short as this one, and
/// without one a provider that hangs would hold every report. Nothing is
/// lost by not waiting: the client's asking goes on, and the next report has
/// what it learned.
async fn consult<C: InferenceClient>(engine: &Engine, client: &C) -> Option<InferenceLimits> {
    match tokio::time::timeout(INFERENCE_LIMITS_TIMEOUT, client.limits()).await {
        Ok(Ok(limits)) => Some(limits.wire),
        Ok(Err(unlearned)) => {
            said::limits_unlearned(engine, &unlearned).write();
            None
        }
        Err(_) => {
            said::limits_late(engine).write();
            None
        }
    }
}

/// The learned limits of each distinct engine among `clients`, in the order
/// given. The first client of an engine is the one asked.
async fn report<C: InferenceClient>(clients: &[C]) -> Vec<EngineLimits> {
    let mut distinct: Vec<(Engine, &C)> = Vec::new();
    for client in clients {
        let engine = Engine {
            provider: client.provider(),
            model: client.model_id().to_owned(),
        };
        if !distinct.iter().any(|(known, _)| *known == engine) {
            distinct.push((engine, client));
        }
    }
    let consulted = join_all(
        distinct
            .iter()
            .map(|(engine, client)| consult(engine, *client)),
    )
    .await;
    distinct
        .into_iter()
        .zip(consulted)
        .filter_map(|((engine, _), limits)| {
            Some(EngineLimits {
                engine,
                limits: limits?,
            })
        })
        .collect()
}

/// Answer one request with a report, as `Bus::answer` answers one.
async fn answer<R, C>(
    bus: &Bus,
    clients: &[C],
    asked: Result<Delivered<InferenceLimitsRequest>, FrameRefusal>,
) where
    R: Request<Payload = InferenceLimitsRequest>,
    R::Result: Channel<Payload = InferenceLimitsResult>,
    R::Failure: Channel<Payload = CommandError>,
    C: InferenceClient,
{
    let sent = bus
        .answer::<R, _>(asked, |_| async {
            Ok::<_, HandlerError>(InferenceLimitsResult {
                response: InferenceLimitsResultResponse {
                    limits: report(clients).await,
                },
            })
        })
        .await;
    // An answer that cannot be sent ends nothing: the next request is answered as this one was.
    if let Err(unsent) = sent {
        said::limits_unsent(R::NAME, &unsent).write();
    }
}

/// Answer every request of the operation `R` that `bus` delivers with the
/// limits of `clients`, for as long as this is awaited.
///
/// Each request is answered once, as `Bus::answer` answers one: on the
/// operation's result channel, with the request's correlation id, in the
/// trace it was sent under. Each is answered as its own report is made, so a
/// provider that is slow to one request holds up no other. Each distinct
/// engine among `clients` is reported once, in the order given, and one
/// whose limits are not learned within `INFERENCE_LIMITS_TIMEOUT` is left out. An
/// engine left out, an answer the bus does not take, and requests this fell
/// behind and never read, are said in the log.
///
/// It ends when the bus's frames end, once the answers under way are sent.
/// Dropped, it stops listening and ends the reports it was making.
///
/// # Errors
///
/// The bus's refusal to deliver `R`'s requests: its stream does not name
/// them.
pub async fn answer_limits_requests<R, C>(bus: &Bus, clients: &[C]) -> Result<(), BusRequestError>
where
    R: Request<Payload = InferenceLimitsRequest> + Unscoped,
    R::Result: Channel<Payload = InferenceLimitsResult>,
    R::Failure: Channel<Payload = CommandError>,
    C: InferenceClient,
{
    let mut requests = bus.frames::<R>()?;
    let mut answering = FuturesUnordered::new();
    loop {
        tokio::select! {
            asked = requests.next() => {
                let asked = match asked {
                    None => break,
                    Some(Ok(request)) => Ok(request),
                    Some(Err(StreamError::Refused(refusal))) => Err(*refusal),
                    // Which they were is not known here, and their askers' own waits end them.
                    Some(Err(StreamError::Lagged(missed))) => {
                        said::limits_missed(missed).write();
                        continue;
                    }
                };
                answering.push(answer::<R, C>(bus, clients, asked));
            }
            Some(()) = answering.next(), if !answering.is_empty() => {}
        }
    }
    while answering.next().await.is_some() {}
    Ok(())
}
