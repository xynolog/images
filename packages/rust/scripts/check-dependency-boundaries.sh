#!/usr/bin/env bash
# check-dependency-boundaries.sh — what some crates must never link, and what
# a service's binary must, as cargo resolves each crate's normal dependencies
# at its default features:
#
#   - xynolog-core, xynolog-http-service, xynolog-observability and
#     xynolog-dispatcher-handlers reach no NATS client. xynolog-core reaches
#     async-nats only through its `nats` feature, which a crate must ask for,
#     so with that feature it does: the one way in, and proof the check sees it.
#     scripts/check-broker-boundary.mjs holds the source side.
#   - xynolog-logging, the services' log lines, links no network crate: no
#     HTTP crate, no NATS crate and no OTLP exporter, so a crate that may
#     link none of those logs through it. xynolog-observability exports over
#     OTLP, and so reaches opentelemetry-otlp: proof the check sees what the
#     logger must not link.
#   - xynolog-text, how a text is cut and measured, links no HTTP or NATS
#     crate and no -drivers crate, so that a crate that may link none of those
#     cuts a text by it.
#   - xynolog-archivist-record reaches no network and runs no git: it links no
#     HTTP, git or NATS crate.
#   - The Smelter's drivers each link only what they drive:
#     xynolog-smelter-pdfium no OCR engine's crate, xynolog-smelter-tesseract
#     no PDF reader's crate and no library of Tesseract's (it runs the
#     program), neither the other, and neither an HTTP or NATS crate or a
#     -drivers crate. xynolog-smelter-pdfium reaches pdfium-render: proof the
#     rows that refuse a PDFium crate see one. smelter/pdfium's clippy.toml
#     holds its source side: it starts no process.
#   - xynolog-smelter-extraction, the Smelter's rules, links no reader's or
#     engine's library: no PDFium, Tesseract or Leptonica crate, nothing that
#     loads a library at run time, no HTTP or NATS crate, and no -drivers
#     crate. Its clippy.toml holds the source side: it starts no process.
#   - xynolog-smelter-follow, what the Smelter does as it follows the
#     record, links no driver: no -drivers crate, neither of the Smelter's
#     drivers, no reader's or engine's library and nothing that loads one at
#     run time, and no vendor's crate. The binary, xynolog-smelter, hands it
#     the ones its configuration names.
#   - Of the workspace, xynolog-smelter alone links xynolog-vectors-drivers,
#     xynolog-smelter-pdfium and xynolog-smelter-tesseract: every other crate
#     that reaches one is refused, by its name.
#   - xynolog-service, which every service of a knowledge base beside the
#     Archivist runs on, names no vendor: it links no -drivers crate and no
#     vendor's crate (NATS's, Qdrant's, PDFium's). A service reaches a vendor
#     only through the drivers its binary hands it.
#   - xynolog-vectors, the vector index's and the embedding provider's
#     concepts, links no HTTP crate, no vendor's and no drivers' crate. Its
#     drivers, xynolog-vectors-drivers, reach reqwest through each vendor's
#     feature, which their default features name, so with those they do:
#     proof the check sees what the concepts must not link. With no feature
#     they reach no HTTP crate.
#   - xynolog-graph, the graph's concepts, links no HTTP crate, no vendor's
#     (no Neo4j or Gremlin client, no Qdrant's) and no drivers' crate. That
#     the check sees reqwest at all, xynolog-vectors-drivers' row proves.
#   - xynolog-weaver-follow, what the Weaver does as it follows the record,
#     links no driver: no -drivers crate, not the Bolt client, and no
#     vendor's crate (no Neo4j or Gremlin client, and neither NATS's nor
#     Qdrant's). It writes through xynolog-graph's traits, to the store the
#     binary, xynolog-weaver, hands it: the one its configuration names. Its
#     tests write to xynolog-graph-drivers' store in memory, a
#     dev-dependency, which a check of normal dependencies does not see.
#   - xynolog-librarian-answers, what the Librarian answers, links no driver:
#     no -drivers crate, not the Bolt client, and no vendor's crate (no Neo4j
#     or Gremlin client, and neither NATS's nor Qdrant's). The binary hands it
#     the stores and the models its configuration names. Its tests fill the
#     stores in memory, dev-dependencies, which a check of normal
#     dependencies does not see.
#   - xynolog-worker-jobs, what the Worker does of a job, links no driver: no
#     -drivers crate, no HTTP or NATS crate and no OTLP exporter. It asks a
#     model through xynolog-inference's client, and the binary,
#     xynolog-worker, hands it the one a job's engine names. Its tests ask
#     xynolog-inference-drivers' mock, a dev-dependency, which a check of
#     normal dependencies does not see.
#   - xynolog-worker-typst, the Worker's PDFs, runs the `typst` program: it
#     links no library of Typst's, no HTTP or NATS crate and no -drivers
#     crate.
#   - xynolog-inference, what a service asks of a model, links no HTTP
#     crate, no NATS crate and no -drivers crate: it reaches the bus through
#     the SDK, and no provider at all. Its drivers,
#     xynolog-inference-drivers, reach reqwest through each provider's
#     feature, which their default features name, so with those they do:
#     proof the check sees what xynolog-inference must not link. With no
#     feature they reach no HTTP crate. Of the workspace, only a service's
#     binary may link them, and none does yet: every crate that does is
#     refused, by its name.
#   - xynolog-graph-drivers, the graph's stores and the factory that makes
#     the one a configuration names, is a service binary's to link: of the
#     workspace, xynolog-weaver alone links it. Its Neo4j store reaches
#     reqwest and xynolog-bolt through the `neo4j` feature, which its default
#     features name, so with those it does: proof the next check sees them.
#     With none of its stores' features it links no HTTP crate and no Bolt
#     client: the store in memory reaches nothing.
#   - A service's image serves whichever store its configuration names, so its
#     binary links its drivers with every feature they have: xynolog-weaver
#     xynolog-graph-drivers, and xynolog-smelter xynolog-vectors-drivers. Each
#     names them in its manifest, and one the drivers gained and it did not
#     would compile, and be refused when the service starts.
#   - xynolog-bolt, Neo4j's Bolt protocol, is the client's own: it links no
#     Bolt or Neo4j crate of a vendor's, no HTTP or NATS crate, not the SDK
#     and no -drivers crate. Of the workspace, xynolog-graph-drivers alone
#     links it, for its Neo4j store.
#   - xynolog-supervisor, the supervisor, is a program alone: no crate of the
#     workspace links it. A service that did would read what the supervisor
#     reads (SUPERVISE_PROBE), which no row of the service environment table
#     lists, and scripts/check-service-environment.mjs would refuse it.
#
# Each crate is resolved alone (-p), so no other member's features unify into
# it. A dependency added anywhere below one of these crates fails here.
set -euo pipefail
# A cargo tree that fails, inside $(...), fails the script rather than leaving
# nothing to search.
shopt -s inherit_errexit
cd "$(dirname "$0")/.."

