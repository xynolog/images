# Archivist maintenance tools

`cleanup-missing-storage-events.ts` is a manual filesystem maintenance tool for
resource event streams whose storage file is missing. Without `--confirm` it reports
candidates; `--confirm` deletes their streams. It is not part of builds or startup.

It takes a Protocol checkout first, then the knowledge base's root, and reads where
the streams are filed from that checkout's `archivist/layout.json` and
`archivist/shard-cases.json` ([layout.ml](https://github.com/xynolog/protocol/blob/main/definitions/tables/archivist/layout.ml),
[shard_cases.ml](https://github.com/xynolog/protocol/blob/main/definitions/tables/archivist/shard_cases.ml)).
Name the Protocol the knowledge base's Archivist was built with: the builds check it out at `protocol/`.

The tool replays creation, move, and archive events. Review its report against the
knowledge base before requesting deletion, especially for resources with multiple
representations, which this older tool does not enumerate.

## `convert-instruments.rs`

A program, run by hand, that brings an event log to the shape
[ARCHIVIST.md](https://github.com/xynolog/protocol/blob/main/contract/ARCHIVIST.md) gives it. The
rest of a knowledge base reads no other. It is an example target of `xynolog-archivist-record` and
reads the log with the Archivist's own code. It is in no image, starts nothing and runs no git.

It changes the three events that make something, `yield:created`, `yield:cloned` and `mark:added`:

- The `model`, `provider` and `parameters` of the agent that sent the event become the event's
  `instrument`: its `name`, `provider` and `settings`.
- The `name` of an agent goes, a person's and software's alike. A reply takes it from the agent's
  profile, and gives no name of an agent that has none.
- A `generator`, `creator` or `wasAttributedTo` that is missing is added, as the Archivist writes
  it. Who made the thing is the event's sender. Who asked is its `creator`, or its sender where
  that is a person and it names no creator. Nobody asks for a copy: its sender is both.
- An annotation can name software as its `generator` though a person sent it as their own: they are its
  `creator`, and the event says nothing else of who made it or with what. The person made it, and is
  now its `generator`. What the software ran is what they used, and becomes the event's `instrument`,
  as the event says it. Where it says nothing of that, there is no `instrument`. Which software it was
  goes: its `@id`, its `name` and its `worker`.

Every other line stays as it is, byte for byte, and a second run changes nothing.

`convert-instruments.sh` builds and runs it in the Rust toolchain's container, against the SDK that
`SDK_REPO` or `SDK_ARTIFACTS` names, as `make test-rust` does. With the path of the knowledge base's
root:

```bash
archivist/tools/convert-instruments.sh /path/to/kb
archivist/tools/convert-instruments.sh /path/to/kb --confirm
```

1. Commit what the knowledge base holds, and stop it. An Archivist that runs appends to the same
   files. The program writes nothing when it finds the log changed before the first file takes its
   place. An event recorded after that is lost, and it cannot tell that an idle Archivist is there.
2. Run it without `--confirm`. It says how many events change, and in which files, and writes nothing.
   Look at each event it says its sender made: the log named software as the maker of that one. Where
   the person did not make it, or did not use the model it gives, do not go on.
3. Run it with `--confirm`. Each file is written whole beside the old one and then takes its place.
   A run that is cut short is finished by the next.
4. Delete `.xynolog/events/__system__/`, where the knowledge base has it: the Archivist does not start
   while it is there. Its lines go nowhere else. The next start adds the default entity types again.
   Any other entity type and every tag schema is there once somebody adds it again, and a name once
   whoever has it next writes.
5. Look at `git diff`, and commit.
6. Clear the graph, and start the knowledge base with `skipRebuild` not set, so that every view is
   built again from the log. Where the graph was not cleared, send `weave:rebuild` for the whole graph:
   it still holds what the old lines said.

What it reports, by file and line:

- **Its sender made it:** an annotation that named software as its maker: the event's type and id, the
  DID of the person who sent it and is now its maker, and the model and provider they used, or that the
  event names no model. How many there are of each person and model stands near the end.
- **Left as it is:** a line that is no event, or a directory that is no stream. The Archivist passes
  over it too. It stops nothing.
- **Not converted:** an event that does not say enough, or says something no rule here covers: a
  model on an agent that is neither the sender nor the `generator` above, a further member of that
  `generator`, a provider or settings with no model, a setting an `Instrument` cannot have,
  software's event that does not say who asked, a person's event whose `creator` is another and that
  does not say who made the thing, an agent whose `@type` is not its DID's. The report gives the
  event's type and id, the place in it and the reason, and never a value. While there is one, nothing
  is written, with `--confirm` too. What such an event should say is for the person who keeps the
  knowledge base to decide. A line edited by hand is spelled as the log's are: one line of compact
  JSON, with no space between its parts and each member once, ended by a single newline. One that is
  spelled otherwise and still has to change is not converted either.

It is deleted once the logs it was written for are converted, with what is there only for it: its
script, its two entries in [archivist/record/Cargo.toml](../record/Cargo.toml), and the `pub` of
`event_in`, `files` and `failed` in that crate.
