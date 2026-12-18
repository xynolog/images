//! Which idle connection the pool lends again: one the server has left open
//! and said nothing on since, and else a new one. The idle connections are
//! signed in over `duplex`, against a scripted peer, so a server's closing is
//! its peer dropped, seen at once; a new one is opened against a listener
//! that signs it in. The live leg holds the same against a connection Neo4j
//! has killed.

use std::num::NonZeroUsize;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, duplex};
use tokio::net::TcpListener;

use super::Pool;
use crate::chunk;
use crate::connection::Connection;
use crate::packstream::pack_string;
use crate::server::{Server, Transport};
use crate::version::{Version, Versions};

/// A server reached at `port` on this host, that speaks Bolt 5.0 alone, so
/// that HELLO signs in with no LOGON.
fn server(port: u16) -> Server {
    Server {
        host: "127.0.0.1".to_owned(),
        port,
        transport: Transport::Plain,
        user: "neo4j".to_owned(),
        password: "secret".to_owned(),
        database: "neo4j".to_owned(),
        versions: Versions::only(Version::V5_0),
    }
}

/// HELLO's SUCCESS, chunked: `{connection_id: id}`.
fn welcomed(id: &str) -> Vec<u8> {
    let mut success = vec![0xB1, 0x70, 0xA1];
    pack_string("connection_id", &mut success).expect("a key");
    pack_string(id, &mut success).expect("an id");
    let mut chunked = Vec::new();
    chunk::chunk(&success, &mut chunked);
    chunked
}

/// The peer's side of signing in: the handshake, Bolt 5.0 chosen, then
/// HELLO, answered SUCCESS with `id`.
async fn sign_in(peer: &mut (impl AsyncRead + AsyncWrite + Unpin), id: &str) {
    let mut proposal = [0; 20];
    peer.read_exact(&mut proposal).await.expect("the proposal");
    peer.write_all(&[0, 0, 0, 5])
        .await
        .expect("Bolt 5.0 chosen");
    chunk::message(peer).await.expect("HELLO");
    peer.write_all(&welcomed(id)).await.expect("HELLO answered");
}

/// A connection signed in as `id`, and the peer that plays its server.
async fn signed_in(id: &str) -> (Connection, DuplexStream) {
    let (client, mut peer) = duplex(1024);
    let server = server(7687);
    let (opened, ()) = tokio::join!(
        Connection::start(Box::new(client), &server),
        sign_in(&mut peer, id)
    );
    (opened.expect("signed in"), peer)
}

#[tokio::test]
async fn a_connection_is_quiet_while_its_server_holds_it_open_and_says_nothing() {
    let (mut connection, _peer) = signed_in("bolt-1").await;
    assert!(connection.quiet());
}

#[tokio::test]
async fn a_connection_its_server_closed_is_not_quiet() {
    let (mut connection, peer) = signed_in("bolt-1").await;
    drop(peer);
    assert!(!connection.quiet());
}

#[tokio::test]
async fn a_connection_its_server_sent_a_byte_unasked_is_not_quiet() {
    let (mut connection, mut peer) = signed_in("bolt-1").await;
    peer.write_all(&[0]).await.expect("a byte");
    assert!(!connection.quiet());
}

#[tokio::test]
async fn an_idle_connection_its_server_closed_is_passed_over_and_dropped() {
    let pool = Pool::new(server(7687), NonZeroUsize::new(2).expect("two")).expect("a pool");
    let (open, _held) = signed_in("bolt-open").await;
    let (closed, gone) = signed_in("bolt-closed").await;
    drop(gone);
    pool.idle().extend([open, closed]);
    let lent = pool.get().await.expect("a connection");
    assert_eq!(lent.id(), "bolt-open");
    assert!(pool.idle().is_empty());
    drop(lent);
    assert_eq!(pool.idle().len(), 1);
}

#[tokio::test]
async fn once_every_idle_connection_is_found_closed_a_new_one_is_opened() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a listener");
    let port = listener.local_addr().expect("its address").port();
    // Not awaited before the assertion: a pool that lends the closed
    // connection opens none, and this would wait forever.
    let accepting = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("a connection");
        sign_in(&mut stream, "bolt-new").await;
        stream
    });
    let pool = Pool::new(server(port), NonZeroUsize::MIN).expect("a pool");
    let (closed, gone) = signed_in("bolt-closed").await;
    drop(gone);
    pool.idle().push(closed);
    let lent = pool.get().await.expect("a connection");
    assert_eq!(lent.id(), "bolt-new");
    drop(accepting.await.expect("the listener's task"));
}
