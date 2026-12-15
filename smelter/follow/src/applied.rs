//! The events of the record the Smelter applies.

/// An event of the record the Smelter applies, by its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {}

impl Applied {
    /// Every event the Smelter applies.
    pub const EVERY: &'static [Applied] = &[];

    /// The event's type, as the record names it.
    pub fn name(self) -> &'static str {
        match self {}
    }

    /// What the Smelter does on an event of `event_type`; `None` for a type it
    /// takes as nothing.
    pub fn of(event_type: &str) -> Option<Applied> {
        let _ = event_type;
        None
    }
}
