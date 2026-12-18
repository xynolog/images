//! The shape of the graph every store keeps, by its names: each kind of
//! node by its label, the property it is one of its kind by and the ones a
//! reader finds one by; each kind of relationship by its type and the kinds
//! of node it joins; and what marks a stub. Protocol's
//! `specs/src/graph/schema.json` states them, and `tests/schema.rs` holds
//! these to it.
//!
//! What a node holds is its codec's row (`codec`). How a store spells a
//! node, a list or a property is its own dialect, and so is what else it
//! makes of its own, such as a second label or an index: no reader reads it.

/// A kind of node the graph holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeKind {
    /// Its label.
    pub label: &'static str,
    /// The property no two nodes of its kind share.
    pub key: &'static str,
    /// The properties other than its key that a reader finds a node of its
    /// kind by.
    pub lookups: &'static [&'static str],
}

/// A kind of relationship: its type, and the kinds of node it goes from and
/// to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelationshipKind {
    pub r#type: &'static str,
    pub from: NodeKind,
    pub to: NodeKind,
}

/// A link's target the graph has not been given yet: a node of its kind
/// holding its key and the marker, `true`, and nothing else. It is no
/// resource the graph holds: no read answers it, lists it, counts it or
/// follows it. Storing the resource fills it in, and the marker goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stub {
    pub node: NodeKind,
    pub marker: &'static str,
}

/// A resource: its row is `codec::encode_resource`'s.
pub const RESOURCE: NodeKind = NodeKind {
    label: "Resource",
    key: "id",
    lookups: &["name", "entityTypes"],
};

/// An annotation: its row is `codec::encode_annotation`'s.
pub const ANNOTATION: NodeKind = NodeKind {
    label: "Annotation",
    key: "id",
    lookups: &["resourceId"],
};

/// An entity type: it holds its key alone.
pub const ENTITY_TYPE: NodeKind = NodeKind {
    label: "EntityType",
    key: "name",
    lookups: &[],
};

/// The resource an annotation is on, the one its row's `resourceId` names.
/// An annotation has one.
pub const BELONGS_TO: RelationshipKind = RelationshipKind {
    r#type: "BELONGS_TO",
    from: ANNOTATION,
    to: RESOURCE,
};

/// The resource an annotation links to, the one its row's `source` names,
/// held or a stub. An annotation has one where its row has a `source`, and
/// none where it has not.
pub const REFERENCES: RelationshipKind = RelationshipKind {
    r#type: "REFERENCES",
    from: ANNOTATION,
    to: RESOURCE,
};

/// One of an annotation's entity tags, the entity type of that name. An
/// annotation has one to each of its tags.
pub const TAGGED_AS: RelationshipKind = RelationshipKind {
    r#type: "TAGGED_AS",
    from: ANNOTATION,
    to: ENTITY_TYPE,
};

/// What a stub is.
pub const STUB: Stub = Stub {
    node: RESOURCE,
    marker: "stub",
};
