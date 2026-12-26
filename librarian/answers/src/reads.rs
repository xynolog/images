//! What a Librarian is handed to read by, beside what the shared crates
//! state (the graph, the vector index, the embedding provider, a resource's
//! bytes and a model): the record, the profiles, the anchored texts, the two
//! waits, and the count of what a gather went without.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use xynolog::errors::TransportError;
use xynolog::types::{
    AnchoredTextAnswer, Annotation, AnnotationId, ConversationId, Profile, ResourceDescriptor,
    ResourceId, SmeltSettledOutcome, UserId,
};
use xynolog_service::follower::RecordUnread;

/// A resource as the record describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Described {
    pub resource: ResourceDescriptor,
    /// The sequence number of the resource's last event.
    pub last_sequence: u64,
}

/// The record the Archivist keeps, read a question at a time.
pub trait Record: Send + Sync {
    /// A resource as the record describes it. `None` where the record holds
    /// no such resource.
    fn described(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<Option<Described>, RecordUnread>> + Send;

    /// An annotation on a resource. `None` where the record does not hold it
    /// on that resource. It is asked only of a resource the record holds.
    fn annotation(
        &self,
        resource_id: &ResourceId,
        annotation_id: &AnnotationId,
    ) -> impl Future<Output = Result<Option<Annotation>, RecordUnread>> + Send;

    /// What each of `conversation_ids` is called, asked at once. One the
    /// record does not hold is left out. It is asked of a page's
    /// conversations, and of no page that has none.
    fn titles(
        &self,
        conversation_ids: &[ConversationId],
    ) -> impl Future<Output = Result<BTreeMap<ConversationId, String>, RecordUnread>> + Send;
}

/// The profiles of some principals could not be read, as it says. A principal
/// that has none is not this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilesUnread(pub String);

impl fmt::Display for ProfilesUnread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProfilesUnread {}

/// What the knowledge base's principals are called: the name each one's
/// issuer last gave it.
pub trait Profiles: Send + Sync {
    /// The profile of each of `dids` that has one, by its DID.
    fn of(
        &self,
        dids: &[UserId],
    ) -> impl Future<Output = Result<BTreeMap<String, Profile>, ProfilesUnread>> + Send;
}

/// The anchored texts the gateway keeps. The binary hands over what asks it:
/// the SDK's own interface to a gateway's content also writes it.
pub trait AnchoredText: Send + Sync {
    /// A resource's anchored text, the Smelter's decline of it, or why there
    /// is none.
    fn ask(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<AnchoredTextAnswer, TransportError>> + Send;
}

/// Why a wait ended without what it was for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsignalled {
    /// The bound ran out first.
    TimedOut,
    /// The wait itself failed, as it says.
    Failed(String),
}

impl fmt::Display for Unsignalled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unsignalled::TimedOut => f.write_str("the wait ran out of time"),
            Unsignalled::Failed(said) => f.write_str(said),
        }
    }
}

impl std::error::Error for Unsignalled {}

/// What `weave:applied` has signalled of each resource, as something to
/// wait on.
pub trait WeaveWaits: Send + Sync {
    /// Wait, for `within` at most, until the graph is signalled to have
    /// applied a resource's events up to `sequence`. Answers at once where
    /// it already has.
    fn when_applied(
        &self,
        resource_id: &ResourceId,
        sequence: u64,
        within: Duration,
    ) -> impl Future<Output = Result<(), Unsignalled>> + Send;
}

/// What `smelt:settled` has signalled of each resource, as something to wait
/// on.
pub trait SmeltWaits: Send + Sync {
    /// Wait, for `within` at most, for what the Smelter decided of the bytes
    /// `checksum` is of. Answers at once where it has decided already, and
    /// `None` where the wait was let go of with no decision.
    fn when_settled(
        &self,
        resource_id: &ResourceId,
        checksum: &str,
        within: Duration,
    ) -> impl Future<Output = Result<Option<SmeltSettledOutcome>, Unsignalled>> + Send;
}

/// What a gather went without: the values of `projection`, the attribute of
/// `xynolog.gather.degraded` in Protocol's telemetry table, which
/// `tests/answers/degraded.rs` holds these to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Projection {
    /// The graph did not come to hold the resource.
    Graph,
    /// The vector index failed, or did not settle in time.
    Vectors,
    /// A model gave no summary and no suggestions of a resource.
    Suggestions,
    /// A model gave no summary of the resource an annotation links to.
    Summary,
    /// A model gave no relationship sentence.
    Relationship,
}

impl Projection {
    pub const ALL: [Projection; 5] = [
        Projection::Graph,
        Projection::Vectors,
        Projection::Suggestions,
        Projection::Summary,
        Projection::Relationship,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Projection::Graph => "graph",
            Projection::Vectors => "vectors",
            Projection::Suggestions => "suggestions",
            Projection::Summary => "summary",
            Projection::Relationship => "relationship",
        }
    }
}

/// What counts a gather that went without something.
pub trait Degraded: Send + Sync {
    /// Count one gather that went without `projection`.
    fn note(&self, projection: Projection);
}

/// What a search went without: the values of `source`, the
/// attribute of `xynolog.search.degraded` in Protocol's telemetry table,
/// which `tests/answers/degraded.rs` holds these to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchSource {
    /// The vector index failed, or the embedding it is searched with did.
    Vectors,
    /// A model gave the candidates of a reference no scores.
    Scores,
}

impl SearchSource {
    pub const ALL: [SearchSource; 2] = [SearchSource::Vectors, SearchSource::Scores];

    pub const fn as_str(self) -> &'static str {
        match self {
            SearchSource::Vectors => "vectors",
            SearchSource::Scores => "scores",
        }
    }
}

/// What counts a search that went without something.
pub trait SearchesDegraded: Send + Sync {
    /// Count one search that went without `source`.
    fn note(&self, source: SearchSource);
}
