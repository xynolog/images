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
//! it.
//!
//! The request is one of the bus's limits operations, one for each service
//! that holds a key: the Worker answers `job:limits-requested`, and the
//! Librarian `gather:limits-requested` and `match:limits-requested`.

use xynolog::bus::Bus;
use xynolog::channels::{Channel, Request, Unscoped};
use xynolog::errors::BusRequestError;
use xynolog::types::{InferenceLimitsRequest, InferenceLimitsResult};

use crate::client::InferenceClient;

/// Answer every request of the operation `R` that `bus` delivers with the
/// limits of `clients`, for as long as this is awaited.
///
/// Each request is answered once, as `Bus::answer` answers one: on the
/// operation's result channel, with the request's correlation id, in the
/// trace it was sent under. Each is answered as its own report is made, so a
/// provider that is slow to one request holds up no other. Each distinct
/// engine among `clients` is reported once, in the order given, and one
/// whose limits are not learned within a second and a half is left out.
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
    C: InferenceClient,
{
    let _ = (bus, clients);
    todo!()
}
