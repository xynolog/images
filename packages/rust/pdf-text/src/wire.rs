//! Where an offset into a text meets the wire. The SDK's `Offsets` counts code
//! points in `usize`, as a string is indexed, and a `PdfTextItem` states its
//! offsets in `u64`. Each offset crosses between them here, and one that does
//! not fit stops the Smelter rather than being cut short.

/// An offset into a text, as an item states it.
pub(crate) fn stated(offset: usize) -> u64 {
    u64::try_from(offset).expect("an offset into a text fits in 64 bits")
}

/// An offset an item states, as an offset into a text.
pub(crate) fn offset(stated: u64) -> usize {
    usize::try_from(stated).expect("an offset an item states fits in a usize")
}
