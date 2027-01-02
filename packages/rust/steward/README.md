# xynolog-steward

The Steward: it goes by the rules of what a knowledge base must have, and asks
for a job where one says that something is lacking.

**Not published.** It is a crate of this workspace, built into the
[dispatcher](../../../dispatcher/README.md), which runs it on a stream of its
own. It reaches the record and the queue by the bus alone, through a
`Transport` the binary hands it: it links neither of the dispatcher's crates,
nor a broker's client (`scripts/check-dependency-boundaries.sh`).

| Module | What it holds |
|---|---|
| `rules` | Protocol's rules and the words it defines, read as they are written, and what a resource lacks by a rule. It has code for the words that are facts, and goes by no rule's name and no defined word's |
| `look` | What is to be done about a thing that is lacking, by how the rule's jobs for it stand |
| `jobs` | The jobs the queue has, a little of each, and how much a rule asks for when its jobs keep failing |
| `job_id` | The id of a job a rule asks for, derived from what it asks for |
| `known` | What it has heard, and what it is to do next. It asks for nothing itself |
| `steward` | `Steward`: what hears, reads and asks, and what it logs and counts |

What it does is in Protocol's
[STEWARD.md](https://github.com/xynolog/protocol/blob/main/contract/STEWARD.md),
and the rules are in
[`definitions/tables/steward/rules.ml`](https://github.com/xynolog/protocol/blob/main/definitions/tables/steward/rules.ml).
The first four modules read no record and no queue, and the tests here hold
them to Protocol's tables. The whole is held to
[Protocol's `steward` suite](https://github.com/xynolog/protocol/blob/main/conformance/ocaml/steward/README.md),
against the dispatcher's binary.

**It keeps a list of the jobs of its own,** and not the SDK's unit of every
job. That unit gives all of them anew at each change, which a queue of many
thousands makes slow, and the Steward needs to know which job changed. What it
holds and when it asks is held to Protocol's cases of that unit all the same
(`src/following_cases.rs`). It differs in one thing: a list that was refused
for good is asked for again at the next look at everything too, since a Steward
that has no list is idle.
