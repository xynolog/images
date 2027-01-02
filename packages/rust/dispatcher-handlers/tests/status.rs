//! What the queue has, as a client is given it below the bus
//! (protocol/contract/JOBS.md § `job:status-requested`,
//! § `job:list-requested`, § `job:workers-requested`): each job as its record
//! states it, less what a `yield` job is made from, all of them a page at a
//! time, in the order they were asked for, and what each account said of its
//! workers.

mod support;

use serde_json::{Value, json};
use support::{ALICE, BOB, CAROL, LARGEST_MESSAGE, World, frame};
use xynolog::service_texts::{
    dispatcher_messages_refusals_job_not_found, dispatcher_messages_refusals_list_not_sent,
};
use xynolog::testing::as_id;
use xynolog::types::JobId;
use xynolog_dispatcher_handlers::handlers::Reply;

const AWAY: &str = "the broker is away";

/// A pending job on `resource`, asked for in the second `created`.
fn pending(id: &str, resource: &str, created: u8) -> Value {
    json!({
        "status": "pending",
        "metadata": {
            "id": id,
            "type": "mark",
            "userId": ALICE,
            "created": format!("2026-10-07T00:00:{created:02}.000Z"),
            "revision": 1,
            "retryCount": 0,
            "maxRetries": 1,
        },
        "params": { "resourceId": resource, "motivation": "highlighting" },
    })
}

/// A running job for a resource with all its own record may state of it.
fn yielding(id: &str, created: u8) -> Value {
    let mut job = pending(id, "res-made", created);
    job["status"] = json!("running");
    job["metadata"]["type"] = json!("yield");
    job["metadata"]["completedUnits"] = json!(["draft"]);
    job["attempt"] = json!(2);
    job["holder"] = json!(BOB);
    job["worker"] = json!("one");
    job["startedAt"] = json!("2026-10-07T00:01:00.000Z");
    job["heardAt"] = json!("2026-10-07T00:01:01.000Z");
    job["progress"] = json!({});
    job["cancelRequested"] = json!({ "by": ALICE, "at": "2026-10-07T00:01:01.000Z" });
    job["lastAttempt"] = json!({
        "attempt": 1, "holder": CAROL, "endedAt": "2026-10-07T00:00:59.000Z", "error": "it broke",
    });
    job["params"] = json!({
        "resourceId": "res-made",
        "yields": "resource",
        "title": "Ouranos",
        "storageUri": "file://ouranos.md",
    });
    job
}

/// A job on `resource` that ended.
fn cancelled(id: &str, resource: &str, created: u8) -> Value {
    let mut job = pending(id, resource, created);
    job["status"] = json!("cancelled");
    job["completedAt"] = json!("2026-10-07T00:02:00.000Z");
    job["cancelRequested"] = json!({ "by": ALICE, "at": "2026-10-07T00:02:00.000Z" });
    job
}

/// What a job for a resource is made from.
fn context() -> Value {
    json!({
        "focus": { "kind": "resource", "resource": {
            "@context": "https://schema.org", "@id": "res-made", "name": "The source",
            "representations": [{ "rel": "display", "mediaType": "text/plain", "checksum": "ab12" }],
        } },
        "graph": { "nodes": [], "edges": [] },
        "metadata": {},
    })
}

/// A dispatcher whose queue has these.
fn held(jobs: impl IntoIterator<Item = Value>) -> World {
    let w = World::new();
    for job in jobs {
        let mut record = json!({ "job": job, "events": 0 });
        if job["metadata"]["type"] == "yield" {
            record["context"] = context();
        }
        w.queue
            .has(serde_json::from_value(record).expect("a job's record"));
    }
    w
}

/// The reply to `payload` on `channel`, asked as the gateway delivers a
/// request: with who asks written on it.
async fn reply(w: &World, channel: &str, mut payload: Value) -> Reply {
    payload["_userId"] = json!(ALICE);
    let reply = w.handlers.take_in(frame(channel, payload)).await;
    let reply = reply.expect("a request is answered");
    assert_eq!(reply.correlation_id.as_deref(), Some("c1"));
    reply
}

async fn replied(w: &World, channel: &str, payload: Value) -> (&'static str, Value) {
    let reply = reply(w, channel, payload).await;
    (reply.channel, Value::Object(reply.payload))
}

async fn listed(w: &World, request: Value) -> (&'static str, Value) {
    replied(w, "job:list-requested", request).await
}

/// A page's jobs, by id, how many jobs it says there are, and the id of the
/// one the next page begins after.
async fn page(w: &World, request: Value) -> (Vec<String>, Value, Value) {
    let (channel, payload) = listed(w, request.clone()).await;
    assert_eq!(channel, "job:list-result", "{payload}");
    let page = &payload["response"];
    assert_eq!(page["limit"], request["limit"]);
    let jobs = page["jobs"].as_array().expect("jobs").iter();
    let ids = jobs.map(|job| job["metadata"]["id"].as_str().expect("an id").to_owned());
    (
        ids.collect(),
        page["total"].clone(),
        page["next"]["id"].clone(),
    )
}

