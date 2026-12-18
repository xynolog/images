//! Neo4j's Bolt protocol, as a graph store speaks it to one Neo4j.
//!
//! A [`pool::Pool`] holds at most a fixed number of [`connection::Connection`]s
//! to the [`server::Server`] it was given, and lends one to a task at a time:
//! a Bolt connection carries one exchange after another, never two at once.
//! A connection runs a statement on its own (RUN and PULL, in a transaction
//! the server commits) or opens a [`connection::Transaction`] (BEGIN, then
//! statements, then COMMIT or ROLLBACK). COMMIT, and a statement on its
//! own, hand back the [`bookmark::Bookmark`] of the transaction committed;
//! BEGIN, and a statement on its own, wait for the bookmarks they are
//! handed. A FAILURE comes back as
//! [`error::BoltError::Failure`], with Neo4j's code and message, once the
//! connection has been RESET and is ready again.
//!
//! Connections are direct: to the one server named, plain (`bolt`) or over
//! TLS, the server's certificate verified against the roots the platform
//! trusts (`bolt+s`). No certificate is taken unverified (there is no
//! `bolt+ssc`), and there is no routing among the members of a cluster.
//!
//! The versions spoken are [`version::Version`]'s: the Bolt 5 versions Neo4j
//! 5.26 offers. What Bolt and PackStream state is from Neo4j's documentation,
//! <https://neo4j.com/docs/bolt/current/>; the live leg
//! (`examples/bolt_live.rs`) holds every message and marker written here
//! against the Neo4j the launcher runs.

pub mod bookmark;
mod chunk;
pub mod connection;
pub mod error;
mod message;
mod packstream;
pub mod pool;
pub mod server;
mod tls;
pub mod value;
pub mod version;
