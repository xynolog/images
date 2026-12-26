//! The catalog, and the list of conversations, read whole: a page at a time,
//! and a page asked for again while the Archivist is not there.

use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use xynolog::bus::{Bus, reply_channels_for};
use xynolog::channels::{BrowseConversationsRequested, BrowseResourcesRequested, Channel};
use xynolog::errors::{BusRequestErrorCode, RequestFailure};
use xynolog::testing::faulty_transport::FaultyTransport;
use xynolog::timing::ClientTiming;
use xynolog_service::catalog;

#[path = "support/pass_time.rs"]
mod pass_time;
#[path = "support/turns.rs"]
mod turns;
use pass_time::pass_time;
use turns::turns;

const OPERATION: &str = BrowseResourcesRequested::NAME;

/// A resource as the catalog answers it, with no more said of it than a
/// description must.
fn described(resource: &str) -> Value {
    json!({"@context": "https://schema.org", "@id": resource, "name": format!("Name of {resource}"), "representations": []})
}

/// What answers for the catalog: `held` resources, a page at a time, and
/// nothing while it is `away`.
struct Archivist {
    away: Arc<AtomicBool>,
    /// The failure it answers every request with, when it answers with one
    /// that is not its being away.
    failing: Arc<Mutex<Option<Value>>>,
    asked: Arc<Mutex<Vec<Map<String, Value>>>>,
    bus: Bus,
}

impl Archivist {
    fn holding(held: usize) -> Archivist {
        let resources: Vec<Value> = (0..held)
            .map(|number| described(&format!("res-{number}")))
            .collect();
        let transport = FaultyTransport::answering(
            &reply_channels_for(&[OPERATION]),
            Vec::new(),
            move |operation, payload| {
                assert_eq!(operation, OPERATION);
                let at =
                    |key: &str| payload[key].as_u64().expect("a page is asked by number") as usize;
                let (offset, limit) = (at("offset"), at("limit"));
                let page: Vec<Value> = resources.iter().skip(offset).take(limit).cloned().collect();
                Ok(Some(
                    json!({"resources": page, "total": resources.len(), "offset": offset, "limit": limit}),
                ))
            },
        );
        let (away, failing, asked) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new(None)),
            Arc::new(Mutex::new(Vec::new())),
        );
        transport.refuse_when({
            let (away, failing, asked) = (away.clone(), failing.clone(), asked.clone());
            move |operation, payload| {
                assert_eq!(operation, OPERATION);
                asked.lock().expect("asked").push(payload.clone());
                if away.load(Ordering::SeqCst) {
                    return Some(json!({"code": "peer-unavailable", "message": "nothing answers"}));
                }
                failing.lock().expect("failing").clone()
            }
        });
        let bus = Bus::new(Arc::new(transport), ClientTiming::default());
        Archivist {
            away,
            failing,
            asked,
            bus,
        }
    }

    fn asked(&self) -> Vec<Map<String, Value>> {
        self.asked.lock().expect("asked").clone()
    }

    fn offsets(&self) -> Vec<u64> {
        self.asked()
            .iter()
            .map(|asked| asked["offset"].as_u64().expect("an offset"))
            .collect()
    }
}

#[tokio::test]
async fn the_catalog_is_asked_for_two_hundred_at_a_time_until_every_resource_is_read() {
    let archivist = Archivist::holding(450);
    let read = catalog::resources(&archivist.bus, &CancellationToken::new(), None)
        .await
        .expect("the catalog is read");
    let ids: Vec<&str> = read.iter().map(|resource| resource.id.as_str()).collect();
    let held: Vec<String> = (0..450).map(|number| format!("res-{number}")).collect();
    assert_eq!(ids, held);
    let pages: Vec<(u64, u64)> = archivist
        .asked()
        .iter()
        .map(|asked| {
            (
                asked["offset"].as_u64().expect("an offset"),
                asked["limit"].as_u64().expect("a limit"),
            )
        })
        .collect();
    assert_eq!(pages, [(0, 200), (200, 200), (400, 200)]);
}

