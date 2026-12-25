//! What the queue holds, as a client is given it below the bus
//! (protocol/contract/JOBS.md § `job:status-requested`,
//! § `job:list-requested`): each job as its record states it, less what a
//! `yield` job reads to make its document, and the open ones a page at a
//! time, in the order they were asked for.

mod support;

use serde_json::{Value, json};
use support::{Held, LARGEST_MESSAGE, handled};
use xynolog::service_texts::{
    dispatcher_messages_refusals_list_not_sent, dispatcher_messages_refusals_list_too_large,
};
use xynolog::types::{Job, JobId};
use xynolog_dispatcher_handlers::handlers::Reply;

const ALICE: &str = "did:web:example.org:users:alice";

/// A pending job on `resource`, asked for in the second `created`.
fn pending(id: &str, resource: &str, created: u8) -> Value {
    json!({
        "status": "pending",
        "metadata": {
            "id": id,
            "type": "mark",
            "userId": ALICE,
            "created": format!("2026-10-07T00:00:{created:02}.000Z"),
            "retryCount": 0,
            "maxRetries": 1,
        },
        "params": { "resourceId": resource, "motivation": "highlighting" },
    })
}

/// A running `yield` job with all its record may state of it, the context it
/// reads among its parameters.
fn yielding(id: &str, created: u8) -> Value {
    let mut job = pending(id, "res-made", created);
    job["status"] = json!("running");
    job["metadata"]["type"] = json!("yield");
    job["metadata"]["completedUnits"] = json!(["draft"]);
    job["startedAt"] = json!("2026-10-07T00:01:00.000Z");
    job["progress"] = json!({});
    job["cancelRequestedBy"] = json!(ALICE);
    job["params"] = json!({
        "resourceId": "res-made",
        "title": "Ouranos",
        "storageUri": "file://ouranos.md",
        "context": { "focus": "what the job reads" },
    });
    job
}

/// `job` as a client is given it.
fn without_context(mut job: Value) -> Value {
    job["params"]
        .as_object_mut()
        .expect("params")
        .remove("context");
    job
}

fn held(jobs: impl IntoIterator<Item = Value>) -> Held {
    Ok(jobs
        .into_iter()
        .map(|job| serde_json::from_value::<Job>(job).expect("a job"))
        .collect())
}

/// The one reply to `payload` on `channel`, asked as the gateway delivers a
/// request: with who asks, and their roles, written on it.
async fn replied(held: Held, channel: &str, mut payload: Value) -> (&'static str, Value) {
    payload["_userId"] = json!(ALICE);
    payload["_roles"] = json!(["xynolog-user"]);
    let (mut replies, _) = handled(held, channel, payload).await;
    let (Some(reply), true) = (replies.pop(), replies.is_empty()) else {
        panic!("{channel} has one reply");
    };
    assert_eq!(reply.correlation_id.as_deref(), Some("c1"));
    (reply.channel, Value::Object(reply.payload))
}

async fn listed(held: Held, request: Value) -> (&'static str, Value) {
    replied(held, "job:list-requested", request).await
}

/// A page's jobs, by id, and how many open jobs it says there are.
async fn page(held: Held, request: Value) -> (Vec<String>, Value) {
    let (channel, payload) = listed(held, request.clone()).await;
    assert_eq!(channel, "job:list-result", "{payload}");
    let page = &payload["response"];
    assert_eq!(
        (&page["offset"], &page["limit"]),
        (&request["offset"], &request["limit"])
    );
    let jobs = page["jobs"].as_array().expect("jobs").iter();
    let ids = jobs.map(|job| job["metadata"]["id"].as_str().expect("an id").to_owned());
    (ids.collect(), page["total"].clone())
}

fn refusal(message: String) -> (&'static str, Value) {
    ("job:list-failed", json!({ "message": message }))
}

