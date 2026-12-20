//! Where a job says where it stands: a percentage, a message that is a code
//! with its values, and what else the job's kind states.

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use xynolog::claims::Held;
use xynolog::types::{JobProgress, JobProgressMessage};

/// What a job's work says its reports to. Saying one is not awaited: it is
/// said while a model is being asked, and the work does not wait for it to be
/// taken.
pub(crate) struct Reports(UnboundedSender<JobProgress>);

/// The reports a job's work has said, in the order it said them.
pub(crate) struct Told(UnboundedReceiver<JobProgress>);

/// What a job's work says its reports to, and where they are then to be had.
pub(crate) fn reports() -> (Reports, Told) {
    let (saying, told) = unbounded_channel();
    (Reports(saying), Told(told))
}

impl Reports {
    pub(crate) fn say(&self, report: JobProgress) {
        self.0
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
