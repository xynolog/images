//! How a driver asks its provider: the client its requests are sent with,
//! and asking again, as a policy says, for a request the provider refused or
//! left unanswered. Each asking here is scripted, on a clock moved by hand.

#![cfg(feature = "requests")]

use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::http::{StatusCode as Answer, header};
use axum::routing::get;
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tokio::time::Instant;
use xynolog_inference_drivers::requests::{
    Again, Connections, Failed, GaveUp, Stated, StatedWait, Timeouts, answered, client,
};

type Outcome = Result<&'static str, Failed<&'static str>>;

/// The headers of a refusal, by name and value.
type Headers = &'static [(&'static str, &'static str)];

/// The outcome of each asking, in order, and when each was asked.
struct Script {
    outcomes: Mutex<VecDeque<Outcome>>,
    asked: Mutex<Vec<Duration>>,
    started: Instant,
}

impl Script {
    fn new(outcomes: impl IntoIterator<Item = Outcome>) -> Script {
        Script {
            outcomes: Mutex::new(outcomes.into_iter().collect()),
            asked: Mutex::default(),
            started: Instant::now(),
        }
    }

    fn ask(&self) -> impl Future<Output = Outcome> + use<> {
        self.asked
            .lock()
            .expect("the askings")
            .push(self.started.elapsed());
        let outcome = self
            .outcomes
            .lock()
            .expect("the outcomes")
            .pop_front()
            .expect("an asking the script has an outcome for");
        async move { outcome }
    }

    /// How long after the first asking each was asked.
    fn asked(&self) -> Vec<Duration> {
        self.asked.lock().expect("the askings").clone()
    }
}

fn refused(status: u16, headers: Headers, failure: &'static str) -> Outcome {
    refused_with(status, headers, None, failure)
}

/// A refusal that states the wait `in_body` in its body, beside `headers`.
fn refused_with(
    status: u16,
    headers: Headers,
    in_body: Option<&str>,
    failure: &'static str,
) -> Outcome {
    let headers: HeaderMap = headers
        .iter()
        .map(|(name, value)| {
            let value = HeaderValue::from_bytes(value.as_bytes()).expect("a header's value");
            (HeaderName::from_static(name), value)
        })
        .collect();
    let in_body = in_body.map(|delay| StatedWait::RetryDelay(delay.to_owned()));
    Err(Failed::Refused {
        status: StatusCode::from_u16(status).expect("a status"),
        stated: Stated::by(&headers, in_body),
        failure,
    })
}

