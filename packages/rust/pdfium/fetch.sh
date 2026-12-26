#!/bin/sh
# fetch.sh <archives> <into> — the PDFium pdfium.json (beside this script)
# pins for this machine's architecture, held to its sha256 and unpacked whole
# at <into>: the library at <into>/lib/libpdfium.so, the VERSION the reader's
# stamp reads, and the LICENSE and licenses/ of PDFium and of what is built
# into it. The archive is kept in <archives>, named for its sha256, and is
# fetched only when it is not there.
#
# The Smelter's image build runs it, and so does the Alpine leg of
# scripts/test-rust.sh. It needs curl, jq, sha256sum and tar.
set -eu
USAGE="usage: fetch.sh <archives> <into>"
ARCHIVES="${1:?$USAGE}"
INTO="${2:?$USAGE}"
PIN="$(dirname "$0")/pdfium.json"

case "$(uname -m)" in
  x86_64) arch=amd64 ;;
  aarch64) arch=arm64 ;;
  *) echo "$PIN pins no PDFium for $(uname -m)" >&2; exit 1 ;;
esac
build="$(jq -er .build "$PIN")"
name="$(jq -er --arg arch "$arch" '.archives[$arch].name' "$PIN")"
sha256="$(jq -er --arg arch "$arch" '.archives[$arch].sha256' "$PIN")"

archive="$ARCHIVES/$sha256.tgz"
if [ ! -f "$archive" ]; then
  curl --fail --silent --show-error --location --output "$archive.part" \
    "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F$build/$name"
  echo "$sha256  $archive.part" | sha256sum -c -s -
  mv "$archive.part" "$archive"
fi
echo "$sha256  $archive" | sha256sum -c -s -
mkdir "$INTO"
tar -C "$INTO" -xzf "$archive"
