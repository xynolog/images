//! The Bolt versions this client speaks, and how the handshake proposes them.

use std::fmt;

use crate::error::BoltError;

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

    const MAJOR: u8 = 5;

    fn minor(self) -> u8 {
        match self {
            Version::V5_0 => 0,
            Version::V5_1 => 1,
            Version::V5_2 => 2,
            Version::V5_3 => 3,
            Version::V5_4 => 4,
            Version::V5_6 => 6,
            Version::V5_7 => 7,
            Version::V5_8 => 8,
        }
    }

    fn named(major: u8, minor: u8) -> Option<Version> {
        Version::ALL
            .into_iter()
            .find(|version| major == Version::MAJOR && version.minor() == minor)
    }

    /// Whether the client signs in with LOGON, after HELLO: from 5.1. In 5.0
    /// HELLO itself carries the credentials.
    pub(crate) fn logs_on(self) -> bool {
        self >= Version::V5_1
    }

    /// Whether HELLO states the client's `bolt_agent`: from 5.3, where it must.
    pub(crate) fn states_bolt_agent(self) -> bool {
        self >= Version::V5_3
    }

    /// The key a FAILURE gives Neo4j's code under: `code` until 5.6,
    /// `neo4j_code` from 5.7.
    pub(crate) fn failure_code_key(self) -> &'static str {
        if self >= Version::V5_7 {
            "neo4j_code"
        } else {
            "code"
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Bolt {}.{}", Version::MAJOR, self.minor())
    }
}

/// The versions a connection proposes: every one from the newest to the
/// oldest, as one range of the handshake. The server chooses the newest it
/// speaks too.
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

    /// The handshake: Bolt's identification, `60 60 B0 17`, then four
    /// proposals of four bytes each (reserved, range, minor, major): the
    /// newest version and how many minor versions below it are offered too.
    /// One range is proposed; the other three proposals are empty.
    pub(crate) fn handshake(self) -> [u8; 20] {
        let newest = self.newest.minor();
        let range = newest - self.oldest.minor();
        [
            0x60,
            0x60,
            0xB0,
            0x17,
            0,
            range,
            newest,
            Version::MAJOR,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ]
    }

    /// The version the server chose, from its answer to the handshake:
    /// `00 00 minor major`, or four zeros for none.
    pub(crate) fn chosen(self, answer: [u8; 4]) -> Result<Version, BoltError> {
        match answer {
            [0, 0, 0, 0] => Err(BoltError::NoVersion(self)),
            [0, 0, minor, major] => Version::named(major, minor)
                .filter(|version| self.oldest <= *version && *version <= self.newest)
                .ok_or(BoltError::Refused { major, minor }),
            named => Err(BoltError::Protocol(format!(
                "the handshake was answered {named:02X?}, which is not a version"
            ))),
        }
    }
}

impl fmt::Display for Versions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.newest == self.oldest {
            write!(f, "{}", self.newest)
        } else {
            write!(
                f,
                "{} to {}.{}",
                self.newest,
                Version::MAJOR,
                self.oldest.minor()
            )
        }
    }
}
