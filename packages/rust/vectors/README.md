# xynolog-vectors

What a Xynolog service asks of a vector index and of an embedding
provider, with no index and no provider in it.

**Not published.** It is a crate of this workspace. A service's logic names
these traits alone. The drivers that implement them, and the factory that
makes the one a configuration names, are
[`xynolog-vectors-drivers`](../vectors-drivers/README.md), which only a
service's binary depends on. `scripts/check-dependency-boundaries.sh`
holds that this crate links no vendor's crate, no HTTP crate, and not the
drivers.

| Module | What it holds |
|---|---|
| `store` | `VectorReader` and `VectorStore`: the index of one knowledge base, of resources' chunks, of annotations, and of what is remembered of each declined resource. Its points, stamps, filters and results, and `StoreError`. |
| `payload` | What a point is: the key and the Qdrant id it is kept under, the payload it carries, and the stamp and the search result read back from one. Protocol's `vectors/payload-cases.json` states each, and `tests/payload_cases.rs` runs every case. |
| `merge` | The results of several searches as one, the best of each resource. |
| `embedding` | `EmbeddingProvider`, what a text is for, a provider's failure, and how a provider is asked: Protocol's `embedding/requests.json`, read through the SDK as `policy()`. `resolve_dimensions` asks a provider that may not be ready yet how wide its vectors are, as often as the table's `startAgain`. |

The waits of a start, which no table of Protocol owns, are held to its
Python twin's, [`shared/python/vectors`](../../../shared/python/vectors/README.md),
by a census (`src/python_census.rs`) that reads them from the Python
source. It goes when the Python twin does.