status=0

# linked <crate> <pattern> [<cargo tree argument>...]: the crates matching
# <pattern> among <crate>'s normal dependencies.
linked() {
  local crate="$1" pattern="$2" tree
  shift 2
  tree="$(cargo tree --locked -p "$crate" -e normal --prefix none "$@")"
  grep -E "^($pattern) v" <<<"$tree" | sort -u || true
}

refuse() {
  local crate="$1" pattern="$2" found
  found="$(linked "$crate" "$pattern")"
  if [[ -n "$found" ]]; then
    echo "$crate links what it must not:" >&2
    sed 's/^/    /' <<<"$found" >&2
    status=1
  fi
}

for crate in xynolog-core xynolog-http-service xynolog-observability xynolog-dispatcher-handlers; do
  refuse "$crate" 'async-nats'
done
reached="$(linked xynolog-core 'async-nats' --features nats)"
if [[ -z "$reached" ]]; then
  echo "xynolog-core's nats feature no longer reaches async-nats: the check above can no longer see the broker" >&2
  status=1
fi
refuse xynolog-logging 'reqwest|hyper|h2|async-nats|opentelemetry-otlp'
reached="$(linked xynolog-observability 'opentelemetry-otlp')"
if [[ -z "$reached" ]]; then
  echo "xynolog-observability no longer reaches opentelemetry-otlp: the row that refuses it to xynolog-logging can no longer see it" >&2
  status=1
