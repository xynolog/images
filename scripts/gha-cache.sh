#!/usr/bin/env bash
# gha-cache.sh <scope> — the buildx flags that keep a build's layers in
# GitHub's cache under <scope>, on one line, for a build on GitHub Actions.
# Every run reads the scope. Only a run on main writes it, as only a run on
# main saves the workflow's cargo and uv caches: a run reads its own ref's
# cache and main's, so a merge queue entry's copy is read by no other run, and
# a pull request's only by that pull request's later runs, while each takes a
# share of the repository's 10 GB.
set -euo pipefail

[[ $# -eq 1 ]] || { echo "Usage: $0 <scope>" >&2; exit 2; }

if [[ "$GITHUB_REF" == refs/heads/main ]]; then
  echo "--cache-from type=gha,scope=$1 --cache-to type=gha,scope=$1,mode=max"
else
  echo "--cache-from type=gha,scope=$1"
fi
