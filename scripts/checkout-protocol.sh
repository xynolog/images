#!/usr/bin/env bash
# checkout-protocol.sh <SDK bundle> — check Protocol out at protocol/, at the commit the SDK bundle
# records it was built from. Images pins no Protocol of its own: the SDK upstream.lock.json names
# decides it. protocol/ is where the crates' include_str!, the Dockerfiles, the tests and the
# generator read it, and git ignores it.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
[[ $# -eq 1 ]] || { echo "Usage: $0 <SDK bundle directory>" >&2; exit 2; }
manifest="$1/artifacts.json"
[[ -f "$manifest" ]] || { echo "$manifest does not exist" >&2; exit 2; }
commit="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["protocol"]["commit"])' "$manifest")"
[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || { echo "$manifest names Protocol by $commit, not a full commit hash" >&2; exit 1; }

checkout="$ROOT/protocol"
if [[ ! -e "$checkout/.git" ]]; then
  [[ ! -e "$checkout" || -z "$(ls -A "$checkout")" ]] || {
    echo "$checkout holds files and is no git checkout; remove it, and Protocol is checked out there" >&2
    exit 1
  }
  git clone --quiet https://github.com/xynolog/protocol.git "$checkout"
fi
[[ -z "$(git -C "$checkout" status --porcelain --untracked-files=all)" ]] || {
  echo "$checkout has local changes; images builds with Protocol as committed" >&2
  exit 1
}
if [[ "$(git -C "$checkout" rev-parse HEAD)" != "$commit" ]]; then
  git -C "$checkout" fetch --quiet origin "$commit"
  git -C "$checkout" checkout --quiet --detach "$commit"
fi
echo "Protocol $commit at $checkout" >&2