fi
refuse xynolog-text 'reqwest|hyper|axum|h2|xynolog-http-[a-z]+|async-nats|xynolog-[a-z-]+-drivers'
refuse xynolog-archivist-record 'reqwest|hyper|axum|git2|gix|xynolog-http-[a-z]+|async-nats'
refuse xynolog-smelter-pdfium 'tesseract[a-z0-9_-]*|leptess|leptonica[a-z0-9_-]*|xynolog-smelter-tesseract|reqwest|hyper|axum|async-nats|xynolog-[a-z-]+-drivers'
refuse xynolog-smelter-tesseract 'pdfium[a-z0-9_-]*|tesseract[a-z0-9_-]*|leptess|leptonica[a-z0-9_-]*|libloading|xynolog-smelter-pdfium|reqwest|hyper|axum|async-nats|xynolog-[a-z-]+-drivers'
reached="$(linked xynolog-smelter-pdfium 'pdfium[a-z0-9_-]*')"
if [[ -z "$reached" ]]; then
  echo "xynolog-smelter-pdfium no longer reaches a PDFium crate: the rows that refuse one can no longer see it" >&2
  status=1
fi
refuse xynolog-smelter-extraction 'pdfium[a-z0-9_-]*|tesseract[a-z0-9_-]*|leptess|leptonica[a-z0-9_-]*|libloading|reqwest|hyper|axum|async-nats|xynolog-[a-z-]+-drivers'
refuse xynolog-smelter-follow 'xynolog-[a-z-]+-drivers|xynolog-smelter-pdfium|xynolog-smelter-tesseract|pdfium[a-z0-9_-]*|tesseract[a-z0-9_-]*|leptess|leptonica[a-z0-9_-]*|libloading|async-nats|qdrant-client'
for driver in xynolog-vectors-drivers xynolog-smelter-pdfium xynolog-smelter-tesseract; do
  # The crates of the workspace that name the driver among their normal
  # dependencies: the first line is the driver itself.
  linkers="$(cargo tree --locked --workspace -e normal --invert "$driver" --depth 1 --prefix none --format '{p}' | sed 1d | cut -d' ' -f1 | sort -u)"
  if [[ "$linkers" != "xynolog-smelter" ]]; then
    echo "$driver is linked by what is not xynolog-smelter, or by nothing:" >&2
    sed 's/^/    /' <<<"$linkers" >&2
    status=1
  fi
done
refuse xynolog-service 'xynolog-[a-z-]+-drivers|async-nats|qdrant-client|pdfium-render'
refuse xynolog-vectors 'reqwest|hyper|axum|h2|xynolog-http-[a-z]+|async-nats|xynolog-vectors-drivers'
reached="$(linked xynolog-vectors-drivers 'reqwest')"
if [[ -z "$reached" ]]; then
  echo "xynolog-vectors-drivers no longer reaches reqwest: the check above can no longer see a vendor's HTTP crate" >&2
  status=1
fi
slim="$(linked xynolog-vectors-drivers 'reqwest|hyper|h2' --no-default-features)"
if [[ -n "$slim" ]]; then
  echo "xynolog-vectors-drivers links an HTTP crate with none of its vendors' features:" >&2
  sed 's/^/    /' <<<"$slim" >&2
  status=1
fi
refuse xynolog-graph 'reqwest|hyper|axum|h2|xynolog-http-[a-z]+|async-nats|neo4rs|gremlin[a-z0-9_-]*|qdrant-client|xynolog-[a-z-]+-drivers'
refuse xynolog-weaver-follow 'xynolog-[a-z-]+-drivers|xynolog-bolt|neo4rs|neo4j[a-z0-9_-]*|gremlin[a-z0-9_-]*|async-nats|qdrant-client'
refuse xynolog-librarian-answers 'xynolog-[a-z-]+-drivers|xynolog-bolt|neo4rs|neo4j[a-z0-9_-]*|gremlin[a-z0-9_-]*|async-nats|qdrant-client'
refuse xynolog-worker-jobs 'xynolog-[a-z-]+-drivers|reqwest|hyper|axum|h2|xynolog-http-[a-z]+|async-nats|opentelemetry-otlp'
refuse xynolog-worker-typst 'typst[a-z0-9_-]*|reqwest|hyper|axum|h2|xynolog-http-[a-z]+|async-nats|xynolog-[a-z-]+-drivers'

refuse xynolog-inference 'reqwest|hyper|axum|h2|xynolog-http-[a-z]+|async-nats|xynolog-[a-z-]+-drivers'
reached="$(linked xynolog-inference-drivers 'reqwest')"
if [[ -z "$reached" ]]; then
  echo "xynolog-inference-drivers no longer reaches reqwest: the check above can no longer see a provider's HTTP crate" >&2
  status=1
