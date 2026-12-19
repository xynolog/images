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

| Module | What it is |
|---|---|
| `reads` | What it is handed beside the shared crates' traits: the record, the wait for the graph, and the count of what a gather went without |
| `knowledge_graph` | The knowledge graph around a resource, and the wait for a graph that is behind the record |
| `reference_search` | What a reference could refer to: four sources, scored, and scored again by a model |
| `score` | One candidate's score, its reason, and the one rounding |
| `text_search` | Resources found by text, by meaning where the graph finds none, and their previews |
| `window` | The text around an annotation's selection |
| `prompts`, `replies` | The five prompts a model is sent, and what is read of a structured reply |
| `grace` | A resource read from the graph, or from the record where the graph has none |
| `limit`, `resource_text` | The least limit of a search, and a resource's preview |

The record, the wait and the count have no implementation here yet, and
neither search writes the names of people into its reply yet.

## Tests

- `tests/answers/` runs the score, search, knowledge-graph, derive-views,
  window, prompt and reply tables of Protocol's `specs/src/librarian`, read
  through the SDK, and what the contract says that no row of them states.
  The derive-views table judges the SDK's own reading, which this crate
  asks and has no second one of.
- `tests/census.rs` holds the crate to its writing nothing.
- `src/python_census.rs` holds the values no case would catch (the waits for
  the graph, a search's limits) to the Python Librarian's source. It goes
  when the Python does.
