//! A resource's bytes, as a service reads them: what it asks, and what it is
//! answered.
//!
//! A service reads the bytes of a resource's stored representation as they
//! are stored, with the content type they are stored under
//! (protocol/specs/src/archivist/openapi.json). A checksum the record states
//! is of exactly those bytes, so whatever reads them changes none.
//!
//! What reads them is behind `ContentReads`. A service is handed a reader,
//! and what it does with the bytes knows no address.

use std::fmt;
use xynolog::types::ResourceId;

/// A resource's bytes, and the content type they came with: the media type,
/// and whatever parameters it states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    pub data: Vec<u8>,
    pub content_type: String,
}

/// A resource's bytes could not be read: nothing answered, or what answered
/// gave none.
///
/// It says nothing of the bytes. What follows for a resource that could not
/// be read is the service's to say, in its protocol's page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentUnread(pub String);

impl fmt::Display for ContentUnread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ContentUnread {}

/// What reads a resource's bytes.
pub trait ContentReads: Send + Sync {
    /// The bytes of a resource's stored representation, as they are stored.
    fn read(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<Content, ContentUnread>> + Send;
}
