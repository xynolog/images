# xynolog-text

Where a text is cut into chunks, and about how many tokens it is.

**Not published.** It is a crate of this workspace, built into the
[Smelter](../../../smelter/README.md), which cuts a resource's text into
the chunks it embeds, and into [`xynolog-inference`](../inference/README.md),
which measures a prompt against a model's window.

- `Chunking` is how a text is cut: a chunk's size, and how much of it the
  next repeats, both in tokens. A chunk size of 0 is refused when it is
  made.
- `chunk_text` cuts a text whole. `cut_chunk` makes one cut, and answers
  where the next one starts.
- `estimate_tokens` is the estimate all of it is sized by: code points
  divided by four, rounded up.

Every length and offset counts Unicode code points.

`tests/chunk_cases.rs` runs every case of Protocol's
[`chunk-cases.json`](https://github.com/xynolog/protocol/blob/main/definitions/tables/text/chunk_cases.ml).
It links no network crate, which `scripts/check-dependency-boundaries.sh`
holds, so any crate may link it.
