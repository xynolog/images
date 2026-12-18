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
| `server` | `Server`: host, port, `Transport` (`bolt` or `bolt+s`), user, password, database, and the versions to propose |
| `pool` | `Pool`: at most a fixed number of connections to one server, lent to one task at a time |
| `connection` | `Connection`: a statement on its own (RUN and PULL), answered as `Committed`: its `Answer` (fields and records) and its bookmark; and a `Transaction` (BEGIN, statements each answered as an `Answer`, then COMMIT, which hands back a bookmark, or ROLLBACK) |
| `bookmark` | `Bookmark`: Neo4j's bookmark, as Neo4j wrote it, never parsed |
| `value` | `Value`: PackStream's values; the `Node`, `Relationship` and `Path` Bolt 5 answers; and its temporal and spatial values, `Date`, `Time`, `LocalTime`, `DateTime`, `DateTimeZoneId`, `LocalDateTime`, `Duration`, `Point2D` and `Point3D`, each a plain struct of its structure's fields |
| `version` | `Version`: Bolt 5.0, 5.1, 5.2, 5.3, 5.4, 5.6, 5.7 and 5.8, every Bolt 5 version Neo4j 5.26 offers; `Versions`: the range proposed |
| `error` | `BoltError`, and `Failure`: Neo4j's code and message |
| `tls` (private) | The TLS connector for `bolt+s`, and its handshake |

## What it does

- **Connections are direct**, to the one server named, carried as its
  `Transport` says. TLS is the workspace's: rustls, with the crypto provider
  the binary installs.
  - `Transport::Plain` is `bolt`, with no TLS.
  - `Transport::Tls` is `bolt+s`. rustls-platform-verifier checks the
    server's certificate for the host's name, as reqwest's
    `rustls-no-provider` checks one. On Linux it trusts the system's
    certificate store, which rustls-native-certs reads: the file and
    directory openssl-probe finds, or those `SSL_CERT_FILE` and
    `SSL_CERT_DIR` name. It reads them once, when a `Pool` is made, so a
    certificate authority added after that is trusted only by a pool made
    after it. If the store holds no certificate at all, the pool is not
    made: `BoltError::Tls`.
  - A certificate refused, or any other failed handshake, is
    `BoltError::TlsHandshake`, holding rustls' own error (an unknown issuer
    is `InvalidCertificate(UnknownIssuer)`).
