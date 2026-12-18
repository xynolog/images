//! A bounded pool of connections to one server, for many tasks at once.

use std::marker::PhantomData;
use std::num::NonZeroUsize;
use std::ops::{Deref, DerefMut};

use crate::connection::Connection;
use crate::error::BoltError;
use crate::server::Server;

pub struct Pool {}

impl Pool {
    /// A pool of at most `size` connections to `server`. None is opened yet.
    pub fn new(_server: Server, _size: NonZeroUsize) -> Result<Pool, BoltError> {
        todo!("a pool")
    }

    /// A connection, ready, for this task alone until the [`Pooled`] is dropped.
    pub async fn get(&self) -> Result<Pooled<'_>, BoltError> {
        todo!("a connection lent")
    }

    /// GOODBYE on every connection the pool holds.
    pub async fn close(self) -> Result<(), BoltError> {
        todo!("GOODBYE")
    }
}

/// A connection lent by a [`Pool`].
pub struct Pooled<'p> {
    pool: PhantomData<&'p Pool>,
}

impl Deref for Pooled<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        todo!("the connection lent from {:p}", &self.pool)
    }
}

impl DerefMut for Pooled<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        todo!("the connection lent")
    }
}
