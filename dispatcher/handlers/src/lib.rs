//! The dispatcher's handlers (protocol/contract/JOBS.md) and the job queue they
//! drive, held as a contract (`queue::JobQueue`). No broker is anywhere in
//! this crate's dependencies — CI holds that — so a handler can reach the
//! queue only through the trait, and the queue's broker only through its
//! driver, which the dispatcher's binary composes with these.

#![forbid(unsafe_code)]

pub mod admission;
pub mod checkpoint;
pub mod clock;
pub mod conclusion;
pub mod handlers;
pub mod queue;
pub mod record;
pub mod transitions;
