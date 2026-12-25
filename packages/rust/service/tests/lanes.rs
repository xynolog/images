//! The lanes: a lane's work in its order, the lanes beside each other, work
//! done alone, and what closing them gives up.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use xynolog_service::lanes::{Lanes, Stopping};

#[path = "support/logs.rs"]
mod logs;
#[path = "support/turns.rs"]
mod turns;
use logs::log_of_resource;
use turns::turns;

/// A gate that is shut until it is opened, and then stays open.
#[derive(Clone)]
struct Gate(Arc<watch::Sender<bool>>);

impl Gate {
    fn shut() -> Gate {
        Gate(Arc::new(watch::Sender::new(false)))
    }

    fn open(&self) {
        self.0.send_replace(true);
    }

    async fn passed(&self) {
        let mut open = self.0.subscribe();
        open.wait_for(|open| *open)
            .await
            .expect("the gate is held while it is waited on");
    }
}

#[tokio::test]
async fn a_lane_s_work_is_done_one_at_a_time_in_order_and_lanes_work_beside_each_other() {
    let lanes = Lanes::default();
    let done = Arc::new(Mutex::new(Vec::new()));
    let inside = Arc::new(Mutex::new(BTreeMap::from([("a", 0), ("b", 0)])));
    let gate = Gate::shut();
    let work = |lane: &'static str, name: &'static str| {
        let (done, inside, gate) = (done.clone(), inside.clone(), gate.clone());
        lanes.put(&log_of_resource(lane), async move {
            {
                let mut inside = inside.lock().expect("inside");
                *inside.entry(lane).or_default() += 1;
                assert_eq!(inside[lane], 1, "two pieces of one lane's work at once");
            }
            gate.passed().await;
            done.lock().expect("done").push(name);
            *inside.lock().expect("inside").entry(lane).or_default() -= 1;
        });
    };
    for name in ["a1", "a2", "a3"] {
        work("a", name);
    }
    work("b", "b1");
    turns().await;
    // Each lane is in the middle of its first piece: the two work beside each other.
    assert_eq!(
        *inside.lock().expect("inside"),
        BTreeMap::from([("a", 1), ("b", 1)])
    );
    gate.open();
    lanes.settled().await;
    let done = done.lock().expect("done").clone();
    let of_a: Vec<&str> = done
        .iter()
        .copied()
        .filter(|name| name.starts_with('a'))
        .collect();
    assert_eq!(of_a, ["a1", "a2", "a3"]);
    assert!(done.contains(&"b1"));
    lanes.aclose().await;
}

#[tokio::test]
async fn work_run_in_a_lane_answers_what_it_answers_and_fails_as_it_fails() {
    let lanes = Lanes::default();
    assert_eq!(lanes.run(&log_of_resource("a"), async { 7 }).await, Ok(7));
    assert_eq!(
        lanes
            .run(&log_of_resource("a"), async { Err::<u8, _>("not there") })
            .await,
        Ok(Err("not there"))
    );
    // The lane goes on after work that failed.
    assert_eq!(lanes.run(&log_of_resource("a"), async { 7 }).await, Ok(7));
    lanes.aclose().await;
}

#[tokio::test]
async fn work_done_alone_waits_for_every_lane_and_no_lane_starts_until_it_is_over() {
    let lanes = Arc::new(Lanes::default());
    let said = Arc::new(Mutex::new(Vec::new()));
    let (first_may_end, alone_may_end) = (Gate::shut(), Gate::shut());
    let heard = || said.lock().expect("said").clone();

    lanes.put(&log_of_resource("a"), {
        let (said, first_may_end) = (said.clone(), first_may_end.clone());
        async move {
            said.lock().expect("said").push("first begins");
            first_may_end.passed().await;
            said.lock().expect("said").push("first ends");
        }
    });
    turns().await;
    let working_alone = tokio::spawn({
        let (lanes, said, alone_may_end) = (lanes.clone(), said.clone(), alone_may_end.clone());
        async move {
            let _alone = lanes.alone().await;
            said.lock().expect("said").push("alone begins");
            alone_may_end.passed().await;
            said.lock().expect("said").push("alone ends");
        }
    });
    turns().await;
    lanes.put(&log_of_resource("b"), {
        let said = said.clone();
        async move { said.lock().expect("said").push("second") }
    });
    turns().await;
    assert_eq!(heard(), ["first begins"]);

    first_may_end.open();
    turns().await;
    assert_eq!(heard(), ["first begins", "first ends", "alone begins"]);

    alone_may_end.open();
    working_alone.await.expect("the work done alone ends");
    lanes.settled().await;
    assert_eq!(
        heard(),
        [
            "first begins",
            "first ends",
            "alone begins",
            "alone ends",
            "second"
        ]
    );
    lanes.aclose().await;
}

#[tokio::test]
async fn closed_lanes_give_up_what_they_were_doing_and_nobody_is_left_waiting() {
    let lanes = Arc::new(Lanes::default());
    let never = Gate::shut();
    let waits = {
        let never = never.clone();
        move || {
            let never = never.clone();
            async move {
                never.passed().await;
                1
            }
        }
    };
    let waiting = tokio::spawn({
        let (lanes, work) = (lanes.clone(), waits());
        async move { lanes.run(&log_of_resource("a"), work).await }
    });
    turns().await;
    lanes.aclose().await;
    assert_eq!(waiting.await.expect("the wait ends"), Err(Stopping));
    assert_eq!(
        lanes.run(&log_of_resource("a"), waits()).await,
        Err(Stopping)
    );

    lanes.put(&log_of_resource("a"), async {
        panic!("work put on closed lanes was done")
    });
    lanes.settled().await;
}
