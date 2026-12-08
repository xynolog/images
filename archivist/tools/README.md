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
