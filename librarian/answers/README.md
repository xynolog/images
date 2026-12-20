# xynolog-librarian-answers

What the Librarian answers, worked out from what it is handed to read: the
graph, the vector index, the record, a resource's bytes and a model.

**Not published.** It is a crate of this workspace. The binary
`xynolog-librarian` ([`librarian`](../src/main.rs)) hands it the stores and
the models its configuration names. The Librarian the image runs is the
Python service beside them ([`librarian`](../README.md)).

It reaches its stores and its models through traits alone, and it writes
nothing:
[`check-dependency-boundaries.sh`](../../packages/rust/scripts/check-dependency-boundaries.sh)
refuses it a driver's crate and a vendor's, and `tests/census.rs` a trait
that writes a store.

| Module | What it is |
|---|---|
| `librarian` | The Librarian: it takes each frame of its stream, tells the two waits of each signal, and answers each request once |
| `reads` | What it is handed beside the shared crates' traits: the record, the profiles, the anchored texts, the two waits, and the count of what a gather went without |
| `record` | The record and the profiles, read over the bus |
| `progress` | The two waits: what `weave:applied` and `smelt:settled` have signalled of each resource |
| `telemetry` | The count, on the meter the process installed |
| `annotation_gather`, `resource_gather` | The context gathered around an annotation, and around a resource |
| `gathering` | What both gathers read by and have in common, and why one is not answered |
| `summary` | An annotation's summary |
| `referenced_by` | What refers to a resource, a page at a time |
| `knowledge_graph` | The knowledge graph around a resource, and the wait for a graph that is behind the record |
| `reference_search` | What a reference could refer to: four sources, scored, and scored again by a model |
| `score` | One candidate's score, its reason, and the one rounding |
| `text_search` | Resources found by text, by meaning where the graph finds none, their previews, and the reply |
| `searching` | What both searches read by |
| `naming` | The read of the profiles a search's reply is named by: `xynolog-core` says whose, and names it |
| `window` | The text around an annotation's selection |
| `prompts`, `replies` | The five prompts a model is sent, and what is read of its reply |
| `resource_text` | A resource's text, and its preview |
| `grace` | A resource read from the graph, or from the record where the graph has none |
| `said` | The lines logged that a reader of the output relies on, each built from its row of Protocol's table |
| `limit` | The least limit of a search |
| `bounds` | How many things a list of a reply holds at most, read from its schema |

Of the traits in `reads`, the anchored texts have no implementation here:
the gateway is the binary's to ask.

The replies to the two searches have their principals named. A gather's and
a summary's do not: what is in them is as the Archivist answered it, which
has named their principals already.

## Tests

- `tests/answers/` runs the score, search, knowledge-graph, derive-views,
  window, prompt and reply tables of Protocol's `specs/src/librarian` and the
  naming table of its `specs/src/principals`, read through the SDK, and what the contract says that no row of them states:
  the gathers, the summary and the two waits among it. `librarian` is the
  Librarian on a bus in the process, from the frame that asks to the reply.
  `messages` runs the tests that meet what each row of the messages table's
  `logged` is said of, and holds the lines they log to those rows.
  The derive-views table judges the SDK's own reading, which this crate
  asks and has no second one of.
- `tests/census.rs` holds the crate, and the binary, to writing no store.
- `src/python_census.rs` holds the values no case would catch (the waits for
  the graph, how long a signal is kept, a search's limits, a gather's
  defaults) to the Python Librarian's source. It goes when the Python does.