/// The place just after the job `id`, asked for in the second `created`.
fn after(id: &str, created: u8) -> Value {
    json!({ "created": pending(id, "res-1", created)["metadata"]["created"], "id": id })
}

fn refusal(message: String) -> (&'static str, Value) {
    ("job:list-failed", json!({ "message": message }))
}

#[tokio::test]
async fn a_jobs_status_is_its_record_less_what_it_is_made_from() {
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
    for job in [tagging, yielding("job-1", 0)] {
        let w = held([job.clone()]);
        assert_eq!(
            replied(&w, "job:status-requested", json!({ "jobId": "job-1" })).await,
            ("job:status-result", json!({ "response": job }))
        );
    }
}

#[tokio::test]
async fn a_status_that_cannot_be_given_is_refused_and_says_when_there_is_no_such_job() {
    let w = held([]);
    let failed = |message: &str, code: &str| {
        (
            "job:status-failed",
            json!({ "message": message, "code": code }),
        )
    };
    let asked = json!({ "jobId": "job-1" });
    assert_eq!(
        replied(&w, "job:status-requested", asked.clone()).await,
        failed(&dispatcher_messages_refusals_job_not_found(), "not-found")
    );
    w.queue.is_away(Some(AWAY));
    assert_eq!(
        replied(&w, "job:status-requested", asked).await,
        failed(AWAY, "peer-unavailable")
    );
}

#[tokio::test]
async fn a_listed_job_is_as_its_status_is_answered() {
    let (pending, running) = (pending("job-1", "res-1", 0), yielding("job-2", 1));
    let ended = cancelled("job-3", "res-1", 2);
    let w = held([ended.clone(), running.clone(), pending.clone()]);
    assert_eq!(
        listed(&w, json!({ "limit": 200 })).await,
        (
            "job:list-result",
            json!({ "response": { "jobs": [pending, running, ended], "total": 3, "limit": 200 } })
        )
    );
}

/// Whoever asks, and however late each of them said it.
#[tokio::test]
async fn what_each_account_said_of_its_workers_is_given_by_account() {
    let w = held([]);
    for by in [CAROL, BOB] {
        w.registered(by).await;
    }
    let (channel, workers) = replied(&w, "job:workers-requested", json!({})).await;
    assert_eq!(channel, "job:workers-result");
    let accounts = workers["response"]["accounts"].as_array().expect("them");
    let named: Vec<_> = accounts.iter().map(|one| &one["account"]).collect();
    assert_eq!(named, [BOB, CAROL]);
    assert_eq!(accounts[0]["workers"][0]["id"], "one");

    w.queue.is_away(Some(AWAY));
    assert_eq!(
        replied(&w, "job:workers-requested", json!({})).await,
        (
            "job:workers-failed",
            json!({ "message": AWAY, "code": "peer-unavailable" })
        )
    );
}

#[tokio::test]
async fn jobs_are_paged_oldest_first_and_by_id_among_equals() {
    let w = held([
        pending("job-d", "res-1", 7),
        cancelled("job-c", "res-2", 5),
        pending("job-a", "res-1", 9),
        pending("job-b", "res-1", 5),
    ]);
    let every = ["job-b", "job-c", "job-d", "job-a"];
    for (request, given, next) in [
        (json!({ "limit": 200 }), &every[..], Value::Null),
        (json!({ "limit": 4 }), &every[..], Value::Null),
        (json!({ "limit": 1 }), &every[..1], json!("job-b")),
        (
            json!({ "limit": 2, "after": after("job-b", 5) }),
            &every[1..3],
            json!("job-d"),
        ),
        (
            json!({ "limit": 2, "after": after("job-c", 5) }),
            &every[2..],
            Value::Null,
        ),
        (
            json!({ "limit": 1, "after": after("job-a", 9) }),
            &[],
            Value::Null,
        ),
        // A place where there is no job, or none now.
        (
            json!({ "limit": 200, "after": after("job-bb", 5) }),
            &every[1..],
            Value::Null,
        ),
        (
            json!({ "limit": 200, "after": after("job-a", 8) }),
            &every[3..],
            Value::Null,
        ),
    ] {
        assert_eq!(
            page(&w, request.clone()).await,
            (
                given.iter().map(|id| (*id).to_owned()).collect(),
                json!(4),
                next
            ),
            "{request}"
        );
    }

    // Of a resource, the jobs and how many there are, are its own.
    for (resource, given, how_many, next) in [
        ("res-1", &["job-d"][..], 3, json!("job-d")),
        ("res-2", &["job-c"], 1, Value::Null),
        ("res-3", &[], 0, Value::Null),
    ] {
        let asked = json!({ "after": after("job-b", 5), "limit": 1, "resourceId": resource });
        assert_eq!(
            page(&w, asked).await,
            (
                given.iter().map(|id| (*id).to_owned()).collect(),
                json!(how_many),
                next
            ),
            "{resource}"
        );
    }
}

