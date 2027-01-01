#!/usr/bin/env bash
# Build everything that installs FunDB without a compiler, from the current source:
#
#   packaging/build.sh [packages] [image]        both by default
#
# Result in OUT, by default build/packages: fundb and fundb-foundationdb as .deb and .rpm, a .tar.gz with all of it,
# SHA256SUMS, and the container image fundb:VERSION in Docker, for the architecture of this machine.
# It publishes nothing.
#
# FoundationDB is not compiled here. Its programs come from FDB_DIST, by default build/fdb/dist, where
# scripts/build-foundationdb.sh puts them. Needs Go, binutils and, for the image, Docker.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD FDB_DIST=$(realpath "${FDB_DIST:-build/fdb/dist}") OUT=${OUT:-$ROOT/build/packages} IMAGE=${IMAGE:-fundb}
NFPM=github.com/goreleaser/nfpm/v2/cmd/nfpm@v2.49.2
MOST_GLIBC=2.34 # of Debian 12, Ubuntu 22.04, RHEL 9 and later
[ $# -gt 0 ] || set -- packages image

export VERSION ARCH FDB_VERSION FDB_COMMIT STAGE=$OUT/stage
VERSION=$(sed -n 's/^const Version = "\(.*\)"$/\1/p' internal/release/release.go)
ARCH=$(go env GOARCH)
said=$(LD_LIBRARY_PATH=$FDB_DIST/lib "$FDB_DIST/bin/fdbserver" --version)
FDB_VERSION=$(sed -n 's/^FoundationDB .*(v\(.*\))$/\1/p' <<< "$said")
FDB_COMMIT=$(sed -n 's/^source version //p' <<< "$said")
[ -n "$VERSION" ] && [ -n "$FDB_VERSION" ] && [ -n "$FDB_COMMIT" ] || { echo "cannot find the versions" >&2; exit 1; }
if wanted=$(git rev-parse HEAD:third_party/foundationdb 2> /dev/null) && [ "$wanted" != "$FDB_COMMIT" ]; then
  echo "$FDB_DIST is FoundationDB $FDB_COMMIT, but this source needs $wanted" >&2
  exit 1
fi

OPENSSL=$(sed -n 's/^OPENSSL=\([0-9.]*\).*/\1/p' scripts/build-foundationdb.sh)
grep -aq "OpenSSL $OPENSSL " "$FDB_DIST/bin/fdbserver" || { echo "$FDB_DIST is not built with OpenSSL $OPENSSL; run make fdb" >&2; exit 1; }

rm -rf "$STAGE" "$OUT"/fundb[-_]* "$OUT/SHA256SUMS"
mkdir -p "$STAGE"/{bin,sbin,lib/fundb,doc/licenses,doc-foundationdb/licenses}
for program in fdbserver fdbmonitor; do strip -o "$STAGE/sbin/$program" "$FDB_DIST/bin/$program"; done
for program in fdbcli fdbbackup; do strip -o "$STAGE/bin/$program" "$FDB_DIST/bin/$program"; done
for link in fdbrestore backup_agent fdbdr dr_agent; do ln -s fdbbackup "$STAGE/bin/$link"; done
strip -o "$STAGE/lib/fundb/libfdb_c.so" "$FDB_DIST/lib/libfdb_c.so"

# The library is found next to the program, wherever both are.
CGO_ENABLED=1 CGO_CFLAGS=-I$FDB_DIST/include CGO_LDFLAGS="-L$FDB_DIST/lib -lfdb_c -Wl,-rpath,\$ORIGIN/../lib/fundb" \
  go build -buildvcs=false -trimpath -ldflags '-s -w' -o "$STAGE/bin/fundb" ./cmd/fundb
for program in fundb-setup fundb-mcp; do
  CGO_ENABLED=0 go build -buildvcs=false -trimpath -ldflags '-s -w' -o "$STAGE/bin/$program" "./cmd/$program"
done
for file in "$STAGE"/{sbin/*,bin/*,lib/fundb/*}; do
  needs=$(objdump -T "$file" 2> /dev/null | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1) || true
  if [ -n "$needs" ] && [ "$(printf '%s\n' "GLIBC_$MOST_GLIBC" "$needs" | sort -V | tail -1)" != "GLIBC_$MOST_GLIBC" ]; then
    echo "$file needs $needs, more than the $MOST_GLIBC that the packages promise; build on an older system" >&2
    exit 1
  fi
done

# Licenses: ours, those of FoundationDB and of what is linked into its programs, and those of our Go modules.
cp LICENSE "$STAGE/doc/"
cp third_party/foundationdb/LICENSE third_party/foundationdb/ACKNOWLEDGEMENTS "$STAGE/doc-foundationdb/"
cp packaging/licenses/* "$STAGE/doc-foundationdb/licenses/"
mkdir "$STAGE/doc/licenses/foundationdb" # libfdb_c is in the package fundb
cp -r "$STAGE/doc-foundationdb/"{LICENSE,ACKNOWLEDGEMENTS,licenses} "$STAGE/doc/licenses/foundationdb/"
cp "$(go env GOROOT)/LICENSE" "$STAGE/doc/licenses/go.txt"
cp internal/js/wasm/LICENSE.quickjs "$STAGE/doc/licenses/quickjs.txt"
cp internal/geo/srs/NOTICE "$STAGE/doc/licenses/srs.txt"
CGO_CFLAGS=-I$FDB_DIST/include go list -deps -f '{{with .Module}}{{if not .Main}}{{.Path}} {{.Dir}}{{end}}{{end}}' ./cmd/... | sort -u |
  while read -r module dir; do
    [ "$module" != github.com/apple/foundationdb/bindings/go ] || continue # has that of FoundationDB, see above
    found=
    for file in "$dir"/{LICENSE,LICENCE,COPYING,NOTICE,License,license}*; do
      [ -f "$file" ] || continue
      found=1
      install -Dm644 "$file" "$STAGE/doc/licenses/$module/$(basename "$file")"
    done
    [ -n "$found" ] || { echo "no license for $module" >&2; exit 1; }
  done
chmod -R u+w,a+rX "$STAGE"

for what; do
  case $what in
  packages)
    for package in fundb foundationdb; do
      for format in deb rpm; do go run "$NFPM" package -f "packaging/nfpm-$package.yaml" -p $format -t "$OUT/"; done
    done
    name=fundb-$VERSION-linux-$ARCH
    mkdir -p "$OUT/$name/share/doc" "$OUT/$name/systemd"
    cp -a "$STAGE"/{bin,sbin,lib} "$OUT/$name/"
    cp -a "$STAGE/doc" "$OUT/$name/share/doc/fundb"
    cp -a "$STAGE/doc-foundationdb" "$OUT/$name/share/doc/fundb-foundationdb"
    cp packaging/systemd/* packaging/container/compose.yaml "$OUT/$name/systemd/"
    mv "$OUT/$name/systemd/compose.yaml" "$OUT/$name/share/doc/fundb/"
    tar -C "$OUT" --owner=0 --group=0 -czf "$OUT/$name.tar.gz" "$name"
    rm -rf "${OUT:?}/$name"
    (cd "$OUT" && sha256sum ./*.deb ./*.rpm ./*.tar.gz | sed 's|\./||' > SHA256SUMS)
    ;;
  image)
    cp packaging/container/entrypoint.sh "$STAGE/entrypoint.sh"
    chmod 755 "$STAGE/entrypoint.sh"
    docker build -q -f packaging/container/Dockerfile -t "$IMAGE:$VERSION" \
      --label org.opencontainers.image.source=https://github.com/Percona-Lab/FunDB \
      --label org.opencontainers.image.version="$VERSION" --label org.opencontainers.image.licenses=Apache-2.0 "$STAGE"
    ;;
  *) echo "unknown: $what" >&2; exit 2 ;;
  esac
done
rm -rf "$STAGE"
ls -lh "$OUT"
