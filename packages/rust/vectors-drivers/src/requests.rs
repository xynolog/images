//! How a provider asked over HTTP is asked: a batch cut into requests, how
//! many are made at once, how long each may take, a busy provider asked
//! again, and the width of its vectors measured once.
//!
//! Every number is Protocol's `specs/src/embedding/requests.json`, read
//! through `xynolog_vectors::embedding::policy()`. Each driver makes one
//! `Asking` and asks everything through it, so the most requests made at
//! once holds across every caller of the provider: a bound kept by each call
//! would be multiplied by the calls made at once. It holds for this process
//! alone.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::{BoxFuture, FutureExt, Shared};
use futures::stream::{FuturesUnordered, StreamExt};
use reqwest::header::HeaderMap;
use reqwest::{Client, RequestBuilder};
use tokio::sync::Semaphore;
use tokio::time::Instant;
use xynolog_vectors::embedding::{EmbeddingError, ProviderError, SliceRef, TextKind, policy};

/// The text a provider is asked to embed when its vectors are measured.
pub(crate) const PROBE: &str = "dimension probe";

/// How long making the connection for one request may take: less than a
/// request's whole time, so that a provider that cannot be reached is known
/// for that before the time runs out. A provider that was not reached is
/// asked again when a service starts, and one that was reached and did not
/// answer is not.
pub(crate) const REACH_WITHIN: Duration = Duration::from_secs(10);

/// One provider's call: the vector of each of these texts, in their order,
/// told what the texts are for. Its failure names the provider and the
/// model, and no slice. Neither the time of a request as a whole nor asking
/// a busy provider again is its to keep: `Asking` keeps both.
pub(crate) trait Post: Send + Sync + 'static {
    fn provider(&self) -> &'static str;

    fn model(&self) -> &str;

    fn post(
        &self,
        texts: &[String],
        kind: TextKind,
    ) -> impl Future<Output = Result<Vec<Vec<f64>>, ProviderError>> + Send;

    /// A failure of this provider's, of no slice.
    fn failed(&self, status: Option<u16>, reached: bool, body: String) -> ProviderError {
        ProviderError {
            provider: self.provider(),
            status,
            reached,
            model: self.model().to_owned(),
            body,
            slice: None,
        }
    }
}

/// The client a provider is asked with. The address a caller names is the
/// address asked: no proxy of the environment stands between, and no
/// redirect sends the texts elsewhere. Each request makes its own
/// connection. The time of a whole request is kept where the request takes
/// its turn; the client bounds making the connection alone.
pub(crate) fn client(headers: HeaderMap) -> Result<Client, EmbeddingError> {
    Client::builder()
        .default_headers(headers)
        .connect_timeout(REACH_WITHIN)
        .pool_max_idle_per_host(0)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|failed| {
            EmbeddingError::Setup(format!(
                "no client to ask the provider with: {}",
                said(&failed)
            ))
        })
}

/// What went wrong, with every cause it came with.
fn said(failed: &reqwest::Error) -> String {
    let mut said = failed.to_string();
    let mut cause = std::error::Error::source(failed);
    while let Some(each) = cause {
        said.push_str(": ");
        said.push_str(&each.to_string());
        cause = each.source();
    }
    said
}

/// Send one request of `post`'s, and read the vectors its answer holds with
/// `read`, which says what is wrong with an answer that does not hold them.
pub(crate) async fn answered<P: Post>(
    post: &P,
    request: RequestBuilder,
    read: impl FnOnce(&[u8]) -> Result<Vec<Vec<f64>>, String>,
) -> Result<Vec<Vec<f64>>, ProviderError> {
    // A connection that could not be made did not reach the provider; one that broke off after it was made did.
    let broken = |failed: reqwest::Error| post.failed(None, !failed.is_connect(), said(&failed));
    let response = request.send().await.map_err(broken)?;
    let status = response.status();
    let body = response.bytes().await.map_err(broken)?;
    if !status.is_success() {
        let text = String::from_utf8_lossy(&body).into_owned();
        return Err(post.failed(Some(status.as_u16()), true, text));
    }
    read(&body).map_err(|unread| post.failed(Some(status.as_u16()), true, unread))
}

/// How wide the provider's vectors are: not yet measured, being measured
/// by a measuring every caller shares, or measured.
enum Width {
    Unmeasured,
    Measuring(Shared<BoxFuture<'static, Result<usize, EmbeddingError>>>),
    Measured(usize),
}

/// Every request asked of one provider, and the width of its vectors.
pub(crate) struct Asking<P> {
    post: P,
    texts_per_request: usize,
    /// A turn is given in the order it was waited for.
    turns: Semaphore,
    width: Mutex<Width>,
}

impl<P: Post> Asking<P> {
    pub(crate) fn new(post: P) -> Arc<Asking<P>> {
        let stated = policy().providers.get(post.provider()).expect(
            "Protocol's embedding-requests table states how each provider with a driver is asked",
        );
        let texts_per_request = usize::try_from(stated.texts_per_request)
            .expect("a number of texts in a request fits a usize");
        let at_once =
            usize::try_from(stated.at_once).expect("a number of requests at once fits a usize");
        Arc::new(Asking {
            post,
            texts_per_request,
            turns: Semaphore::new(at_once),
            width: Mutex::new(Width::Unmeasured),
        })
    }

