//! What the worker does of a job it holds, from its claim to what is to be
//! said of it: what it asks of its model, commits, uploads and reports, and
//! how it ends. Protocol's `contract/WORKER-SERVICE.md` states each rule, and
//! a test that holds one names it.

// What they run it with is the crate's `testing` feature. The manifest cannot say so: naming a test there
// names its file, which the images that build from this workspace do not copy.
#![cfg(feature = "testing")]

mod generation;
mod instrument;
mod mark;
mod reports;
