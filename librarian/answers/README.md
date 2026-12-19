# xynolog-librarian-answers

What the Librarian answers, worked out from what it is handed to read: the
graph, the vector index, the record, a resource's bytes and a model.

**Not published.** It is a crate of this workspace. The Librarian the image
runs is the Python service beside it ([`librarian`](../README.md)); this is
its logic in Rust, and no binary links it yet.

It reaches its stores and its models through traits alone, and it writes
nothing:
[`check-dependency-boundaries.sh`](../../packages/rust/scripts/check-dependency-boundaries.sh)
refuses it a driver's crate and a vendor's, and `tests/census.rs` a trait
that writes a store.
