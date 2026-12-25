//! The streams of the event log: what each is of, what it is called, and
//! which of them a recorded event is in. A stream is called what the
//! Archivist's layout says (protocol/specs/src/archivist/layout.json,
//! `streams`), and an event is in the one its channel's `stream` says
//! (protocol/specs/src/bus/registry.json).

use std::fmt;
use std::str::FromStr;
use std::sync::LazyLock;
use xynolog::channels::{
    Channel, FrameEntityTypeAdded, FrameTagSchemaAdded, PERSISTED_EVENT_TYPES, PrincipalProfiled,
};
use xynolog::service_tables::archivist_layout;
use xynolog::service_texts::{
    archivist_layout_streams_principal_name, archivist_layout_streams_resource_name,
};
use xynolog::types::{InvalidIdentifier, PrincipalDid, ResourceId};

static VOCABULARY: LazyLock<String> = LazyLock::new(|| {
    archivist_layout()
        .expect("the SDK embeds the Archivist's layout, and it reads as its type")
        .streams
        .vocabulary
        .name
});

/// What a stream is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StreamKind {
    Resource,
    Vocabulary,
    Principal,
}

/// The kind of stream an event of the type `event` is in. None for a type
/// that is no recorded event's.
fn kind_of(event: &str) -> Option<StreamKind> {
    match event {
        FrameEntityTypeAdded::NAME | FrameTagSchemaAdded::NAME => Some(StreamKind::Vocabulary),
        PrincipalProfiled::NAME => Some(StreamKind::Principal),
        event if PERSISTED_EVENT_TYPES.contains(&event) => Some(StreamKind::Resource),
        _ => None,
    }
}

/// A stream, by its name: what it is of, and which one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StreamName {
    Resource(ResourceId),
    Vocabulary,
    /// A person's, or an agent's.
    Principal(PrincipalDid),
}

/// What names no stream: a name that is not one, or an event that is in none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoStream(String);

impl fmt::Display for NoStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoStream {}

impl From<InvalidIdentifier> for NoStream {
    fn from(error: InvalidIdentifier) -> NoStream {
        NoStream(error.to_string())
    }
}

impl StreamName {
    /// The stream an event of the type `event` is in, whose `resourceId` and
    /// `userId` are these.
    pub fn of(
        event: &str,
        resource_id: Option<&str>,
        user_id: Option<&str>,
    ) -> Result<StreamName, NoStream> {
        let lacks = |member: &str| NoStream(format!("{event} has no {member}"));
        match kind_of(event) {
            Some(StreamKind::Resource) => {
                let id = resource_id.ok_or_else(|| lacks("resourceId"))?;
                Ok(StreamName::Resource(ResourceId::new(id)?))
            }
            Some(StreamKind::Vocabulary) => Ok(StreamName::Vocabulary),
            Some(StreamKind::Principal) => {
                let did = user_id.ok_or_else(|| lacks("userId"))?;
                Ok(StreamName::Principal(PrincipalDid::new(did)?))
            }
            None => Err(NoStream(format!("{event} is no event of the record"))),
        }
    }

    pub fn kind(&self) -> StreamKind {
        match self {
            StreamName::Resource(_) => StreamKind::Resource,
            StreamName::Vocabulary => StreamKind::Vocabulary,
            StreamName::Principal(_) => StreamKind::Principal,
        }
    }
}

impl fmt::Display for StreamName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StreamName::Resource(id) => f.write_str(&archivist_layout_streams_resource_name(id)),
            StreamName::Vocabulary => f.write_str(&VOCABULARY),
            StreamName::Principal(did) => {
                f.write_str(&archivist_layout_streams_principal_name(did))
            }
        }
    }
}

impl FromStr for StreamName {
    type Err = NoStream;

