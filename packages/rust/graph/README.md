# xynolog-graph

What a Xynolog service asks of the graph a knowledge base's record is
projected into, with no graph server in it.

**Not published.** It is a crate of this workspace. A service's logic names
these traits alone; the stores that implement them, in memory and on a
graph server, and the factory that makes the one a configuration names, are
the drivers' crate, which only a service's binary depends on.
`scripts/check-dependency-boundaries.sh` holds that this crate links no
HTTP crate, no vendor's crate, and no drivers'.

| Module | What it holds |
|---|---|
| `store` | `GraphReader` and `GraphDatabase`: the graph as a service that only reads it asks it, and as the one that writes it does. A reader has no member that writes. What their members take and answer, and `GraphError`. |
| `codec` | What a node holds of an annotation, of a resource, of a conversation and of a turn, how a node and its tag edges, and a conversation with its turns, are read back, what an update leaves, and what each codec refuses, by the field's name. Protocol's `graph/codec-cases.json` states each, and `tests/codec_cases.rs` runs every case. |
| `schema` | The names of the graph every store keeps: each kind of node's label, key and lookups, each kind of relationship's type and the kinds it joins, and what marks a stub. They are Protocol's `graph/schema.json`, as the SDK embeds it: a store reads its unique keys and its indexes from `nodes()`. `tests/schema.rs` holds each node's key and lookups to what the codec writes. |
| `database` | The database a knowledge base's graph is in, named from its DID. `tests/database_cases.rs` holds it to Protocol's `graph/database-cases.json`. |
| `listing` | What a store answers in an order or a count its server does not express: a listing of resources, filtered, ordered and paged; the order annotations are answered in, and the one that what refers to a resource is, annotations and conversations together; and how many resources have each entity type. `tests/listing.rs` holds the listing and those orders. |

The traits assume nothing every graph server lacks: no transaction spans two
requests, no index or constraint is managed through them, and every id is a
string. A driver makes what its server needs of its own.