fn busy(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

const WAITS: [Duration; 2] = [Duration::from_millis(375), Duration::from_millis(750)];

/// Three askings, the second at least three eighths of a second after the
/// first and the third three quarters after the second; a busy refusal and
/// one left unanswered asked again; a stated wait of two minutes waited.
const AGAIN: Again = Again {
    waits: &WAITS,
    refused: busy,
    unanswered: true,
    longest_stated: Duration::from_secs(120),
};

fn millis(each: &[u64]) -> Vec<Duration> {
    each.iter().copied().map(Duration::from_millis).collect()
}

#[tokio::test(start_paused = true)]
async fn a_request_answered_at_its_first_asking_is_asked_once() {
    let script = Script::new([Ok("answer")]);
    assert_eq!(answered(&AGAIN, || script.ask()).await, Ok("answer"));
    assert_eq!(script.asked(), millis(&[0]));
}

#[tokio::test(start_paused = true)]
async fn a_refusal_asked_again_is_asked_after_the_least_wait_and_the_later_answer_is_the_answer() {
    let script = Script::new([
        refused(429, &[], "busy"),
        refused(503, &[], "overloaded"),
        Ok("answer"),
    ]);
    assert_eq!(answered(&AGAIN, || script.ask()).await, Ok("answer"));
    assert_eq!(script.asked(), millis(&[0, 375, 1125]));
}

#[tokio::test(start_paused = true)]
async fn a_request_refused_at_every_asking_is_asked_once_more_for_each_wait_and_fails_by_its_last_refusal()
 {
    let script = Script::new([
        refused(500, &[], "first"),
        refused(502, &[], "second"),
        refused(529, &[], "third"),
    ]);
    assert_eq!(
        answered(&AGAIN, || script.ask()).await,
        Err(GaveUp {
            failure: "third",
            unwaited: None,
        })
    );
    assert_eq!(script.asked(), millis(&[0, 375, 1125]));
}

#[tokio::test(start_paused = true)]
async fn a_refusal_the_policy_does_not_ask_again_is_asked_once() {
    let script = Script::new([refused(400, &[], "invalid")]);
    assert_eq!(
        answered(&AGAIN, || script.ask()).await,
        Err(GaveUp {
            failure: "invalid",
            unwaited: None,
        })
    );
    assert_eq!(script.asked(), millis(&[0]));
}

#[tokio::test(start_paused = true)]
async fn a_request_left_unanswered_is_asked_again_where_the_policy_says_and_only_there() {
    let script = Script::new([Err(Failed::Unanswered("ended")), Ok("answer")]);
    assert_eq!(answered(&AGAIN, || script.ask()).await, Ok("answer"));
    assert_eq!(script.asked(), millis(&[0, 375]));

    let once = Again {
        unanswered: false,
        ..AGAIN
    };
    let script = Script::new([Err(Failed::Unanswered("ended"))]);
    assert_eq!(
        answered(&once, || script.ask()).await,
        Err(GaveUp {
            failure: "ended",
            unwaited: None,
        })
    );
    assert_eq!(script.asked(), millis(&[0]));
}

#[tokio::test(start_paused = true)]
async fn a_failure_no_asking_mends_is_asked_once() {
    let script = Script::new([Err(Failed::Final("unreadable"))]);
    assert_eq!(
        answered(&AGAIN, || script.ask()).await,
        Err(GaveUp {
            failure: "unreadable",
            unwaited: None,
        })
    );
    assert_eq!(script.asked(), millis(&[0]));
}

#[tokio::test(start_paused = true)]
async fn a_wait_a_refusal_states_is_waited_in_place_of_the_least_up_to_the_longest() {
    let stated: [(Headers, u64); 4] = [
        (&[("retry-after-ms", "2500")], 2_500),
        (&[("retry-after", "3")], 3_000),
        // A date gone by is a wait of none.
        (&[("retry-after", "Wed, 21 Oct 2015 07:28:00 GMT")], 0),
        (&[("retry-after-ms", "120000")], 120_000),
    ];
    for (headers, waited) in stated {
        let script = Script::new([refused(429, headers, "busy"), Ok("answer")]);
        assert_eq!(
            answered(&AGAIN, || script.ask()).await,
            Ok("answer"),
            "{headers:?}"
        );
        assert_eq!(script.asked(), millis(&[0, waited]), "{headers:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn retry_after_ms_is_read_before_retry_after_and_what_states_no_wait_is_passed_over() {
    let stated: [(Headers, u64); 4] = [
        (&[("retry-after-ms", "1000"), ("retry-after", "5")], 1_000),
        (&[("retry-after-ms", "soon"), ("retry-after", "4")], 4_000),
        (&[("retry-after-ms", "-5"), ("retry-after", "later")], 375),
        (&[("retry-after-ms", "NaN")], 375),
    ];
    for (headers, waited) in stated {
        let script = Script::new([refused(429, headers, "busy"), Ok("answer")]);
        assert_eq!(
            answered(&AGAIN, || script.ask()).await,
            Ok("answer"),
            "{headers:?}"
        );
        assert_eq!(script.asked(), millis(&[0, waited]), "{headers:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_wait_the_body_states_is_heard_only_where_neither_header_is_there() {
    let stated: [(Headers, &str, u64); 7] = [
        (&[], "2s", 2_000),
        (&[], "1.5s", 1_500),
        (&[], "120s", 120_000),
        (&[("retry-after", "3")], "9s", 3_000),
        // A header that states no wait is there all the same.
        (&[("retry-after-ms", "soon")], "9s", 375),
        (&[("retry-after", "später")], "9s", 375),
        // Neither states a wait.
        (&[], "soon", 375),
    ];
    for (headers, delay, waited) in stated {
        let script = Script::new([
            refused_with(429, headers, Some(delay), "busy"),
            Ok("answer"),
        ]);
        assert_eq!(
            answered(&AGAIN, || script.ask()).await,
            Ok("answer"),
            "{headers:?} {delay}"
        );
        assert_eq!(script.asked(), millis(&[0, waited]), "{headers:?} {delay}");
    }
    let script = Script::new([refused_with(429, &[], Some("120.5s"), "busy")]);
    assert_eq!(
        answered(&AGAIN, || script.ask()).await,
        Err(GaveUp {
            failure: "busy",
            unwaited: Some(StatedWait::RetryDelay("120.5s".to_owned())),
        })
    );
}

#[test]
fn a_delay_of_the_body_is_seconds_with_an_s_after_them() {
    // `google.protobuf.Duration`, as JSON holds one.
    for delay in ["5", "-5s", "5 s", "5sec", "s", ""] {
        assert_eq!(
            Stated::by(
                &HeaderMap::new(),
                Some(StatedWait::RetryDelay(delay.to_owned()))
            ),
            None,
            "{delay:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_wait_stated_longer_than_the_longest_is_not_waited_and_is_given_back_as_it_was_sent() {
    let stated: [(u16, Headers, StatedWait); 4] = [
        (
            429,
            &[("retry-after-ms", "120001")],
            StatedWait::RetryAfterMs("120001".to_owned()),
        ),
        (
            503,
            &[("retry-after", "121")],
            StatedWait::RetryAfter("121".to_owned()),
        ),
        (
            429,
            &[("retry-after", "Fri, 01 Jan 2100 00:00:00 GMT")],
            StatedWait::RetryAfter("Fri, 01 Jan 2100 00:00:00 GMT".to_owned()),
        ),
        // A refusal no policy asks again says the wait it stated all the same.
        (
            400,
            &[("retry-after", "600")],
            StatedWait::RetryAfter("600".to_owned()),
        ),
    ];
    for (status, headers, said) in stated {
        let script = Script::new([refused(status, headers, "refused")]);
        assert_eq!(
            answered(&AGAIN, || script.ask()).await,
            Err(GaveUp {
                failure: "refused",
                unwaited: Some(said),
            }),
            "{headers:?}"
        );
        assert_eq!(script.asked(), millis(&[0]), "{headers:?}");
    }
}

/// A stand-in at a port of its own, answering with `app`.
async fn standing_in(app: Router) -> String {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("its address"));
    let app = app.into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await });
    origin
}

#[tokio::test]
async fn a_redirect_is_answered_as_it_came_and_not_followed() {
    let followed = Arc::new(Mutex::new(false));
    let marked = Arc::clone(&followed);
    let app = Router::new()
        .route(
            "/asked",
            get(|| async {
                (
                    Answer::TEMPORARY_REDIRECT,
                    [(header::LOCATION, "/elsewhere")],
                )
            }),
        )
        .route(
            "/elsewhere",
            get(move || async move {
                *marked.lock().expect("the mark") = true;
                "elsewhere"
            }),
        );
    let origin = standing_in(app).await;
    let client = client(
        Timeouts {
            reach: Duration::from_secs(10),
            read: None,
        },
        Connections::Closed,
    )
    .expect("a client");
    let answer = client
        .get(format!("{origin}/asked"))
        .send()
        .await
        .expect("an answer");
    assert_eq!(answer.status(), StatusCode::TEMPORARY_REDIRECT);
    assert!(
        !*followed.lock().expect("the mark"),
        "the redirect was followed"
    );
}

#[tokio::test]
async fn an_answer_slower_than_its_read_bound_is_ended() {
    let app = Router::new().route("/asked", get(std::future::pending::<&'static str>));
    let origin = standing_in(app).await;
    let client = client(
        Timeouts {
            reach: Duration::from_secs(10),
            read: Some(Duration::from_millis(200)),
        },
        Connections::Closed,
    )
    .expect("a client");
    let ended = client
        .get(format!("{origin}/asked"))
        .send()
        .await
        .expect_err("an answer that never came");
    assert!(ended.is_timeout(), "{ended:?}");
}

#[tokio::test]
async fn a_connection_is_kept_for_the_next_request_where_the_driver_says_so_and_closed_where_not() {
    for (connections, made) in [(Connections::Kept, 1), (Connections::Closed, 3)] {
        let came: Arc<Mutex<HashSet<SocketAddr>>> = Arc::default();
        let noted = Arc::clone(&came);
        let app = Router::new().route(
            "/asked",
            get(
                move |ConnectInfo(from): ConnectInfo<SocketAddr>| async move {
                    noted.lock().expect("the connections").insert(from);
                    "answered"
                },
            ),
        );
        let origin = standing_in(app).await;
        let timeouts = Timeouts {
            reach: Duration::from_secs(10),
            read: None,
        };
        let client = client(timeouts, connections).expect("a client");
        for _ in 0..3 {
            let answer = client.get(format!("{origin}/asked")).send().await;
            let read = answer.expect("an answer").text().await;
            assert_eq!(read.expect("its body"), "answered");
            // A connection that is kept is free again by the next request.
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert_eq!(
            came.lock().expect("the connections").len(),
            made,
            "{connections:?}"
        );
    }
}
