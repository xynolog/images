//! How many things a list of a reply holds at most, read from its schema.
//!
//! Protocol bounds each such list in the list's own schema (`maxItems`), and
//! a gateway refuses a message over a bound. So a bound is read here from the
//! SDK's table of the schemas, and no module writes one out.

use xynolog::bounds_of;
use xynolog::types::Schema;

/// The most items `member` of a `T` may have. `member` is the way to it, its
/// names joined by dots.
pub(crate) fn most_items<T: Schema>(member: &str) -> usize {
    bounds_of::<T>(member)
        .and_then(|bounds| bounds.max_items)
        .unwrap_or_else(|| panic!("{} states no bound on how many items {member} has", T::NAME))
}
