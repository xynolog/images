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
| `neo4j` | The graph in a Neo4j (feature `neo4j`, on by default): a store and a reader, over Bolt or the Query API |
| `factory` | The store and the reader of a `GraphConfig`. Neither dials anything until it is connected. A reader has the reads and no write, and hands out nothing that writes |

## Features

| Feature | Default | What it builds |
|---|---|---|
| `neo4j` | on | The Neo4j store and reader, with what they reach a Neo4j by: `reqwest` and `xynolog-bolt` |

With no feature the crate is the memory store and the factory, and links no
HTTP crate and no Bolt client (`scripts/check-dependency-boundaries.sh`).

A binary that links the Neo4j store installs a rustls crypto provider before
it makes one: reqwest and Bolt's TLS take the process's provider.

## Tests

- `tests/memory.rs` runs Protocol's `graph/store-cases.json`
  (`tests/store_cases/`) against the memory store. The runner takes a store
  and the readers of what it writes, so each store of a database runs the
  same cases against a real one.
- `tests/factory.rs` has one case for each kind of configuration, and for
  each kind this build was made without.
- The Neo4j modules' unit tests hold the address, the values each
  connection sends and reads, and the Query API's answers as Neo4j 5 gives
  them.
- `examples/neo4j_live.rs` is the live leg (`make test-neo4j-live`, CI's
  `neo4j-live` job), against the launcher's Neo4j: the store table with the
  store over each connection and readers over both; the schema the store
  makes, made once, and one made under other names taken as it is; that a
  reader makes nothing; that what the store writes is the table's labels,
  types and stub, each node its codec's row; a listing by instant; and that
  an update the codec refuses leaves no transaction open.
