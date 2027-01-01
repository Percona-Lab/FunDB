#!/usr/bin/env bash
# Publish the version of this source: the tag v$VERSION, from which GitHub Actions makes the release
# with packages and the container image (.github/workflows/release.yml).
#
#   packaging/publish.sh             tells what it would do
#   packaging/publish.sh -publish    does it
#
# FoundationDB takes hours to compile, and GitHub's machines may be too small for it. So its
# programs are published once for each commit of FoundationDB and version of OpenSSL, as the release
# foundationdb-COMMIT-openssl-VERSION, from
# FDB_DIST, by default build/fdb/dist (scripts/build-foundationdb.sh). Needs gh with the right to publish.
set -euo pipefail
cd "$(dirname "$0")/.."
FDB_DIST=${FDB_DIST:-build/fdb/dist}
VERSION=$(sed -n 's/^const Version = "\(.*\)"$/\1/p' internal/release/release.go)
COMMIT=$(git rev-parse HEAD:third_party/foundationdb)
OPENSSL=$(sed -n 's/^OPENSSL=\([0-9.]*\).*/\1/p' scripts/build-foundationdb.sh)
RELEASE=foundationdb-${COMMIT:0:12}-openssl-$OPENSSL ARCH=$(go env GOARCH)
FILE=$RELEASE-linux-$ARCH.tar.gz
run() { if [ "${GO:-}" ]; then echo "+ $*"; "$@"; else echo "would run: $*"; fi; }
[ "${1:-}" != -publish ] || GO=1

[ -z "$(git status --porcelain)" ] || { echo "there are changes that are not committed" >&2; exit 1; }
git fetch -q origin main
[ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || { echo "this is not the main branch as it is on GitHub" >&2; exit 1; }
case $VERSION in
  "$(date -u +%-y.%-m)".*) ;;
  *) echo "$VERSION is not a version of this month, $(date -u +%-y.%-m); change Version in internal/release/release.go" >&2; exit 1 ;;
esac
grep -qxF "## $VERSION ($(date -u +%F))" docs/releases.md || { echo "docs/releases.md has no section \"## $VERSION ($(date -u +%F))\"" >&2; exit 1; }
if git ls-remote --exit-code origin "refs/tags/v$VERSION" > /dev/null; then
  echo "v$VERSION is published; raise Version in internal/release/release.go" >&2
  exit 1
fi
if ! gh release view "$RELEASE" --json assets -q '.assets[].name' 2> /dev/null | grep -qx "$FILE"; then
  "$FDB_DIST/bin/fdbserver" --version | grep -q "$COMMIT" || { echo "$FDB_DIST is not FoundationDB $COMMIT" >&2; exit 1; }
  tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
  # with the names of functions, for reports of crashes, but without the much larger rest
  cp -a "$FDB_DIST" "$tmp/dist"
  strip --strip-debug "$tmp"/dist/bin/{fdbserver,fdbcli,fdbbackup,fdbmonitor} "$tmp/dist/lib/libfdb_c.so"
  cp third_party/foundationdb/{LICENSE,ACKNOWLEDGEMENTS} "$tmp/dist/"
  cp -r packaging/licenses "$tmp/dist/licenses"
  tar -C "$tmp" --owner=0 --group=0 -czf "$tmp/$FILE" dist
  gh release view "$RELEASE" > /dev/null 2>&1 ||
    run gh release create "$RELEASE" --prerelease --target "$(git rev-parse HEAD)" --title "FoundationDB ${COMMIT:0:12} with OpenSSL $OPENSSL" \
      --notes "Programs of FoundationDB, compiled without changes from https://github.com/apple/foundationdb/commit/$COMMIT with OpenSSL $OPENSSL by scripts/build-foundationdb.sh. FunDB's releases are made with them; they are not a release of FunDB, nor of the FoundationDB project."
  run gh release upload "$RELEASE" "$tmp/$FILE"
fi
run git tag -a "v$VERSION" -m "FunDB $VERSION"
run git push origin "v$VERSION"