    /// The vector of each text, in the order of the texts. Every request is
    /// told `kind`. No texts are no requests.
    pub(crate) async fn embed(
        &self,
        texts: &[String],
        kind: TextKind,
    ) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        let size = self.texts_per_request;
        let slices: Vec<SliceRef> = (0..texts.len())
            .step_by(size)
            .enumerate()
            .map(|(index, start)| SliceRef {
                index,
                start,
                end: (start + size).min(texts.len()),
            })
            .collect();
        // Each is first polled in the order of its texts, and so waits for its turn in that order.
        let mut requests: FuturesUnordered<_> = slices
            .iter()
            .map(|slice| async move {
                let answered = self
                    .request(*slice, &texts[slice.start..slice.end], kind)
                    .await;
                (slice.index, answered)
            })
            .collect();
        let mut vectors = BTreeMap::new();
        while let Some((index, answered)) = requests.next().await {
            match answered {
                Ok(answered) => {
                    vectors.insert(index, answered);
                }
                Err(failed) => {
                    // A request that fails ends the others, which are dropped with `requests`, and those that wait
                    // for a turn are never made. Of the requests failed by now, the one of the earliest texts is
                    // the failure.
                    let mut earliest = (index, failed);
                    while let Some(Some((index, answered))) = requests.next().now_or_never() {
                        if let Err(failed) = answered
                            && index < earliest.0
                        {
                            earliest = (index, failed);
                        }
                    }
                    return Err(EmbeddingError::Provider(earliest.1));
                }
            }
        }
        Ok(vectors.into_values().flatten().collect())
    }

    /// The vector of one text. One text is a batch of one: there is one way
    /// a request is made, and it waits its turn like any other.
    pub(crate) async fn embed_query(&self, text: &str) -> Result<Vec<f64>, EmbeddingError> {
        let mut vectors = self.embed(&[text.to_owned()], TextKind::Query).await?;
        Ok(vectors
            .pop()
            .expect("a provider's answer holds one vector for each text sent"))
    }

    /// How wide the provider's vectors are, measured by `embed_query` at
    /// the first call and kept. Callers that ask while it is being measured
    /// share the one measuring. A failure is not kept: the next call
    /// measures again. The measuring is no caller's own: a caller that
    /// leaves while it waits leaves it to the others.
    pub(crate) async fn dimensions(self: &Arc<Self>) -> Result<usize, EmbeddingError> {
        let measuring = {
            let mut width = self
                .width
                .lock()
                .expect("no holder of the width's lock panicked");
            match &*width {
                Width::Measured(measured) => return Ok(*measured),
                Width::Measuring(measuring) => measuring.clone(),
                Width::Unmeasured => {
                    let asking = Arc::clone(self);
                    // The measuring ends in its own task, which keeps what it
                    // measured or forgets that it measured, whoever waits.
                    let measure = tokio::spawn(async move {
                        let measured = asking.embed_query(PROBE).await.map(|vector| vector.len());
                        *asking
                            .width
                            .lock()
                            .expect("no holder of the width's lock panicked") = match measured {
                            Ok(measured) => Width::Measured(measured),
                            Err(_) => Width::Unmeasured,
                        };
                        measured
                    });
                    let measuring =
                        async move { measure.await.expect("the measuring runs to its end") }
                            .boxed()
                            .shared();
                    *width = Width::Measuring(measuring.clone());
                    measuring
                }
            }
        };
        measuring.await
    }