#[tokio::test]
async fn a_catalog_of_nothing_is_one_page_of_nothing() {
    let archivist = Archivist::holding(0);
    let read = catalog::resources(&archivist.bus, &CancellationToken::new(), None)
        .await
        .expect("the catalog is read");
    assert!(read.is_empty());
    assert_eq!(archivist.asked().len(), 1);
}

#[tokio::test]
async fn a_page_of_nothing_ends_the_read_whatever_total_the_archivist_states() {
    // A total that no page ever reaches would otherwise be asked after for ever.
    let transport =
        FaultyTransport::answering(&reply_channels_for(&[OPERATION]), Vec::new(), |_, _| {
            Ok(Some(
                json!({"resources": [], "total": 7, "offset": 0, "limit": 200}),
            ))
        });
    let bus = Bus::new(Arc::new(transport.clone()), ClientTiming::default());
    let read = catalog::resources(&bus, &CancellationToken::new(), None)
        .await
        .expect("the catalog is read");
    assert!(read.is_empty());
    assert_eq!(transport.request_log().len(), 1);
}

#[tokio::test]
async fn which_resources_are_asked_for_is_stated_in_each_request_and_nothing_is_stated_for_every_one()
 {
    for (archived, stated) in [
        (Some(false), json!({"archived": false})),
        (Some(true), json!({"archived": true})),
        (None, json!({})),
    ] {
        let archivist = Archivist::holding(201);
        catalog::resources(&archivist.bus, &CancellationToken::new(), archived)
            .await
            .expect("the catalog is read");
        let asked_for = |offset: u64| {
            let mut asked = stated.as_object().expect("an object").clone();
            asked.insert("offset".to_owned(), json!(offset));
            asked.insert("limit".to_owned(), json!(200));
            asked
        };
        assert_eq!(
            archivist.asked(),
            [asked_for(0), asked_for(200)],
            "{archived:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_page_nobody_answers_is_asked_for_again_and_the_pages_before_it_are_not() {
    let archivist = Arc::new(Archivist::holding(250));
    archivist.away.store(true, Ordering::SeqCst);
    let reading = tokio::spawn({
        let archivist = archivist.clone();
        async move { catalog::resources(&archivist.bus, &CancellationToken::new(), None).await }
    });
    turns().await;
    // The second wait is at most two seconds: by then the first page has been asked for three times.
    pass_time(Duration::from_secs(3), Duration::from_millis(500)).await;
    assert!(!reading.is_finished());
    assert_eq!(archivist.offsets(), [0, 0, 0]);

    archivist.away.store(false, Ordering::SeqCst);
    pass_time(Duration::from_secs(4), Duration::from_millis(500)).await;
    let read = reading
        .await
        .expect("the read ends")
        .expect("the catalog is read");
    assert_eq!(read.len(), 250);
    assert_eq!(archivist.offsets(), [0, 0, 0, 0, 200]);
}

#[tokio::test]
async fn a_page_that_fails_another_way_is_not_asked_for_again() {
    let archivist = Archivist::holding(3);
    *archivist.failing.lock().expect("failing") =
        Some(json!({"code": "internal", "message": "the view could not be read"}));
    let failure = catalog::resources(&archivist.bus, &CancellationToken::new(), None)
        .await
        .expect_err("the page fails");
    assert!(matches!(failure, RequestFailure::Bus(_)), "{failure:?}");
    assert!(
        failure.to_string().contains("the view could not be read"),
        "{failure}"
    );
    assert_eq!(archivist.asked().len(), 1);
}

#[tokio::test]
async fn once_the_service_is_stopping_a_page_nobody_answers_is_not_asked_for_again() {
    let archivist = Arc::new(Archivist::holding(3));
    archivist.away.store(true, Ordering::SeqCst);
    let stopping = CancellationToken::new();
    let reading = tokio::spawn({
        let (archivist, stopping) = (archivist.clone(), stopping.clone());
        async move { catalog::resources(&archivist.bus, &stopping, None).await }
    });
    turns().await;
    assert_eq!(archivist.asked().len(), 1);

    stopping.cancel();
    let refused = reading
        .await
        .expect("the read ends")
        .expect_err("the page is not answered");
    assert!(
        matches!(&refused, RequestFailure::Bus(failure) if failure.code == BusRequestErrorCode::PeerUnavailable),
        "{refused:?}"
    );
    assert_eq!(archivist.asked().len(), 1);
}

/// What answers for the list of conversations: those of `listed`, the last one
/// added to first, and `total` as how many it has. Once its first page is
/// answered, its last conversation is added to.
fn conversations(listed: usize, total: usize) -> FaultyTransport {
    let mut listed: Vec<String> = (0..listed).map(|number| format!("c-{number}")).collect();
    let mut is_added_to = false;
    let listed = Mutex::new(move |offset: usize, limit: usize| {
        let page: Vec<String> = listed.iter().skip(offset).take(limit).cloned().collect();
        if !std::mem::replace(&mut is_added_to, true) {
            listed.rotate_right(1);
        }
        page
    });
    FaultyTransport::answering(
        &reply_channels_for(&[BrowseConversationsRequested::NAME]),
        Vec::new(),
        move |operation, payload| {
            assert_eq!(operation, BrowseConversationsRequested::NAME);
            let at = |key: &str| payload[key].as_u64().expect("a page is asked by number") as usize;
            let page = (listed.lock().expect("the list"))(at("offset"), at("limit"));
            let page: Vec<Value> = page
                .into_iter()
                .map(|id| {
                    json!({
                        "conversationId": id,
                        "title": "Rivers",
                        "began": "2020-03-04T05:06:07.000Z",
                        "lastAddedTo": "2020-03-04T05:06:07.000Z",
                        "writers": [{"@type": "Person", "@id": "did:web:example.org:users:ada"}],
                    })
                })
                .collect();
            Ok(Some(
                json!({"conversations": page, "total": total, "offset": payload["offset"], "limit": payload["limit"]}),
            ))
        },
    )
}

/// The ids of the conversations read of what `transport` answers, and the
/// place in the list and the size of each page asked for.
async fn conversations_read(transport: FaultyTransport) -> (BTreeSet<String>, Vec<Value>) {
    let bus = Bus::new(Arc::new(transport.clone()), ClientTiming::default());
    let read = catalog::conversations(&bus, &CancellationToken::new())
        .await
        .expect("the list is read");
    let asked = transport.request_log();
    (
        read.into_iter().map(String::from).collect(),
        asked.iter().map(|asked| json!(asked.payload)).collect(),
    )
}

/// It moves from the page not yet asked for to the one already answered.
#[tokio::test]
async fn a_conversation_added_to_while_the_list_is_read_is_read_too() {
    let (read, asked) = conversations_read(conversations(250, 250)).await;
    let every: BTreeSet<String> = (0..250).map(|number| format!("c-{number}")).collect();
    assert_eq!(read, every);
    let page = |offset: u64| json!({"offset": offset, "limit": 200});
    assert_eq!(asked, [page(0), page(200), page(0), page(200)]);
}

#[tokio::test]
async fn a_list_of_one_page_is_asked_for_once() {
    let (read, asked) = conversations_read(conversations(3, 3)).await;
    assert_eq!(read.len(), 3);
    assert_eq!(asked, [json!({"offset": 0, "limit": 200})]);
}

#[tokio::test]
async fn a_list_shorter_than_the_archivist_states_is_read_again_until_that_brings_nothing() {
    let (read, asked) = conversations_read(conversations(3, 7)).await;
    assert_eq!(read.len(), 3);
    let page = |offset: u64| json!({"offset": offset, "limit": 200});
    assert_eq!(asked, [page(0), page(3), page(0), page(3)]);
}
