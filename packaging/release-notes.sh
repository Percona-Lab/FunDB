#!/usr/bin/env bash
# Print the notes of a release from docs/releases.md, with links that work outside of the repository.
#
#   packaging/release-notes.sh VERSION
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION=${1:?version} BASE=https://github.com/Percona-Lab/FunDB/blob/v$1
notes=$(awk -v head="## $VERSION (" 'index($0, "## ") == 1 { on = index($0, head) == 1; next } on' docs/releases.md)
[ -n "$notes" ] || { echo "docs/releases.md has no notes for $VERSION" >&2; exit 1; }
sed -E "s#\]\(\.\./([^)]*)\)#](@/\1)#g; s#\]\(([a-z_-]+\.md[^)]*)\)#](@/docs/\1)#g; s#\]\(\#([^)]*)\)#](@/docs/releases.md\#\1)#g; s#\]\(@/#]($BASE/#g" <<< "$notes"
