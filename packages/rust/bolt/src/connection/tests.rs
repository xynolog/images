//! The handshake against a scripted peer: what is proposed, and every answer
//! that is not a version proposed refused by its name. The live leg can show
//! neither, since the launcher's Neo4j chooses a version it is offered.

use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

use super::Connection;
use crate::error::BoltError;
use crate::server::{Server, Transport};
use crate::version::{Version, Versions};

fn server(versions: Versions) -> Server {
    Server {
        host: "neo4j".to_owned(),
        port: 7687,
        transport: Transport::Plain,
        user: "neo4j".to_owned(),
        password: "secret".to_owned(),
        database: "neo4j".to_owned(),
        versions,
    }
}

/// What the client proposed, and how opening ended once the peer answered `answer`.
async fn proposed_and_answered(
    versions: Versions,
    answer: [u8; 4],
) -> ([u8; 20], Result<Connection, BoltError>) {
    let (client, mut peer) = duplex(1024);
    let server = server(versions);
    let peer = async move {
        let mut proposal = [0; 20];
        peer.read_exact(&mut proposal).await.expect("the proposal");
        peer.write_all(&answer).await.expect("the answer");
        (proposal, peer)
    };
    let (opened, (proposal, _peer)) =
        tokio::join!(Connection::start(Box::new(client), &server), peer);
    (proposal, opened)
}

#[test]
fn every_version_is_proposed_as_one_range() {
    // Identification, then 5.8 with the 8 minor versions below it, as the
    // documentation's `00 02 08 05` proposes 5.8 to 5.6.
    assert_eq!(
        Versions::ALL.handshake(),
        [
            0x60, 0x60, 0xB0, 0x17, 0x00, 0x08, 0x08, 0x05, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ]
    );
    assert_eq!(
        Versions::only(Version::V5_4).handshake(),
        [
            0x60, 0x60, 0xB0, 0x17, 0x00, 0x00, 0x04, 0x05, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ]
    );
}

#[tokio::test]
async fn a_server_that_speaks_none_proposed_is_refused() {
    let (proposal, opened) = proposed_and_answered(Versions::ALL, [0, 0, 0, 0]).await;
    assert_eq!(proposal, Versions::ALL.handshake());
    match opened {
        Err(error @ BoltError::NoVersion(_)) => {
            assert_eq!(
                error.to_string(),
                "the server speaks none of Bolt 5.8 to 5.0"
            );
        }
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("opened"),
    }
}

#[tokio::test]
async fn a_version_not_proposed_is_refused_by_its_name() {
    for (versions, answer, named) in [
        (Versions::ALL, [0, 0, 4, 4], "Bolt 4.4"),
        (Versions::ALL, [0, 0, 5, 5], "Bolt 5.5"),
        (Versions::ALL, [0, 0, 9, 5], "Bolt 5.9"),
        (Versions::ALL, [0, 0, 0, 6], "Bolt 6.0"),
        (Versions::only(Version::V5_7), [0, 0, 8, 5], "Bolt 5.8"),
        (Versions::only(Version::V5_7), [0, 0, 6, 5], "Bolt 5.6"),
    ] {
        let (_, opened) = proposed_and_answered(versions, answer).await;
        match opened {
            Err(error @ BoltError::Refused { .. }) => {
                assert_eq!(
                    error.to_string(),
                    format!("the server chose {named}, which was not proposed")
                );
            }
            Err(other) => panic!("{named}: {other}"),
            Ok(_) => panic!("{named}: opened"),
        }
    }
}

#[tokio::test]
async fn an_answer_that_is_not_a_version_is_refused() {
    let (_, opened) = proposed_and_answered(Versions::ALL, [0, 2, 8, 5]).await;
    assert!(matches!(opened, Err(BoltError::Protocol(_))));
}