#[tokio::test]
async fn a_jobs_status_is_its_record_less_the_context_a_yield_job_reads() {
    let mut tagging = pending("job-1", "res-1", 0);
    tagging["params"] = json!({
        "resourceId": "res-1",
        "motivation": "tagging",
        "schemaId": "irac",
        "categories": ["Issue"],
        "schema": {
            "id": "irac", "name": "IRAC", "description": "Issue, rule, application, conclusion",
            "domain": "legal",
            "tags": [{ "name": "Issue", "description": "The question", "examples": ["Whether"] }],
        },
    });
    let made = yielding("job-1", 0);
    for (stored, given) in [
        (tagging.clone(), tagging),
        (made.clone(), without_context(made)),
    ] {
        assert_eq!(
            replied(
                held([stored]),
                "job:status-requested",
                json!({ "jobId": "job-1" })
            )
            .await,
            ("job:status-result", json!({ "response": given }))
        );
    }
}

#[tokio::test]
async fn a_listed_job_is_as_its_status_is_answered() {
    let (pending, running) = (pending("job-1", "res-1", 0), yielding("job-2", 1));
    assert_eq!(
        listed(
            held([running.clone(), pending.clone()]),
            json!({ "offset": 0, "limit": 200 })
        )
        .await,
        (
            "job:list-result",
            json!({ "response": {
                "jobs": [pending, without_context(running)], "total": 2, "offset": 0, "limit": 200,
            } })
        )
    );
}

#[tokio::test]
async fn the_open_jobs_are_paged_oldest_first_and_by_id_among_equals() {
    let jobs = || {
        held([
            pending("job-d", "res-1", 7),
            pending("job-c", "res-2", 5),
            pending("job-a", "res-1", 9),
            pending("job-b", "res-1", 5),
        ])
    };
    let every = ["job-b", "job-c", "job-d", "job-a"];
    for (offset, limit, given) in [
        (0, 200, &every[..]),
        (0, 1, &every[..1]),
        (1, 2, &every[1..3]),
        (3, 2, &every[3..]),
        (4, 1, &[]),
        (9_007_199_254_740_991_u64, 200, &[]),
    ] {
        let (ids, total) = page(jobs(), json!({ "offset": offset, "limit": limit })).await;
        assert_eq!(ids, given, "{limit} from {offset}");
        assert_eq!(total, 4);
    }

    // Of a resource, the jobs and how many there are, are its own.
    for (resource, given, how_many) in [
        ("res-1", &["job-d"][..], 3),
        ("res-2", &[], 1),
        ("res-3", &[], 0),
    ] {
        let asked = json!({ "offset": 1, "limit": 1, "resourceId": resource });
        let (ids, total) = page(jobs(), asked).await;
        assert_eq!(ids, given, "{resource}");
        assert_eq!(total, how_many, "{resource}");
    }
}

/// `offset` and `limit` are stated by every request, and a page is 1 to 200
/// jobs.
#[tokio::test]
async fn a_request_that_is_no_list_request_is_refused_before_the_queue_is_asked() {
    for (request, fault) in [
        (json!({ "limit": 1 }), "it has no `payload.offset`"),
        (json!({ "offset": 0 }), "it has no `payload.limit`"),
        (
            json!({ "offset": 0, "limit": 0 }),
            "its `payload.limit` is malformed",
        ),
        (
            json!({ "offset": 0, "limit": 201 }),
            "its `payload.limit` is malformed",
        ),
        (
            json!({ "offset": -1, "limit": 1 }),
            "its `payload.offset` is malformed",
        ),
        (
            json!({ "offset": 0, "limit": 1, "resourceId": ".." }),
            "its `payload.resourceId` is malformed",
        ),
    ] {
        let (replies, asked) = handled(Ok(vec![]), "job:list-requested", request.clone()).await;
        let [reply] = &replies[..] else {
            panic!("one reply, not {replies:?}");
        };
        assert_eq!(
            (reply.channel, Value::Object(reply.payload.clone())),
            refusal(format!(
                "a job:list-requested that is not a JobListRequest: {fault}"
            )),
            "{request}"
        );
        assert_eq!(asked, [] as [&str; 0], "{request}");
    }
}

