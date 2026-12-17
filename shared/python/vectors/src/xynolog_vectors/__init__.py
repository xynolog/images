"""The vector index Xynolog's Python services write and search, and the embedding providers that make its vectors.

Every name is imported from the module that has it, and from nowhere else:
what an index is asked and answers (`xynolog_vectors.store`); what a point of
it is (`xynolog_vectors.payload`); folding the chunks a search found to one
entry for each resource (`xynolog_vectors.merge`); and what an embedding
provider is asked and answers, with the failure one raises
(`xynolog_vectors.embedding`).

An index is a module too: `xynolog_vectors.qdrant`, the reader of an index
in a Qdrant, which asks it over its HTTP API, and `xynolog_vectors.memory`,
a store that holds its index in the process. So is a provider:
`xynolog_vectors.ollama`, `xynolog_vectors.voyage`, and
`xynolog_vectors.mock`, which asks nobody and answers a vector worked out
from the text, for tests. A service makes the reader and the provider its
configuration document names with `xynolog_vectors.factory`. Importing this
package imports none of them.
"""