    /// One request, made once it has its turn. Its time, the table's
    /// `requestSeconds`, is counted from there to wherever it has got to
    /// when the time is up: one moment for the whole of it, every attempt
    /// and every wait. A request for documents that a provider answers with
    /// one of the table's busy statuses is made again after each of its
    /// waits, while the wait would end within the time.
    async fn request(
        &self,
        slice: SliceRef,
        texts: &[String],
        kind: TextKind,
    ) -> Result<Vec<Vec<f64>>, ProviderError> {
        let _turn = self
            .turns
            .acquire()
            .await
            .expect("a provider's turns are never closed");
        let stated = policy();
        let until = Instant::now() + Duration::from_secs(stated.request_seconds);
        let attempts = async {
            for wait in &stated.busy.again_after_seconds {
                let wait = Duration::from_secs(*wait);
                match self.post.post(texts, kind).await {
                    Ok(vectors) => return Ok(vectors),
                    // A query is asked once, and any other failure is the failure at once. So is a busy answer whose
                    // wait would not end before the time is up.
                    Err(busy)
                        if kind == TextKind::Document
                            && busy
                                .status
                                .is_some_and(|status| stated.busy.statuses.contains(&status))
                            && Instant::now() + wait < until =>
                    {
                        // The turn is kept through the wait: a busy provider is not helped by another request in
                        // this one's place.
                        tokio::time::sleep(wait).await;
                    }
                    Err(failed) => return Err(failed),
                }
            }
            self.post.post(texts, kind).await
        };
        match tokio::time::timeout_at(until, attempts).await {
            Ok(answered) => answered.map_err(|failed| ProviderError {
                slice: Some(slice),
                ..failed
            }),
            Err(_late) => Err(ProviderError {
                slice: Some(slice),
                ..self.post.failed(
                    None,
                    true,
                    format!("no answer within {} seconds", stated.request_seconds),
                )
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    /// A provider whose requests fail when the test says, each with what it
    /// carried: asked through no HTTP, since only a request the test itself
    /// makes can be made to fail at a chosen moment.
    struct Failing {
        failing: [Notify; 2],
        made: AtomicUsize,
    }

    impl Post for Failing {
        fn provider(&self) -> &'static str {
            "voyage"
        }

        fn model(&self) -> &str {
            "a-model"
        }

        async fn post(
            &self,
            texts: &[String],
            _kind: TextKind,
        ) -> Result<Vec<Vec<f64>>, ProviderError> {
            self.made.fetch_add(1, Ordering::SeqCst);
            let which: usize = texts[0].parse().expect("a numbered text");
            self.failing[which].notified().await;
            Err(self.failed(Some(500), true, format!("refused {which}")))
        }
    }

    /// A provider whose first request fails when the test says, and whose
    /// later ones answer at once with vectors of three numbers.
    struct FailingFirst {
        failing: Notify,
        made: AtomicUsize,
    }

    impl Post for FailingFirst {
        fn provider(&self) -> &'static str {
            "ollama"
        }

        fn model(&self) -> &str {
            "a-model"
        }

        async fn post(
            &self,
            texts: &[String],
            _kind: TextKind,
        ) -> Result<Vec<Vec<f64>>, ProviderError> {
            if self.made.fetch_add(1, Ordering::SeqCst) == 0 {
                self.failing.notified().await;
                return Err(self.failed(Some(500), true, "refused".to_owned()));
            }
            Ok(texts.iter().map(|_| vec![0.0; 3]).collect())
        }
    }

    #[tokio::test]
    async fn a_measuring_that_failed_while_no_caller_waited_for_it_is_not_kept() {
        let asking = Asking::new(FailingFirst {
            failing: Notify::new(),
            made: AtomicUsize::new(0),
        });
        // The one caller leaves once the provider is asked.
        tokio::select! {
            biased;
            () = async {
                while asking.post.made.load(Ordering::SeqCst) < 1 {
                    tokio::task::yield_now().await;
                }
            } => {}
            measured = asking.dimensions() => panic!("a held measuring was answered: {measured:?}"),
        }
        // The measuring fails in its own task, with no caller waiting for it.
        asking.post.failing.notify_one();
        for _ in 0..100 {
            let measuring = matches!(
                *asking.width.lock().expect("the width's lock"),
                Width::Measuring(_)
            );
            if !measuring {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(asking.dimensions().await, Ok(3));
        assert_eq!(asking.post.made.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn where_two_requests_failed_the_failure_is_that_of_the_earlier_texts() {
        let asking = Asking::new(Failing {
            failing: [Notify::new(), Notify::new()],
            made: AtomicUsize::new(0),
        });
        // One text to a request, so that each request is one of the two.
        let texts: Vec<String> = (0..asking.texts_per_request + 1)
            .map(|at| {
                if at < asking.texts_per_request {
                    "0"
                } else {
                    "1"
                }
                .to_owned()
            })
            .collect();
        let embedding = asking.embed(&texts, TextKind::Document);
        let failing = async {
            while asking.post.made.load(Ordering::SeqCst) < 2 {
                tokio::task::yield_now().await;
            }
            // The later request fails first, and the earlier one before the batch is polled again.
            asking.post.failing[1].notify_one();
            asking.post.failing[0].notify_one();
        };
        let (failed, ()) = tokio::join!(embedding, failing);
        let Err(EmbeddingError::Provider(failed)) = failed else {
            panic!("the batch was to fail: {failed:?}");
        };
        let size = asking.texts_per_request;
        assert_eq!(failed.body, "refused 0");
        assert_eq!(
            failed.slice,
            Some(SliceRef {
                index: 0,
                start: 0,
                end: size
            })
        );
    }
}
