//! The clock under a test that waits: on a stand-in, which answers in its
//! own time, and on what a driver waits between its askings, which is moved
//! by hand.

use std::future::Future;
use std::pin::pin;
use std::time::Duration;

/// A step of `hurried`'s clock, where what is waited is minutes.
pub const LONG: Duration = Duration::from_millis(250);

/// `asked`, on a clock moved by hand a `step` at a time while what it waits
/// for of the stand-in comes in its own time.
///
/// A paused clock runs ahead to the next timer whenever every task waits,
/// and a task that waits on a socket is one: the driver's bounds on a
/// request would end it. It stands still while a thread is asked to work.
///
/// A moment the machine is busy is many steps here, so a wait is held from
/// below, and from above by no less than ten steps. A machine that stops for
/// a while stops this clock too.
pub async fn hurried<T>(step: Duration, asked: impl Future<Output = T>) -> T {
    stepped(|| step, asked).await
}

/// `asked`, as `hurried` runs it, each step as long as `step` says as it
/// comes.
pub async fn stepped<T>(mut step: impl FnMut() -> Duration, asked: impl Future<Output = T>) -> T {
    let mut asked = pin!(asked);
    loop {
        let settled = tokio::task::spawn_blocking(|| {
            std::thread::sleep(Duration::from_millis(2));
        });
        tokio::select! {
            biased;
            answer = &mut asked => return answer,
            settled = settled => settled.expect("a thread that slept"),
        }
        tokio::time::advance(step()).await;
    }
}

/// `asked`, on a paused clock that stands still: it ends only where it
/// waits for nothing but the stand-in.
pub async fn at_once<T>(asked: impl Future<Output = T>) -> T {
    let (ended, asking) = std::sync::mpsc::channel::<()>();
    let standing = tokio::task::spawn_blocking(move || {
        // Until `ended` is dropped, or it has waited so long that it waits for the clock.
        let _ = asking.recv_timeout(Duration::from_secs(60));
    });
    tokio::select! {
        answer = asked => {
            drop(ended);
            answer
        }
        _ = standing => panic!("it waits on a clock that stands still"),
    }
}

/// `asked`, which is not to take long: a minute, so that a machine that
/// stops for a while fails no test.
pub async fn soon<T>(asked: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(60), asked)
        .await
        .expect("an end within a minute")
}

/// Long enough, in real time, for what is on a socket of this machine to be
/// read.
pub async fn settle() {
    tokio::time::sleep(Duration::from_millis(30)).await;
}
