//! A service's knowledge base, confirmed: asked which it is, asked again
//! while nobody answers, refused where it is another or fails.

use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use xynolog::bus::Bus;
use xynolog::channels::{BrowseKbRequested, Channel};
use xynolog::testing::faulty_transport::FaultyTransport;
use xynolog::timing::ClientTiming;
use xynolog::types::ConnectionState;
use xynolog_service::knowledge_base::{Unconfirmed, confirmed, confirming_channels};

#[path = "support/pass_time.rs"]
mod pass_time;
#[path = "support/turns.rs"]
mod turns;
use pass_time::pass_time;
use turns::turns;

const OPERATION: &str = BrowseKbRequested::NAME;

/// The domain of the knowledge base a service's document names.
const NAMED: &str = "example.github.io:plain-kb";

/// What answers which knowledge base it is: as `domain`, and nothing while
/// it is `away`.
struct Archivist {
    away: Arc<AtomicBool>,
    /// The failure it answers with, when it answers with one that is not its
    /// being away.
    failing: Arc<Mutex<Option<Value>>>,
    asked: Arc<AtomicUsize>,
    transport: FaultyTransport,
    bus: Bus,
}

impl Archivist {
    fn as_domain(domain: &str) -> Archivist {
        let domain = domain.to_owned();
        let transport = FaultyTransport::answering(
            &confirming_channels(),
            Vec::new(),
            move |operation, payload| {
                assert_eq!(operation, OPERATION);
                assert!(payload.is_empty(), "{payload:?}");
                Ok(Some(
                    json!({"name": "Whatever it is called", "domain": domain}),
                ))
            },
        );
        let (away, failing, asked) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new(None)),
            Arc::new(AtomicUsize::new(0)),
        );
        transport.refuse_when({
            let (away, failing, asked) = (away.clone(), failing.clone(), asked.clone());
            move |operation, _| {
                assert_eq!(operation, OPERATION);
                asked.fetch_add(1, Ordering::SeqCst);
                if away.load(Ordering::SeqCst) {
                    return Some(json!({"code": "peer-unavailable", "message": "nothing answers"}));
                }
                failing.lock().expect("failing").clone()
            }
        });
        let bus = Bus::new(Arc::new(transport.clone()), ClientTiming::default());
        Archivist {
            away,
            failing,
            asked,
            transport,
            bus,
        }
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

/// `confirmed`, begun on a task of its own and run as far as its first wait.
async fn under_way(
    archivist: &Arc<Archivist>,
    stopping: &CancellationToken,
) -> tokio::task::JoinHandle<Result<bool, Unconfirmed>> {
    let begun = tokio::spawn({
        let (archivist, stopping) = (archivist.clone(), stopping.clone());
        async move { confirmed(&archivist.bus, NAMED, &stopping).await }
    });
    turns().await;
    begun
}

#[test]
fn the_stream_a_service_confirms_on_names_the_answer_and_nothing_it_answers() {
    assert_eq!(
        confirming_channels(),
        ["browse:kb-result", "browse:kb-failed"]
    );
}

#[tokio::test]
async fn a_knowledge_base_that_answers_as_the_one_the_document_names_is_confirmed_once_asked() {
    let archivist = Archivist::as_domain(NAMED);
    assert_eq!(
        confirmed(&archivist.bus, NAMED, &CancellationToken::new()).await,
        Ok(true)
    );
    assert_eq!(archivist.asked(), 1);
}

#[tokio::test]
async fn a_knowledge_base_that_answers_as_another_is_refused_naming_both() {
    let archivist = Archivist::as_domain("example.github.io:other-kb");
    assert_eq!(
        confirmed(&archivist.bus, NAMED, &CancellationToken::new()).await,
        Err(Unconfirmed::Refused(
            "The knowledge base at the gateway is did:web:example.github.io:other-kb, and the document names did:web:example.github.io:plain-kb"
                .to_owned()
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_knowledge_base_nobody_answers_for_yet_is_asked_again_until_it_answers() {
    let archivist = Arc::new(Archivist::as_domain(NAMED));
    archivist.away.store(true, Ordering::SeqCst);
    let confirming = under_way(&archivist, &CancellationToken::new()).await;
    // The second wait is at most two seconds: by then it has been asked three times.
    pass_time(Duration::from_secs(3), Duration::from_millis(500)).await;
    assert!(!confirming.is_finished());
    assert_eq!(archivist.asked(), 3);

    archivist.away.store(false, Ordering::SeqCst);
    pass_time(Duration::from_secs(4), Duration::from_millis(500)).await;
    assert_eq!(confirming.await.expect("the asking ends"), Ok(true));
    assert_eq!(archivist.asked(), 4);
}

#[tokio::test]
async fn a_knowledge_base_that_answers_with_a_failure_is_refused_once_asked_saying_why() {
    let archivist = Archivist::as_domain(NAMED);
    *archivist.failing.lock().expect("failing") =
        Some(json!({"message": "It commits no .xynolog/config.yaml"}));
    assert_eq!(
        confirmed(&archivist.bus, NAMED, &CancellationToken::new()).await,
        Err(Unconfirmed::Refused(
            "The knowledge base answered which it is with a failure (browse:kb-failed): It commits no .xynolog/config.yaml"
                .to_owned()
        ))
    );
    assert_eq!(archivist.asked(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_knowledge_base_nobody_answers_for_however_long_it_is_asked_again_is_unanswered() {
    let archivist = Arc::new(Archivist::as_domain(NAMED));
    archivist.away.store(true, Ordering::SeqCst);
    let confirming = under_way(&archivist, &CancellationToken::new()).await;
    // Seventeen askings, the waits between them doubling from a second to half a minute: about five and a half minutes.
    pass_time(Duration::from_secs(400), Duration::from_secs(5)).await;
    assert_eq!(
        confirming.await.expect("the asking ends"),
        Err(Unconfirmed::Unanswered(
            "The knowledge base did not answer which it is (browse:kb-requested): nothing answers"
                .to_owned()
        ))
    );
    assert_eq!(archivist.asked(), 17);
}

#[tokio::test(start_paused = true)]
async fn a_knowledge_base_that_does_not_answer_within_the_request_s_deadline_is_unanswered_once_it_has_passed()
 {
    let archivist = Arc::new(Archivist::as_domain(NAMED));
    // A stream that never opens: the question waits out its deadline, and is not asked again.
    archivist.transport.set_state(ConnectionState::Reconnecting);
    let confirming = under_way(&archivist, &CancellationToken::new()).await;
    pass_time(Duration::from_secs(29), Duration::from_secs(1)).await;
    assert!(!confirming.is_finished());
    pass_time(Duration::from_secs(2), Duration::from_secs(1)).await;
    assert_eq!(
        confirming.await.expect("the asking ends"),
        Err(Unconfirmed::Unanswered(
            "The knowledge base did not answer which it is (browse:kb-requested): Bus request timed out after 30000ms on browse:kb-result"
                .to_owned()
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn once_the_service_is_stopping_a_knowledge_base_nobody_answers_for_is_not_asked_again_and_nothing_is_refused()
 {
    let archivist = Arc::new(Archivist::as_domain(NAMED));
    archivist.away.store(true, Ordering::SeqCst);
    let stopping = CancellationToken::new();
    let confirming = under_way(&archivist, &stopping).await;
    assert_eq!(archivist.asked(), 1);

    stopping.cancel();
    pass_time(Duration::from_secs(1), Duration::from_millis(500)).await;
    assert_eq!(confirming.await.expect("the asking ends"), Ok(false));
    assert_eq!(archivist.asked(), 1);
}
