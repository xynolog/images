#!/bin/sh
# tool-image.sh <uv|typst> — the image the Python images' Dockerfiles copy a
# build tool from, printed: uv from the one `FROM ghcr.io/astral-sh/uv:<version>
# AS uv` line of every Python image's Dockerfile, which must all name the one
# image, and typst from the worker's one `COPY --from=<typst image>` line.
#
# Those Dockerfile lines are the one place the tools' versions are written,
# and the lines Dependabot bumps. What runs a tool outside an image asks here,
# so the lines are read in one place and one way: scripts/python-checks-image.sh
# (uv and typst), scripts/test-rust.sh (typst) and
# scripts/build-shared-python.sh (uv).
#
# A Dockerfile with no such line or more than one, or Dockerfiles that name
# different images, print nothing and fail.
set -eu
TOOL="${1:?usage: tool-image.sh <uv|typst>}"
cd "$(dirname "$0")/.."

case "$TOOL" in
  uv)
    pattern='^FROM \(ghcr.io/astral-sh/uv:[^ ]*\) AS uv$'
    images=$(scripts/image-groups.sh PYTHON_IMAGES)
    set --
    for image in $images; do set -- "$@" "$image/Dockerfile"; done
    ;;
  typst)
    pattern='^COPY --from=\([^ ]*typst[^ ]*\) .*$'
    set -- worker/Dockerfile
    ;;
  *)
    echo "usage: tool-image.sh <uv|typst>" >&2
    exit 2
    ;;
esac

found=
for dockerfile; do
  named=$(sed -n "s|$pattern|\1|p" "$dockerfile")
  case "$named" in
    '' | *"
"*)
      echo "tool-image.sh: $dockerfile does not copy $TOOL from one image: ${named:-none}" >&2
      exit 1
      ;;
  esac
  if [ -n "$found" ] && [ "$named" != "$found" ]; then
    echo "tool-image.sh: $* do not copy $TOOL from one image: $found, $named" >&2
    exit 1
  fi
  found=$named
done
echo "$found"