#[tokio::test]
async fn a_list_the_queue_cannot_give_fails_with_what_the_queue_says() {
    assert_eq!(
        listed(
            Err("the broker is away"),
            json!({ "offset": 0, "limit": 1 })
        )
        .await,
        refusal("the broker is away".to_owned())
    );
}

#[tokio::test]
async fn a_page_larger_than_a_message_may_be_is_refused_and_says_how_large_it_was() {
    let of_length = |length: usize| {
        let mut job = pending("job-1", "res-1", 0);
        job["params"]["instructions"] = json!("x".repeat(length));
        held([job])
    };
    let request = json!({ "offset": 0, "limit": 1 });
    let (_, shortest) = listed(of_length(0), request.clone()).await;
    let fits = LARGEST_MESSAGE - shortest.to_string().len();

    let (channel, payload) = listed(of_length(fits), request.clone()).await;
    assert_eq!(channel, "job:list-result");
    assert_eq!(payload.to_string().len(), LARGEST_MESSAGE);
    assert_eq!(
        listed(of_length(fits + 1), request).await,
        refusal(dispatcher_messages_refusals_list_too_large(
            &(LARGEST_MESSAGE + 1).to_string(),
            &LARGEST_MESSAGE.to_string()
        ))
    );
}

/// Whoever asked for a page that could not be sent is told so, and does not
/// wait for it. That failure, and every other reply, is sent once.
#[tokio::test]
async fn only_a_page_that_could_not_be_sent_has_a_failure_sent_in_its_place() {
    let replies = |channel: &'static str, payload: Value| async move {
        handled(held([pending("job-1", "res-1", 0)]), channel, payload)
            .await
            .0
    };
    let pages = replies("job:list-requested", json!({ "offset": 0, "limit": 1 })).await;
    let failure = pages[0].unsent("it was refused");
    let Value::Object(payload) =
        json!({ "message": dispatcher_messages_refusals_list_not_sent("it was refused") })
    else {
        unreachable!("an object");
    };
    assert_eq!(
        failure,
        Some(Reply {
            channel: "job:list-failed",
            payload,
            correlation_id: Some("c1".to_owned()),
            job_id: None,
        })
    );
    assert_eq!(failure.expect("a failure").unsent("nor was this"), None);

    let mut others = replies("job:status-requested", json!({ "jobId": "job-1" })).await;
    others.extend(
        replies(
            "job:cancel-requested",
            json!({ "jobId": "job-1", "_userId": ALICE }),
        )
        .await,
    );
    let channels: Vec<_> = others.iter().map(|reply| reply.channel).collect();
    assert_eq!(
        channels,
        ["job:status-result", "job:cancel-ok", "job:conclude"]
    );
    assert!(
        others
            .iter()
            .all(|reply| reply.unsent("it was refused").is_none())
    );
}

/// The log names the job of a reply that cannot be sent. A claimed job's
/// payload names it elsewhere than a conclusion's does, so the reply does.
#[tokio::test]
async fn a_reply_about_a_job_names_it() {
    let claim = json!({
        "accepts": [{ "jobType": "mark", "params": { "motivation": "highlighting" } }],
        "_roles": ["xynolog-worker"],
        "_userId": ALICE,
    });
    let asked = json!({ "jobId": "job-1", "_userId": ALICE });
    let cases: [(&str, Value, &[&str]); 3] = [
        ("job:claim", claim, &["job:claimed", "job:assign"]),
        (
            "job:status-requested",
            asked.clone(),
            &["job:status-result"],
        ),
        (
            "job:cancel-requested",
            asked,
            &["job:cancel-ok", "job:conclude"],
        ),
    ];
    for (channel, payload, answered) in cases {
        let (replies, _) = handled(held([pending("job-1", "res-1", 0)]), channel, payload).await;
        let named: Vec<_> = replies
            .iter()
            .map(|reply| (reply.channel, reply.job_id.as_ref().map(JobId::as_str)))
            .collect();
        let expected: Vec<_> = answered.iter().map(|name| (*name, Some("job-1"))).collect();
        assert_eq!(named, expected);
    }
}