/// `limit` is stated by every request, a page is 1 to 200 jobs, and a place
/// is a moment and a job's id.
#[tokio::test]
async fn a_request_that_is_no_list_request_is_refused_before_the_queue_is_asked() {
    let w = held([]);
    w.queue.is_away(Some(AWAY));
    for (request, fault) in [
        (json!({}), "it has no `payload.limit`"),
        (json!({ "limit": 0 }), "its `payload.limit` is malformed"),
        (json!({ "limit": 201 }), "its `payload.limit` is malformed"),
        (
            json!({ "limit": 1, "after": { "id": "job-1" } }),
            "it has no `payload.after.created`",
        ),
        (
            json!({ "limit": 1, "resourceId": ".." }),
            "its `payload.resourceId` is malformed",
        ),
    ] {
        assert_eq!(
            listed(&w, request.clone()).await,
            refusal(format!(
                "a job:list-requested that is not a JobListRequest: {fault}"
            )),
            "{request}"
        );
    }
}

#[tokio::test]
async fn a_list_the_queue_cannot_give_fails_with_what_the_queue_says() {
    let w = held([]);
    w.queue.is_away(Some(AWAY));
    assert_eq!(
        listed(&w, json!({ "limit": 1 })).await,
        (
            "job:list-failed",
            json!({ "message": AWAY, "code": "peer-unavailable" })
        )
    );
}

/// How long the body is that carries `payload` to the gateway.
fn sent(channel: &str, payload: &Value) -> usize {
    json!({
        "channel": channel,
        "payload": payload,
        "clientId": "00000000-0000-4000-8000-000000000000",
        "correlationId": "c1",
    })
    .to_string()
    .len()
}

/// A message is measured as it is sent, the last byte it may have included.
#[tokio::test]
async fn a_page_has_the_jobs_a_message_can_carry_and_the_next_goes_on_after_them() {
    let of_length = |id: &str, created: u8, length: usize| {
        let mut job = pending(id, "res-1", created);
        job["params"]["instructions"] = json!("x".repeat(length));
        job
    };
    let three = |length: usize| {
        held([
            of_length("job-1", 1, 100),
            of_length("job-2", 2, length),
            pending("job-3", "res-1", 3),
        ])
    };
    let two = json!({ "limit": 2 });
    let (channel, shortest) = listed(&three(0), two.clone()).await;
    let fits = LARGEST_MESSAGE - sent(channel, &shortest);

    let (channel, fullest) = listed(&three(fits), two.clone()).await;
    assert_eq!(sent(channel, &fullest), LARGEST_MESSAGE);
    assert_eq!(
        page(&three(fits), two.clone()).await,
        (
            vec!["job-1".to_owned(), "job-2".to_owned()],
            json!(3),
            json!("job-2")
        )
    );
    assert_eq!(
        page(&three(fits + 1), two.clone()).await,
        (vec!["job-1".to_owned()], json!(3), json!("job-1"))
    );
    assert_eq!(
        page(
            &three(fits + 1),
            json!({ "limit": 2, "after": after("job-1", 1) })
        )
        .await,
        (
            vec!["job-2".to_owned(), "job-3".to_owned()],
            json!(3),
            Value::Null
        )
    );

    // One no message can carry is passed over, and counted.
    let too_large = three(LARGEST_MESSAGE);
    assert_eq!(
        page(&too_large, two).await,
        (
            vec!["job-1".to_owned(), "job-3".to_owned()],
            json!(3),
            Value::Null
        )
    );
}

/// Whoever asked for a page that could not be sent is told so, and does not
/// wait for it. That failure, and every other reply, is sent once.
#[tokio::test]
async fn only_a_page_that_could_not_be_sent_has_a_failure_sent_in_its_place() {
    let w = held([pending("job-1", "res-1", 0)]);
    let page = reply(&w, "job:list-requested", json!({ "limit": 1 })).await;
    let failure = page.unsent("it was refused");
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

    let status = reply(&w, "job:status-requested", json!({ "jobId": "job-1" })).await;
    assert_eq!(status.unsent("it was refused"), None);
}

/// The log names the job of a reply that cannot be sent.
#[tokio::test]
async fn a_reply_about_a_job_names_it() {
    let w = held([pending("job-1", "res-1", 0)]);
    w.registered(BOB).await;
    let of = json!({ "jobId": "job-1" });
    let taken = json!({ "jobId": "job-1", "lastAttempt": 0 });
    let ended = json!({ "jobId": "job-1", "attempt": 1, "outcome": "completed" });
    for (channel, payload, answered) in [
        ("job:status-requested", of.clone(), "job:status-result"),
        ("job:take", taken, "job:take-ok"),
        ("job:settle", ended, "job:settle-ok"),
        ("job:cancel-requested", of, "job:cancel-ok"),
    ] {
        let reply = reply(&w, channel, payload).await;
        assert_eq!(
            (reply.channel, reply.job_id),
            (answered, Some(as_id::<JobId>("job-1")))
        );
    }
}