    fn from_str(name: &str) -> Result<StreamName, NoStream> {
        if name == *VOCABULARY {
            return Ok(StreamName::Vocabulary);
        }
        if let Some(id) = name.strip_prefix(&archivist_layout_streams_resource_name("")) {
            return Ok(StreamName::Resource(ResourceId::new(id)?));
        }
        if let Some(did) = name.strip_prefix(&archivist_layout_streams_principal_name("")) {
            return Ok(StreamName::Principal(PrincipalDid::new(did)?));
        }
        Err(NoStream(format!("{name:?} is no stream's name")))
    }
}

#[cfg(test)]
mod tests {
    use super::{StreamKind, StreamName, kind_of};
    use std::collections::BTreeSet;
    use std::path::Path;
    use xynolog::channels::PERSISTED_EVENT_TYPES;
    use xynolog::protocol_data::{BusRegistryChannelsItem, BusRegistryKind, bus_registry};
    use xynolog::read_as;
    use xynolog::types::{ArchivistStreamName, PrincipalDid, ResourceId};

    const RESOURCE: &str = "res-1";
    const PRINCIPAL: &str = "did:web:example.org:users:ada%40example.org";

    /// Each recorded event is in the stream its channel's row says, named by
    /// the member it says: one that is added, or moved to another kind of
    /// stream, fails this until it is so here.
    #[test]
    fn each_recorded_event_is_in_the_stream_the_registry_says() {
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
        let registry = bus_registry(&protocol).expect("the bus registry is read as its type");
        let mut recorded = BTreeSet::new();
        for channel in &registry.channels {
            let BusRegistryChannelsItem::StoredEvent(row) = channel else {
                continue;
            };
            let (name, stream) = (row.channel.as_str(), &row.stream);
            recorded.insert(name);
            let (kind, named_by) = match stream.kind {
                BusRegistryKind::Resource => (StreamKind::Resource, Some("/resourceId")),
                BusRegistryKind::Vocabulary => (StreamKind::Vocabulary, None),
                BusRegistryKind::Principal => (StreamKind::Principal, Some("/userId")),
            };
            assert_eq!(kind_of(name), Some(kind), "{name}");
            assert_eq!(stream.named_by.as_deref(), named_by, "{name}");
            let of = StreamName::of(name, Some(RESOURCE), Some(PRINCIPAL));
            assert_eq!(of.map(|stream| stream.kind()), Ok(kind), "{name}");
        }
        assert_eq!(recorded, PERSISTED_EVENT_TYPES.iter().copied().collect());
    }

    #[test]
    fn a_stream_is_read_back_from_its_name_and_its_name_is_one_the_archivist_lists() {
        for (stream, name) in [
            (
                StreamName::Resource(ResourceId::new(RESOURCE).expect("an id")),
                "resources/res-1".to_owned(),
            ),
            (StreamName::Vocabulary, "vocabulary".to_owned()),
            (
                StreamName::Principal(PrincipalDid::new(PRINCIPAL).expect("a DID")),
                format!("principals/{PRINCIPAL}"),
            ),
        ] {
            assert_eq!(stream.to_string(), name);
            assert_eq!(name.parse(), Ok(stream));
            read_as::<ArchivistStreamName>(name.into()).expect("the schema admits it");
        }
    }

    #[test]
    fn what_names_no_stream_is_refused() {
        for name in [
            "",
            "res-1",
            "resources",
            "resources/",
            "resources/not an id",
            "principals/ada",
            "principals/did:web:example.org",
            "vocabulary/Person",
            "things/one",
        ] {
            assert!(name.parse::<StreamName>().is_err(), "{name}");
            let listed = read_as::<ArchivistStreamName>(name.into());
            assert!(listed.is_err(), "the schema admits {name}");
        }
        assert!(StreamName::of("yield:created", None, Some(PRINCIPAL)).is_err());
        assert!(StreamName::of("principal:profiled", None, None).is_err());
        assert!(StreamName::of("principal:profile", Some(RESOURCE), Some(PRINCIPAL)).is_err());
    }
}
