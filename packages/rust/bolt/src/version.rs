//! The Bolt versions this client speaks, and how the handshake proposes them.

use std::fmt;

/// A Bolt version this client speaks: each Bolt 5 version Neo4j 5.26 offers.
/// There is no 5.5: no Neo4j negotiates it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Version {
    V5_0,
    V5_1,
    V5_2,
    V5_3,
    V5_4,
    V5_6,
    V5_7,
    V5_8,
}

impl Version {
    /// Every version this client speaks, oldest first.
    pub const ALL: [Version; 8] = [
        Version::V5_0,
        Version::V5_1,
        Version::V5_2,
        Version::V5_3,
        Version::V5_4,
        Version::V5_6,
        Version::V5_7,
        Version::V5_8,
    ];
}

impl fmt::Display for Version {
    fn fmt(&self, _f: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!("the version's name")
    }
}

/// The versions a connection proposes: every one from the newest to the
/// oldest, as one range of the handshake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Versions {
    newest: Version,
    oldest: Version,
}

impl Versions {
    /// Every version this client speaks.
    pub const ALL: Versions = Versions {
        newest: Version::V5_8,
        oldest: Version::V5_0,
    };

    /// One version alone.
    pub fn only(version: Version) -> Versions {
        Versions {
            newest: version,
            oldest: version,
        }
    }

    pub(crate) fn handshake(self) -> [u8; 20] {
        todo!("the handshake")
    }
}

impl fmt::Display for Versions {
    fn fmt(&self, _f: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!("the versions' names")
    }
}
