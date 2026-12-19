//! Being told to stop: SIGTERM, as a supervisor stops a service, or SIGINT.

use std::io;
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;

/// Cancelled once the process is told to stop. It is heard from the moment
/// this answers: a signal sent before the first wait on the token is not
/// lost, and does not end the process by itself.
pub fn told_to_stop() -> io::Result<CancellationToken> {
    let heard = |kind| {
        signal(kind).map_err(|e| io::Error::other(format!("cannot hear being told to stop: {e}")))
    };
    let mut terminate = heard(SignalKind::terminate())?;
    let mut interrupt = heard(SignalKind::interrupt())?;
    let stopping = CancellationToken::new();
    let told = stopping.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        told.cancel();
    });
    Ok(stopping)
}