fi
slim="$(linked xynolog-inference-drivers 'reqwest|hyper|h2' --no-default-features)"
if [[ -n "$slim" ]]; then
  echo "xynolog-inference-drivers links an HTTP crate with none of its providers' features:" >&2
  sed 's/^/    /' <<<"$slim" >&2
  status=1
fi
linkers="$(cargo tree --locked --workspace -e normal --invert xynolog-inference-drivers --depth 1 --prefix none --format '{p}' | sed 1d | cut -d' ' -f1 | sort -u)"
if [[ -n "$linkers" ]]; then
  echo "xynolog-inference-drivers is linked by a crate of the workspace, where only a service's binary may link it, and none does yet:" >&2
  sed 's/^/    /' <<<"$linkers" >&2
  status=1
fi

linkers="$(cargo tree --locked --workspace -e normal --invert xynolog-graph-drivers --depth 1 --prefix none --format '{p}' | sed 1d | cut -d' ' -f1 | sort -u)"
if [[ "$linkers" != "xynolog-weaver" ]]; then
  echo "xynolog-graph-drivers is linked by what is not xynolog-weaver, or by nothing:" >&2
  sed 's/^/    /' <<<"$linkers" >&2
  status=1
fi
for reached in reqwest xynolog-bolt; do
  if [[ -z "$(linked xynolog-graph-drivers "$reached")" ]]; then
    echo "xynolog-graph-drivers no longer reaches $reached: the check below can no longer see it" >&2
    status=1
  fi
done
slim="$(linked xynolog-graph-drivers 'reqwest|hyper|h2|xynolog-bolt' --no-default-features)"
if [[ -n "$slim" ]]; then
  echo "xynolog-graph-drivers links an HTTP crate or the Bolt client with none of its stores' features:" >&2
  sed 's/^/    /' <<<"$slim" >&2
  status=1
fi
janusgraph="$(linked xynolog-graph-drivers 'xynolog-bolt|rustls|tokio-rustls' --no-default-features --features janusgraph)"
if [[ -n "$janusgraph" ]]; then
  echo "xynolog-graph-drivers links the Bolt client or TLS with only the janusgraph feature, whose server is asked over plain HTTP:" >&2
  sed 's/^/    /' <<<"$janusgraph" >&2
  status=1
fi

# features <drivers> <cargo tree argument>...: the features <drivers> is
# resolved with there, but `default`, which only names others.
features() {
  local drivers="$1"
  shift
  cargo tree --locked "$@" -e normal --prefix none --format '{p} {f}' | grep "^$drivers v" | sort -u | sed 's/.* //; s/^default,//'
}
for pair in 'xynolog-weaver xynolog-graph-drivers' 'xynolog-smelter xynolog-vectors-drivers'; do
  read -r binary drivers <<<"$pair"
  every="$(features "$drivers" -p "$drivers" --all-features)"
  asked="$(features "$drivers" -p "$binary")"
  if [[ -z "$every" || "$asked" != "$every" ]]; then
    echo "$binary links $drivers with the features '$asked', and it has '$every': an image serves every one" >&2
    status=1
  fi
done

refuse xynolog-bolt 'neo4rs|neo4j[a-z0-9_-]*|reqwest|hyper|axum|h2|async-nats|xynolog|xynolog-[a-z-]+-drivers'
linkers="$(cargo tree --locked --workspace -e normal --invert xynolog-bolt --depth 1 --prefix none --format '{p}' | sed 1d | cut -d' ' -f1 | sort -u)"
if [[ -n "$linkers" && "$linkers" != "xynolog-graph-drivers" ]]; then
  echo "xynolog-bolt is linked by what is not xynolog-graph-drivers:" >&2
  sed 's/^/    /' <<<"$linkers" >&2
  status=1
fi

linkers="$(cargo tree --locked --workspace -e normal --invert xynolog-supervisor --depth 1 --prefix none --format '{p}' | sed 1d | cut -d' ' -f1 | sort -u)"
if [[ -n "$linkers" ]]; then
  echo "xynolog-supervisor is linked by a crate of the workspace:" >&2
  sed 's/^/    /' <<<"$linkers" >&2
  status=1
fi

exit "$status"
