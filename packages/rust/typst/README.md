# xynolog-typst

Typst source compiled to a PDF by the `typst` program, and where on its pages
each cited claim ended.

**Not published.** It is a crate of this workspace, built into the
[Worker](../../../worker/README.md) and its crate `xynolog-worker-jobs`.
`scripts/check-dependency-boundaries.sh` holds that it links no library of
Typst's and no network crate.

- `TypstCompiler` runs the program at the path it is given. `compile` answers
  the PDF. `compile_landing` also marks the end of each claim, and answers
  where each mark landed (`Landed`).
- **A source the compiler refuses is an answer** (`Refused`), with what the
  compiler said of it. A compiler that can't be run is `CompilerFailed`.
- **A source reaches nothing but itself:** no file outside a directory made for
  the one compile, nothing of the Worker's environment, and no package. It has
  the SDK's `PDF_COMPILE_TIMEOUT` to compile in.
- **One source is the same bytes every time:** the creation time is always
  `PINNED_CREATION_TIMESTAMP`.

`src/tests.rs` holds how the program is run, with a stand-in for it.
`tests/compiler.rs` runs the real one, the `typst` the Worker's image ships.
