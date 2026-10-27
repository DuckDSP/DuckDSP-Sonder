#!/usr/bin/env bash
# Check out a branch delivered as a git bundle on the validation Mac
# (it has no GitHub access).
#
#   scripts/mac-import-bundle.sh BUNDLE SHA256 BRANCH COMMIT
#
# Verifies the bundle's checksum and prerequisites, drops the local
# corpus bless left by the previous validation (the only change a
# validation makes), refuses any other local change, then checks out
# BRANCH from the bundle and verifies that HEAD is COMMIT.
set -euo pipefail

if [ $# -ne 4 ]; then
    echo "usage: $0 BUNDLE SHA256 BRANCH COMMIT" >&2
    exit 2
fi
bundle="$1" sha="$2" branch="$3" commit="$4"
cd "$(dirname "$0")/.."

got="$(shasum -a 256 "$bundle" | cut -d' ' -f1)"
if [ "$got" != "$sha" ]; then
    echo "checksum mismatch: $got" >&2
    exit 1
fi
git bundle verify "$bundle"

CORPUS="crates/mastering-tests/corpus/expected/corpus.json"
git checkout -- "$CORPUS"
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    echo "local changes, not touching them:" >&2
    git status --short --untracked-files=no >&2
    exit 1
fi

git fetch "$bundle" "$branch"
git checkout -B "$branch" FETCH_HEAD
head="$(git rev-parse HEAD)"
if [ "$head" != "$commit" ]; then
    echo "HEAD is $head, expected $commit" >&2
    exit 1
fi
echo "checked out $branch at $head"
