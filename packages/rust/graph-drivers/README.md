# xynolog-graph-drivers

The implementations of [`xynolog-graph`](../graph/README.md)'s traits, and
the factory that makes the store or the reader a service's configuration
names.

**Not published.** It is a crate of this workspace. A service's binary is
its only crate that depends on this one: its logic names `xynolog-graph`'s
traits alone. A configuration that names a store this build was made
without is refused, with the name of that store's feature.

| Module | What it is |
|---|---|
| `memory` | The graph in the process's memory, held to the same table as every store: for tests, and for no deployment |
| `factory` | The store and the reader of a `GraphConfig`. Neither dials anything until it is connected. A reader has the reads and no write, and hands out nothing that writes |

## Tests

- `tests/memory.rs` runs Protocol's `graph/store-cases.json`
  (`tests/store_cases/`) against the memory store. The runner takes a store
  and the readers of what it writes, so each store of a database runs the
  same cases against a real one.
- `tests/factory.rs` has one case for each kind of configuration, and for
  each kind this build was made without.
