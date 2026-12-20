//! How a driver asks its provider over HTTP: the one client its requests
//! are sent with, and asking again for a request the provider refused or
//! left unanswered.
//!
//! Each driver states its own timeouts, what becomes of its connections, and
//! its own policy for asking again.
//! What is here holds no provider's numbers and words nothing. A driver sends
//! each asking and reads its answer itself, so an answer read as a stream is
//! read where it was asked for.

use std::error::Error;
use std::future::Future;
use std::time::Duration;

use reqwest::header::HeaderMap;
use reqwest::{Client, StatusCode};
use rustls::crypto::CryptoProvider;
use serde_json::Value;

/// How long a driver's requests may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// Making the connection.
    pub reach: Duration,
    /// Each read of an answer once the connection is made. `None` bounds
    /// none: the caller's own bound ends a request that is not answered.
    pub read: Option<Duration>,
}

/// What becomes of a driver's connections once the answer on each is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connections {
    /// Each is kept for the next request. One that dies unseen meanwhile
    /// fails the request sent on it, which its driver is to ask again.
    Kept,
    /// Each is closed, and the next request makes its own.
    Closed,
}

/// The client a driver sends its requests with, bounded by `timeouts`, with
/// its `connections` kept or closed. The address a document names is the
/// address asked: no proxy of the environment stands between, and no
/// redirect sends a prompt elsewhere.
///
/// Fails where the process can make no TLS connection: it installed no
/// crypto provider, or the machine has no certificates to trust.
pub fn client(
    timeouts: Timeouts,
    connections: Connections,
) -> Result<Client, Box<dyn Error + Send + Sync>> {
    // reqwest panics for it.
    if CryptoProvider::get_default().is_none() {
        return Err("no crypto provider is installed for the process".into());
    }
    let client = Client::builder()
        .connect_timeout(timeouts.reach)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none());
    let client = match timeouts.read {
        Some(read) => client.read_timeout(read),
        None => client,
    };
    let client = match connections {
        Connections::Kept => client,
        Connections::Closed => client.pool_max_idle_per_host(0),
    };
    Ok(client.build()?)
}

/// The words a provider refused a request in: the `error.message` of the
/// refusal's `body`, or the body as it was sent, where it states none.
pub(crate) fn refused_in(body: &[u8]) -> String {
    let stated: Option<Value> = serde_json::from_slice(body).ok();
    stated
        .as_ref()
        .and_then(|stated| stated["error"]["message"].as_str())
        .map_or_else(|| String::from_utf8_lossy(body).into_owned(), str::to_owned)
}

/// When a driver asks again for a request its provider refused, or left
/// unanswered.
#[derive(Debug, Clone, Copy)]
pub struct Again {
    /// The least wait before each asking again, in order: a request is
    /// asked once, and once more for each of these.
    pub waits: &'static [Duration],
    /// Whether a request the provider refused with this status is asked
    /// again.
    pub refused: fn(StatusCode) -> bool,
    /// Whether a request whose connection ended with no answer is asked
    /// again.
    pub unanswered: bool,
    /// The longest wait a refusal may state and still be waited. A refusal
    /// that states a longer one is not waited, and its request is not asked
    /// again.
    pub longest_stated: Duration,
}

/// How one asking of a request failed, as the driver that sent it read it.
#[derive(Debug)]
pub enum Failed<E> {
    /// The provider refused it with `status`. `headers` are the refusal's:
    /// they may state how long to wait before asking again.
    Refused {
        status: StatusCode,
        headers: HeaderMap,
        failure: E,
    },
    /// No answer came: no connection was made, or the one made ended
    /// unanswered.
    Unanswered(E),
    /// A failure no asking again mends.
    Final(E),
}

/// A wait a refusal stated, by the header that stated it, as it was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatedWait {
    /// `retry-after-ms`: in milliseconds.
    RetryAfterMs(String),
    /// `retry-after`: in seconds, or as a date.
    RetryAfter(String),
}

/// Why a request was given up: the failure of its last asking, and the
/// wait that asking's refusal stated where it was longer than any that is
/// waited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GaveUp<E> {
    pub failure: E,
    pub unwaited: Option<StatedWait>,
}

/// What `ask` answers, asked again as `again` says. A refusal that states
/// a wait is asked again after that wait, and any other after the least
/// wait `again` gives it. Nothing is said of the failures before an answer.
pub async fn answered<T, E, F>(again: &Again, mut ask: impl FnMut() -> F) -> Result<T, GaveUp<E>>
where
    F: Future<Output = Result<T, Failed<E>>>,
{
    let mut waits = again.waits.iter();
    loop {
        let (failure, asked_again, stated) = match ask().await {
            Ok(answer) => return Ok(answer),
            Err(Failed::Refused {
                status,
                headers,
                failure,
            }) => (failure, (again.refused)(status), stated_wait(&headers)),
            Err(Failed::Unanswered(failure)) => (failure, again.unanswered, None),
            Err(Failed::Final(failure)) => (failure, false, None),
        };
        let stated = match stated {
            // A wait stated longer than the longest is not waited, whatever else is so of the refusal.
            Some((said, wait)) if wait > again.longest_stated => {
                return Err(GaveUp {
                    failure,
                    unwaited: Some(said),
                });
            }
            Some((_, wait)) => Some(wait),
            None => None,
        };
        let least = match waits.next() {
            Some(least) if asked_again => *least,
            _ => {
                return Err(GaveUp {
                    failure,
                    unwaited: None,
                });
            }
        };
        tokio::time::sleep(stated.unwrap_or(least)).await;
    }
}

/// The wait `headers` state, as they state it, and how long it is:
/// `retry-after-ms` first, where it is a number of milliseconds, and then
/// `retry-after`, as a number of seconds or as a date. A date gone by is a
/// wait of none.
fn stated_wait(headers: &HeaderMap) -> Option<(StatedWait, Duration)> {
    let stated = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    if let Some(said) = stated("retry-after-ms")
        && let Some(milliseconds) = number(said)
    {
        return Some((
            StatedWait::RetryAfterMs(said.to_owned()),
            seconds(milliseconds / 1000.0),
        ));
    }
    let said = stated("retry-after")?;
    let wait = number(said).map(seconds).or_else(|| until(said))?;
    Some((StatedWait::RetryAfter(said.to_owned()), wait))
}

/// `text` as a number no less than none, or `None`.
fn number(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|number| *number >= 0.0)
}

/// A wait of `seconds`, and the longest there is for more seconds than a
/// wait holds.
fn seconds(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX)
}

/// The time from now until `date`, a date as a header states one, or
/// `None` where it is no date.
fn until(date: &str) -> Option<Duration> {
    let when = jiff::fmt::rfc2822::parse(date).ok()?.timestamp();
    let left = jiff::Timestamp::now().duration_until(when);
    Some(Duration::try_from(left).unwrap_or(Duration::ZERO))
}
