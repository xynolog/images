//! How much a Librarian takes on at once
//! (protocol/contract/LIBRARIAN.md § Order).

use std::sync::{Arc, Mutex};

use tokio::sync::Semaphore;
use xynolog_librarian_answers::places::{Full, Places};

/// Work that says when it is begun, and is done when a test lets it be.
#[derive(Clone)]
struct Work {
    places: Places,
    begun: Arc<Mutex<Vec<String>>>,
    let_go: Arc<Semaphore>,
}

impl Work {
    fn with(at_once: usize, waiting: usize) -> Work {
        Work {
            places: Places::new(at_once, waiting),
            begun: Arc::default(),
            let_go: Arc::new(Semaphore::new(0)),
        }
    }

    fn put(&self, kind: &'static str, turn: Option<&str>, name: &str) {
        let (begun, let_go) = (self.begun.clone(), self.let_go.clone());
        let name = name.to_owned();
        self.places.put(kind, turn, |place| async move {
            let said = match place {
                Ok(()) => name,
                Err(Full) => format!("no place for {name}"),
            };
            begun.lock().expect("held").push(said);
            if place.is_ok() {
                let_go.acquire().await.expect("open").forget();
            }
        });
    }

    /// What has begun since this was last asked, in order.
    async fn begun(&self) -> Vec<String> {
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        std::mem::take(&mut *self.begun.lock().expect("held"))
    }

    /// Let the work that has waited longest to be done be done.
    async fn done(&self) -> Vec<String> {
        self.let_go.add_permits(1);
        self.begun().await
    }
}

#[tokio::test]
async fn as_many_are_in_hand_as_may_be_and_the_next_is_begun_when_one_is_done_in_the_order_they_came()
 {
    let work = Work::with(2, 3);
    for name in ["a", "b", "c", "d", "e"] {
        work.put("search", None, name);
    }
    assert_eq!(work.begun().await, ["a", "b"]);
    assert_eq!(work.done().await, ["c"]);
    assert_eq!(work.done().await, ["d"]);
    assert_eq!(work.done().await, ["e"]);
    assert_eq!(work.done().await, [""; 0]);
}

#[tokio::test]
async fn what_comes_when_no_more_may_wait_is_told_so_at_once_and_one_that_comes_later_waits() {
    let work = Work::with(1, 1);
    for name in ["a", "b", "c"] {
        work.put("search", None, name);
    }
    assert_eq!(work.begun().await, ["a", "no place for c"]);
    assert_eq!(work.done().await, ["b"]);
    work.put("search", None, "d");
    assert_eq!(work.begun().await, [""; 0]);
    assert_eq!(work.done().await, ["d"]);
}

#[tokio::test]
async fn each_kind_has_places_of_its_own() {
    let work = Work::with(1, 0);
    work.put("search", None, "a search");
    work.put("gather", None, "a gather");
    work.put("gather", None, "another gather");
    assert_eq!(
        work.begun().await,
        ["a search", "a gather", "no place for another gather"]
    );
}

#[tokio::test]
async fn what_takes_turns_waits_for_the_one_before_it_and_holds_up_none_of_another_turn() {
    let work = Work::with(2, 4);
    work.put("gather", Some("quay"), "quay 1");
    work.put("gather", Some("quay"), "quay 2");
    work.put("gather", Some("quay"), "quay 3");
    work.put("gather", Some("ferry"), "ferry 1");
    work.put("gather", Some("rock"), "rock 1");
    assert_eq!(work.begun().await, ["quay 1", "ferry 1"]);
    // The quay's turn and a place are free: its next came before the rock.
    assert_eq!(work.done().await, ["quay 2"]);
    // The ferry is done, and the quay's third still waits for its second.
    assert_eq!(work.done().await, ["rock 1"]);
    assert_eq!(work.done().await, ["quay 3"]);
}

#[tokio::test]
async fn one_that_waits_for_its_turn_is_one_of_those_that_wait() {
    let work = Work::with(3, 1);
    work.put("gather", Some("quay"), "quay 1");
    work.put("gather", Some("quay"), "quay 2");
    work.put("gather", Some("quay"), "quay 3");
    work.put("gather", Some("ferry"), "ferry 1");
    assert_eq!(
        work.begun().await,
        ["quay 1", "no place for quay 3", "ferry 1"]
    );
}

#[tokio::test]
async fn work_that_panics_gives_back_its_place_and_its_turn() {
    let work = Work::with(1, 1);
    work.places.put("gather", Some("quay"), |_| async {
        panic!("a test's work panics")
    });
    work.put("gather", Some("quay"), "quay 2");
    assert_eq!(work.begun().await, ["quay 2"]);
}

#[tokio::test]
async fn closed_places_give_up_what_is_in_hand_and_what_waits_and_take_nothing_more() {
    let work = Work::with(1, 1);
    work.put("gather", None, "a");
    work.put("gather", None, "b");
    assert_eq!(work.begun().await, ["a"]);
    work.places.aclose().await;
    work.put("gather", None, "c");
    assert_eq!(work.done().await, [""; 0]);
    // Nothing that was given up holds what it was given.
    assert_eq!(Arc::strong_count(&work.begun), 1);
}
