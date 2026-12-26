//! Where a job says where it stands: a percentage, a message that is a code
//! with its values, and what else the job's kind states.

use std::sync::Mutex;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, interval_at};
use xynolog::claims::Held;
use xynolog::timing::INFERENCE_HEARTBEAT;
use xynolog::types::{JobProgress, JobProgressMessage};

/// What a job's work says its reports to. Saying one is not awaited: it is
/// said while a model is being asked, and the work does not wait for it to be
/// taken.
pub(crate) struct Reports {
    saying: UnboundedSender<JobProgress>,
    last: Mutex<Option<JobProgress>>,
}

/// The reports a job's work has said, in the order it said them.
pub(crate) struct Told(UnboundedReceiver<JobProgress>);

/// What a job's work says its reports to, and where they are then to be had.
pub(crate) fn reports() -> (Reports, Told) {
    let (saying, told) = unbounded_channel();
    let last = Mutex::new(None);
    (Reports { saying, last }, Told(told))
}

impl Reports {
    pub(crate) fn say(&self, report: JobProgress) {
        *self.last.lock().expect("nothing panics over a report") = Some(report.clone());
        self.send(report);
    }

    /// Says again what the job last said, where it has said anything: it is
    /// still at work, and nothing of how far it has got is new.
    pub(crate) fn say_again(&self) {
        let last = self.last.lock().expect("nothing panics over a report");
        if let Some(report) = last.clone() {
            self.send(report);
        }
    }

    /// Awaits `commit`, a commit of the job's annotations, and says again
    /// every [`INFERENCE_HEARTBEAT`] what the job last said. A commit may wait
    /// for the record as long as whoever follows the job waits for word of it
    /// (WORKER-SERVICE.md, F16).
    pub(crate) async fn while_committing<Ended>(
        &self,
        commit: impl Future<Output = Ended>,
    ) -> Ended {
        let mut commit = Box::pin(commit);
        let mut beat = interval_at(Instant::now() + INFERENCE_HEARTBEAT, INFERENCE_HEARTBEAT);
        loop {
            tokio::select! {
                biased;
                ended = &mut commit => return ended,
                _ = beat.tick() => self.say_again(),
            }
        }
    }

    fn send(&self, report: JobProgress) {
        self.saying
            .send(report)
            .expect("the reports are sent for as long as the work runs");
    }
}

/// Does `job`'s `work`, and sends each report it makes to the gateway, in the
/// order they are made. The work holds the [`Reports`] that `told` is of, and
/// lets go of them as it ends.
///
/// Answers as the work ended, once every report has been taken, or could not
/// be: so none is lost to the settling that follows. A report is no part of
/// the work. One the gateway did not take fails nothing, and the transport
/// tells of it.
pub(crate) async fn reported<Description, Done>(
    job: &Held<Description>,
    mut told: Told,
    work: impl Future<Output = Done>,
) -> Done {
    let sending = async {
        while let Some(report) = told.0.recv().await {
            let _untaken = job.progress(report).await;
        }
    };
    let (ended, ()) = tokio::join!(work, sending);
    ended
}

/// A report of `percentage` that says `message`.
pub(crate) fn report(percentage: f64, message: JobProgressMessage) -> JobProgress {
    JobProgress {
        message: Some(message),
        ..JobProgress::new(percentage)
    }
}

/// `share` of `span` more than `from`, as a report's percentage, to the
/// nearest whole number: one halfway between two goes to the greater.
pub(crate) fn percentage(from: u8, span: u8, share: f64) -> f64 {
    let more = share * f64::from(span);
    let below = more.floor();
    let rounded = if more - below >= 0.5 {
        below + 1.0
    } else {
        below
    };
    f64::from(from) + rounded
}
