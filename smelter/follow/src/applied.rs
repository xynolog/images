//! The logs of the record the Smelter follows, and the events of them it
//! applies (protocol/contract/SMELTER.md § What it follows): Protocol's
//! `specs/src/smelter/applied.json` lists them, and `tests/applied.rs` holds
//! these lists to it. Every other event of a log it follows is taken as
//! nothing.

use xynolog::channels::{
    Channel, MarkAdded, MarkArchived, MarkBodyUpdated, MarkEntityTagAdded, MarkEntityTagRemoved,
    MarkRemoved, MarkUnarchived, YieldCloned, YieldCreated, YieldRepresentationAdded, YieldUpdated,
};
use xynolog_core::streams::StreamKind;

/// The kinds of log the Smelter follows.
pub const FOLLOWS: [StreamKind; 1] = [StreamKind::Resource];

/// An event of the record the Smelter applies, by its type. What applying
/// each one does is matched on it, with no arm for a type not named: an
/// event added here and done nowhere does not compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Created,
    Cloned,
    Updated,
    RepresentationAdded,
    Archived,
    Unarchived,
    MarkAdded,
    BodyUpdated,
    MarkRemoved,
    EntityTagAdded,
    EntityTagRemoved,
}

impl Applied {
    /// Every event the Smelter applies.
    pub const EVERY: &'static [Applied] = &[
        Applied::Created,
        Applied::Cloned,
        Applied::Updated,
        Applied::RepresentationAdded,
        Applied::Archived,
        Applied::Unarchived,
        Applied::MarkAdded,
        Applied::BodyUpdated,
        Applied::MarkRemoved,
        Applied::EntityTagAdded,
        Applied::EntityTagRemoved,
    ];

    /// The event's type, as the record names it: its channel's name.
    pub fn name(self) -> &'static str {
        match self {
            Applied::Created => YieldCreated::NAME,
            Applied::Cloned => YieldCloned::NAME,
            Applied::Updated => YieldUpdated::NAME,
            Applied::RepresentationAdded => YieldRepresentationAdded::NAME,
            Applied::Archived => MarkArchived::NAME,
            Applied::Unarchived => MarkUnarchived::NAME,
            Applied::MarkAdded => MarkAdded::NAME,
            Applied::BodyUpdated => MarkBodyUpdated::NAME,
            Applied::MarkRemoved => MarkRemoved::NAME,
            Applied::EntityTagAdded => MarkEntityTagAdded::NAME,
            Applied::EntityTagRemoved => MarkEntityTagRemoved::NAME,
        }
    }

    /// The event the Smelter applies of `event_type`; `None` for a type it
    /// takes as nothing.
    pub fn of(event_type: &str) -> Option<Applied> {
        Applied::EVERY
            .iter()
            .copied()
            .find(|applied| applied.name() == event_type)
    }
}
