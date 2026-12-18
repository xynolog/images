# xynolog-bolt

Neo4j's Bolt protocol, as a graph store speaks it to one Neo4j. The client
is the workspace's own: no Bolt or Neo4j crate of a vendor's.

**Not published.** It is a crate of this workspace. Of the workspace, only
the graph's drivers (`xynolog-graph-drivers`, not built yet) may link it;
`scripts/check-dependency-boundaries.sh` holds that, and that this crate
links no vendor's Bolt crate, no HTTP or NATS crate, not the SDK and no
drivers' crate. It holds no store logic, no Cypher of its own and reads no
configuration: a caller hands it plain values.

| Module | What it holds |
|---|---|
| `server` | `Server`: host, port, `Transport` (plain or TLS), user, password, database, and the versions to propose |
| `pool` | `Pool`: at most a fixed number of connections to one server, lent to one task at a time |
| `connection` | `Connection`: a statement on its own (RUN and PULL) and a `Transaction` (BEGIN, statements, COMMIT or ROLLBACK), each answered as an `Answer`: its fields and records |
| `value` | `Value`: PackStream's values, and the `Node` and `Relationship` Bolt 5 answers |
| `version` | `Version`: Bolt 5.0, 5.1, 5.2, 5.3, 5.4, 5.6, 5.7 and 5.8, every Bolt 5 version Neo4j 5.26 offers; `Versions`: the range proposed |
| `error` | `BoltError`, and `Failure`: Neo4j's code and message |

## What it does

- **Connections are direct**, to the one server named: plain (`bolt`) or
  over TLS (`bolt+s`). TLS is the workspace's: rustls with the crypto
  provider the binary installs, the server's certificate checked by the
  platform's verifier, as reqwest's `rustls-no-provider` checks one. There
  is no routing among a cluster's members (`neo4j://`).
- **The handshake** proposes one range, 5.8 down to 5.0 for
  `Versions::ALL`. A server that speaks none of them, or that chooses one not
  proposed (4.4, 5.5, 6.0), is refused, by the version's name.
- **Signing in** is HELLO, then LOGON with the `basic` scheme; in 5.0, which
  has no LOGON, HELLO carries the credentials. From 5.3 HELLO states the
  client's `bolt_agent`.
- **A failure** is answered as `BoltError::Failure`, with Neo4j's code
  (`code` until 5.6, `neo4j_code` from 5.7) and message, once RESET has made
  the connection ready again. A failure in a transaction ends it: the RESET
  rolled it back.
- **A structure an answer holds** is read if it is a node or a relationship,
  and refused by its signature otherwise (a date, a point, a path…), never
  dropped. That connection, with its answer's rest unread, is not lent
  again.
- **The pool** is the crate's, not the store's: a Bolt connection carries one
  exchange at a time, and every reader of a Neo4j (the Weaver's lanes, and
  the Librarian's port after it) needs the same lending. A connection is
  opened when a task needs one and fewer than the pool's size are made, and
  goes back only if it is ready; one left mid-exchange (a task cancelled),
  with a transaction open, or broken, is closed instead. `Pool::close` says
  GOODBYE to each connection it holds.

## Tests

- `src/packstream/tests.rs`: every byte string of Neo4j's PackStream
  documentation, written and read; every value, every integer and every
  size at each edge of its forms (tiny, 8, 16 and 32 bits) round trips, as
  property tests; what isn't PackStream, and the structures not read, are
  refused.
- `src/chunk.rs`: the documentation's chunking examples, and messages longer
  than a chunk.
- `src/connection/tests.rs`: the handshake against a scripted peer: what is
  proposed, and every answer that is no version proposed refused by name.
- `examples/bolt_live.rs`: the live leg. `make test-bolt-live` runs it
  against a Neo4j of the run's own, the image the launcher runs, and CI's
  `bolt-live` job runs that. It proposes every version, then each alone, and
  holds every message and marker this crate writes against that Neo4j. It is
  what holds the byte shapes restated here from Neo4j's documentation.
  Against a Neo4j of your own, which it deletes every `BoltLive` node of:

  ```text
  printf '%s\n' "$password" | cargo run --example bolt_live -- 127.0.0.1 7687 neo4j neo4j
  ```
