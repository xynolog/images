use super::{Locks, locked};
use futures::{FutureExt, poll};
use std::collections::BTreeSet;
use std::pin::pin;

fn is_held(locks: &Locks, name: &str) -> bool {
    locks.hold(name).now_or_never().is_none()
}

fn entries(locks: &Locks) -> BTreeSet<String> {
    locked(&locks.0).keys().cloned().collect()
}

#[tokio::test]
async fn a_name_is_held_by_one_at_a_time_and_another_name_without_waiting_for_it() {
    let locks = Locks::default();
    let first = locks.hold("a").await;
    let mut second = pin!(locks.hold("a"));
    assert!(poll!(second.as_mut()).is_pending(), "the first holds it");
    assert!(!is_held(&locks, "b"), "nobody holds the other name");
    drop(first);
    let _second = second
        .now_or_never()
        .expect("the second holds it once the first lets it go");
    assert!(is_held(&locks, "a"), "a third waits for the second");
}

#[tokio::test]
async fn names_are_taken_in_their_order_each_once_the_one_before_it_is_held() {
    let locks = Locks::default();
    let first = locks.hold("a").await;
    let mut both = pin!(locks.hold_all(["b", "a"].into_iter().collect()));
    assert!(poll!(both.as_mut()).is_pending(), "it waits for a");
    assert!(!is_held(&locks, "b"), "it does not hold b while it does");
    drop(first);
    let _both = both.now_or_never().expect("nobody else holds either");
    for name in ["a", "b"] {
        assert!(is_held(&locks, name), "{name} is held");
    }
}

#[tokio::test]
async fn a_name_is_kept_while_it_is_held_or_waited_for_and_no_longer() {
    let locks = Locks::default();
    let first = locks.hold("a").await;
    let mut second = pin!(locks.hold("a"));
    assert!(poll!(second.as_mut()).is_pending());
    drop(first);
    let _b = locks.hold("b").await;
    assert_eq!(entries(&locks), ["a", "b"].map(str::to_owned).into());
    drop(second.now_or_never().expect("nobody else holds it"));
    let _c = locks.hold("c").await;
    assert_eq!(entries(&locks), ["b", "c"].map(str::to_owned).into());
}
