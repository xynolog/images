//! The logs of the record the Weaver follows, and the events its fold applies
//! (protocol/contract/WEAVER.md § The fold): Protocol's
//! `specs/src/weaver/folded.json` lists them, and `tests/folded.rs` holds
//! these lists to it. Every other event of a log it follows is taken as
//! nothing.

use xynolog::channels::{
    Channel, ConversationRunStarted, MarkAdded, MarkArchived, MarkBodyUpdated, MarkEntityTagAdded,
    MarkEntityTagRemoved, MarkRemoved, MarkUnarchived, YieldCreated, YieldTurnAdded,
};
use xynolog_core::streams::StreamKind;

/// The kinds of log the Weaver follows.
pub const FOLLOWS: [StreamKind; 2] = [StreamKind::Resource, StreamKind::Conversation];

/// An event of the record the Weaver's fold applies, by its type. What the
/// fold does with each one is matched on it, with no arm for a type not
/// named: an event added here and folded nowhere does not compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folded {
    Created,
    Archived,
    Unarchived,
    Added,
    Removed,
    BodyUpdated,
    EntityTagAdded,
    EntityTagRemoved,
    TurnAdded,
    RunStarted,
}

impl Folded {
    /// Every event the fold applies.
    pub const EVERY: &'static [Folded] = &[
        Folded::Created,
        Folded::Archived,
        Folded::Unarchived,
        Folded::Added,
        Folded::Removed,
        Folded::BodyUpdated,
        Folded::EntityTagAdded,
        Folded::EntityTagRemoved,
        Folded::TurnAdded,
        Folded::RunStarted,
    ];

    /// The event's type, as the record names it: its channel's name.
    pub fn name(self) -> &'static str {
        match self {
            Folded::Created => YieldCreated::NAME,
            Folded::Archived => MarkArchived::NAME,
            Folded::Unarchived => MarkUnarchived::NAME,
            Folded::Added => MarkAdded::NAME,
            Folded::Removed => MarkRemoved::NAME,
            Folded::BodyUpdated => MarkBodyUpdated::NAME,
            Folded::EntityTagAdded => MarkEntityTagAdded::NAME,
            Folded::EntityTagRemoved => MarkEntityTagRemoved::NAME,
            Folded::TurnAdded => YieldTurnAdded::NAME,
            Folded::RunStarted => ConversationRunStarted::NAME,
        }
    }

    /// The event the fold applies of `event_type`; `None` for a type it
    /// takes as nothing.
    pub fn of(event_type: &str) -> Option<Folded> {
        Folded::EVERY
            .iter()
            .copied()
            .find(|folded| folded.name() == event_type)
    }
}
