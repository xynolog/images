//! What the worker does of a job it holds, from its claim to what is to be
//! said of it: what it asks of its model, commits, uploads and reports, and
//! how it ends. Protocol's `contract/WORKER-SERVICE.md` states each rule, and
//! a test that holds one names it.

mod generation;
mod mark;
mod recorded;
mod reports;
mod rig;
