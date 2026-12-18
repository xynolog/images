//! A bounded pool of connections to one server, for many tasks at once.
//!
//! A Bolt connection carries one exchange after another, so a task holds one
//! for as long as it asks: a statement, or a whole transaction. The pool
//! holds at most `size` connections, opening one only when none is idle and
//! fewer than `size` are lent; a task past that waits for one to be given
//! back, in the order the tasks asked. An idle connection the server has
//! closed is found so when it is next reached for, and dropped.

use std::num::NonZeroUsize;
use std::ops::{Deref, DerefMut};
use std::sync::Mutex;

use tokio::sync::{Semaphore, SemaphorePermit};
use tokio_rustls::TlsConnector;

use crate::connection::Connection;
use crate::error::BoltError;
use crate::server::Server;
use crate::tls;

pub struct Pool {
    server: Server,
    tls: Option<TlsConnector>,
    idle: Mutex<Vec<Connection>>,
    turns: Semaphore,
}

impl Pool {
    /// A pool of at most `size` connections to `server`. None is opened yet.
    pub fn new(server: Server, size: NonZeroUsize) -> Result<Pool, BoltError> {
        let tls = tls::connector(server.transport)?;
        Ok(Pool {
            server,
            tls,
            idle: Mutex::new(Vec::new()),
            turns: Semaphore::new(size.get()),
        })
    }

    /// A connection, ready, for this task alone until the [`Pooled`] is
    /// dropped: an idle one the server has left open, or else a new one. It
    /// goes back to the pool only if it is ready then; one left
    /// mid-exchange, with a transaction open or broken is closed instead.
    pub async fn get(&self) -> Result<Pooled<'_>, BoltError> {
        let turn = self
            .turns
            .acquire()
            .await
            .expect("the pool's turns are never closed");
        let connection = match self.quiet_idle() {
            Some(connection) => connection,
            None => Connection::open(&self.server, self.tls.as_ref()).await?,
        };
        Ok(Pooled {
            pool: self,
            connection: Some(connection),
            _turn: turn,
        })
    }

    /// GOODBYE on every connection the pool holds. A connection still lent
    /// can't be: the pool is not dropped while one is.
    pub async fn close(self) -> Result<(), BoltError> {
        let idle = std::mem::take(&mut *self.idle());
        let mut first_error = None;
        for connection in idle {
            if let Err(error) = connection.goodbye().await {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// The idle connection given back last that the server has neither
    /// closed nor sent anything since. Those passed over are dropped, with
    /// no GOODBYE: none is owed to a server that has closed, or that sent
    /// what it was not asked for.
    fn quiet_idle(&self) -> Option<Connection> {
        let mut idle = self.idle();
        while let Some(mut connection) = idle.pop() {
            if connection.quiet() {
                return Some(connection);
            }
        }
        None
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<Connection>> {
        self.idle
            .lock()
            .expect("no holder of the pool's lock panicked")
    }
}

/// A connection lent by a [`Pool`].
pub struct Pooled<'p> {
    pool: &'p Pool,
    connection: Option<Connection>,
    _turn: SemaphorePermit<'p>,
}

impl Deref for Pooled<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.connection
            .as_ref()
            .expect("a lent connection is held until it is given back")
    }
}

impl DerefMut for Pooled<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.connection
            .as_mut()
            .expect("a lent connection is held until it is given back")
    }
}

impl Drop for Pooled<'_> {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take()
            && connection.reusable()
        {
            self.pool.idle().push(connection);
        }
    }
}

#[cfg(test)]
mod tests;