- **A private certificate authority** is trusted by adding it to the
  system's certificates of the container the client runs in, and in no
  other way: the client is never handed one.
  - On Alpine, which the services' images run on, that is
    `apk add ca-certificates`, then copying the certificate authority,
    PEM-encoded, to `/usr/local/share/ca-certificates/<name>.crt`, then
    running `update-ca-certificates`. `alpine:3.25` ships only
    `ca-certificates-bundle`, which holds `/etc/ssl/certs/ca-certificates.crt`
    but not the command.
  - On Debian, which the toolchain's image and the live leg run on, it is
    the same copy, then `update-ca-certificates`.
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
- **A structure an answer holds** is read if it is a node, a relationship,
  a path, or a temporal or spatial value, and refused by its signature
  otherwise (an UnboundRelationship outside a path, Bolt 4's date-times),
  never dropped. That connection, with its answer's rest unread, is not
  lent again. A structure read with another count of fields than Bolt 5
  states for it, or a field of another type, is `BoltError::Protocol`.
- **A path** is answered as a `Path`: the node it starts at, then its
  `steps` in the order it walks, each a `Relationship` and the node the
  path reaches by it. A path of no relationship is its start alone.
  - Bolt sends a path as its nodes, its relationships unbound from their
    nodes (UnboundRelationship), and indices that walk them. Each step's
    relationship is made whole from those: its start and end, ids and
    element ids, are the nodes it joins, in its own direction. One walked
    against its direction starts at the node the step reaches. It equals
    the relationship Neo4j answers on its own, as `relationships(p)` does.
  - Indices that walk the lists otherwise than Bolt states are refused as
    `BoltError::Protocol`, never read as a path they might have meant: an
    odd number of them, a relationship index of 0, one past either list, a
    relationship walked again between other nodes or the other way, or a
    node or relationship listed that the path never walks.
  - An UnboundRelationship anywhere but in a path is refused by its
    signature, as any structure not read is.
- **Temporal and spatial values** are answered and sent alike, each as a
  struct of its structure's fields, named and ordered as Neo4j's structure
  semantics state them: `Date` (`D`: days), `Time` (`T`: nanoseconds,
  tz_offset_seconds), `LocalTime` (`t`: nanoseconds), `DateTime` (`I`:
  seconds, nanoseconds, tz_offset_seconds), `DateTimeZoneId` (`i`: seconds,
  nanoseconds, tz_id), `LocalDateTime` (`d`: seconds, nanoseconds),
  `Duration` (`E`: months, days, seconds, nanoseconds), `Point2D` (`X`:
  srid, x, y) and `Point3D` (`Y`: srid, x, y, z).
  - Integers are `i64` and coordinates `f64`, as PackStream carries them.
    No date library is linked, and no calendar, time zone or coordinate
    reference system is applied or checked: a store converts the fields to
    its own types.
  - A `DateTime` or `DateTimeZoneId`'s seconds are since the Unix epoch in
    UTC, as Bolt 5 states (Bolt 4 added the offset to them); its offset or
    time zone only says where it is told. A `Time`'s nanoseconds are since
    midnight at its offset, not in UTC.
  - Neo4j answers a `Duration` with its nanoseconds within a second, 0 to
    999,999,999, so a negative part of a second borrows a second: less one
    nanosecond is seconds -1 and nanoseconds 999,999,999. It answers a time
    zone named by an offset (`+01:00`) as a `DateTime`, not a
    `DateTimeZoneId`.
- **Bookmarks** are handed back and handed on, never read.
  - `Transaction::commit` hands back the bookmark COMMIT's SUCCESS
    carries. A statement on its own is answered `Committed`: its answer,
    and the bookmark its last PULL's SUCCESS carries. A statement in a
    transaction is answered with no bookmark: its transaction's is the one
    COMMIT hands back.
  - `begin`, and a statement on its own, take the bookmarks to wait for,
    sent as `bookmarks` in BEGIN's or RUN's extra; with none, the key is
    left out, which Bolt reads as `[]`.
  - A `Bookmark` holds the string Neo4j wrote. The client never parses
    one, and a caller keeps one elsewhere by its `as_str` and hands it
    back with `Bookmark::new`.
  - Bolt's documentation lists the `bookmark` without saying whether it
    can be missing. Neo4j 5.26 writes one for every transaction it
    commits, one that only read or ran no statement included, and the live
    leg holds that; so one missing is `BoltError::Protocol`.
  - A bookmark Neo4j can't read is refused by BEGIN or RUN with
    `Neo.ClientError.Transaction.InvalidBookmark`.
  - **Against one server, bookmarks change nothing a reader sees**: the
    one Neo4j that committed a transaction has reached its bookmark
    already. They are kept so that a store can pass them along.
- **The pool** is the crate's, not the store's: a Bolt connection carries one
  exchange at a time, and every reader of a Neo4j (the Weaver's lanes, and
  the Librarian's port after it) needs the same lending. A connection is
  opened when a task needs one, none is idle, and fewer than the pool's size
  are lent, and goes back only if it is ready; one left mid-exchange (a task
  cancelled), with a transaction open, or broken, is closed instead. An idle
  one is lent again only if it is quiet: one read that does not wait finds
  that the server has neither closed it nor sent it anything since its last
  answer. One that is not quiet is dropped, with no GOODBYE, and the next
  idle one, or else a new one, is lent. `Pool::close` says GOODBYE to each
  connection it holds.

## What it does not do

Each of these is absent or refused. None is pretended.

- **`bolt+ssc`, by design.** No transport takes a certificate it has not
  verified. Encryption to a server nobody has verified proves nothing about
  who answers: whoever stands between can pose as Neo4j and read the
  password LOGON sends. A self-signed or private certificate is trusted
  through the container's system certificates instead, as above.
- **Cluster routing**, by design. There is no `neo4j://` or `neo4j+s://`,
  no ROUTE and no routing table. A connection reaches the one server named
  and stays there.
- **A certificate authority or client certificate handed to it.** `bolt+s`
  trusts the system's store and nothing else, and no client certificate is
  ever presented: the server's `client_auth` must be `NONE` or `OPTIONAL`.
- **Bolt 4's date-times.** Its DateTime (`F`) and DateTimeZoneId (`f`),
  whose seconds add the offset, are refused by their signature: Bolt 5
  never sends them.
- **Streaming.** PULL asks for every record (`n` of -1), and the answer is
  held whole in memory. There is no DISCARD and no fetching in batches.
- **Other auth.** Only the `basic` scheme is spoken: no bearer, Kerberos or
  custom scheme, no LOGOFF or re-authentication, and no impersonation
  (`imp_user`).
- **Transaction options.** There is no `tx_timeout`, `tx_metadata`, access
  mode or notification filter. Every transaction takes the server's default
  mode, which is write.
- **Other versions and handshakes.** Bolt 4.x and 6.x are not spoken, and
  neither is 5.7's manifest handshake: the classic proposal reaches 5.8.
- **Timeouts, liveness and retries.** There is no connect, read or idle
  timeout, and no keep-alive or RESET sent to check a connection. A caller
  can cut a call short with `tokio::time::timeout`; the connection it was on
  is then closed, not lent again. An idle connection is checked for being
  quiet when it is next lent, and no more: a close the runtime has not seen
  yet, a close between lending and use, and a server gone without closing
  each fail the next statement once, and that connection is then dropped.
  Nothing is retried.
- **TELEMETRY.** It is never sent.

## Tests

- `src/packstream/tests.rs`: every byte string of Neo4j's PackStream
  documentation, written and read; every value, every integer and every
  size at each edge of its forms (tiny, 8, 16 and 32 bits) round trips, as
  property tests; paths, from bytes built here, read in the order they
  walk, and every index list that walks nothing Bolt states refused; each
  temporal and spatial structure written and read as its signature and
  fields state, in bytes written from PackStream's markers (the
  documentation gives none for them), and round tripping, alone and within
  lists and dictionaries, as property tests; what isn't PackStream, a
  structure of another count of fields or of a field of another type, and
  the structures not read (Bolt 4's date-times among them), are refused.
- `src/chunk.rs`: the documentation's chunking examples, and messages longer
  than a chunk.
- `src/message/tests.rs`: BEGIN and RUN byte for byte, with the bookmarks
  they wait for and without, RUN in a transaction with nothing in its
  extra, and a SUCCESS that ends a transaction without a bookmark refused.
- `src/connection/tests.rs`: the handshake against a scripted peer: what is
  proposed, and every answer that is no version proposed refused by name.
- `src/pool/tests.rs`: over scripted peers, a connection is quiet while its
  peer holds it open and says nothing, and is not once the peer has closed
  or sent a byte unasked; the pool passes an idle connection whose server
  closed over for one left open, and drops it; and once every idle one is
  found closed, it opens a new one, against a listener that signs it in.
- `src/tls/tests.rs`: a refused handshake keeps rustls' error, and a
  connection broken in the handshake stays the connection's.
- `examples/bolt_live.rs`: the live leg. `make test-bolt-live` runs it
  against a Neo4j of the run's own, the image the launcher runs, and CI's
  `bolt-live` job runs that. That Neo4j's Bolt TLS is optional, and its
  certificate is signed by a certificate authority the run makes. The leg
  runs twice:
  - `untrusted`, before that certificate authority is in the system's
    store: `bolt+s` must refuse the certificate as an unknown issuer;
  - `trusted`, after `update-ca-certificates` adds it: everything must
    hold over `bolt` and `bolt+s`.

  Over each it proposes every version, then each alone, and holds every
  message and marker this crate writes, and the nodes, relationships and
  paths it reads, against that Neo4j, including answers longer than a TLS
  record and GOODBYE over TLS; a value of every temporal and spatial
  structure sent and answered back as sent; and those Neo4j makes (`date`,
  `localtime`, `time` and `datetime` at offsets ahead of and behind UTC,
  `datetime` in Europe/Paris, `localdatetime`, a `duration` of negative
  parts, and a `point` in each of its four coordinate reference systems,
  7203, 9157, 4326 and 4979) read as their fields, before 1970 and to the
  nanosecond; and bookmarks: handed back by COMMIT (after a write, a further
  write, a read and no statement) and by a statement on its own (after a
  write and a read), waited for by BEGIN and by RUN on another connection of
  the pool, several at once, and one Neo4j can't read refused with its code;
  and an idle connection Neo4j killed (`dbms.killConnection`), which the
  pool passes over for a new one.
  It is what holds the byte shapes restated here from Neo4j's
  documentation. Against a Neo4j
  of your own, which it deletes every `BoltLive` node of, with the last
  argument saying whether `bolt+s` should trust its certificate:

  ```text
  printf '%s\n' "$password" | cargo run --example bolt_live -- 127.0.0.1 7687 neo4j neo4j trusted
  ```
