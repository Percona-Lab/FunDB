#!/usr/bin/env bash
# Build the pinned, unmodified FoundationDB source (third_party/foundationdb)
# with FoundationDB's official build image. The source is mounted read-only.
#
# Result: build/fdb/dist/{bin,lib,include}
#   JOBS=8 scripts/build-foundationdb.sh     limit parallelism (about 2 GB RAM per job)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
SRC=$ROOT/third_party/foundationdb
OUT=$ROOT/build/fdb
IMAGE=${FDB_BUILD_IMAGE:-foundationdb/build:rockylinux9-20261120210123-c79f7cf1aa}
JOBS=${JOBS:-$(nproc)}

[ -f "$SRC/CMakeLists.txt" ] || git -C "$ROOT" submodule update --init --depth 1
if [ -n "$(git -C "$SRC" status --porcelain)" ]; then
  echo "third_party/foundationdb has local changes; FunDB must build on unmodified FoundationDB" >&2
  exit 1
fi
mkdir -p "$OUT"
docker run --rm -v "$ROOT:$ROOT" -v "$SRC:$SRC:ro" -w "$OUT" "$IMAGE" bash -c "
  set -euo pipefail
  git config --global --add safe.directory '*'
  export CC=clang CXX=clang++
  cmake -G Ninja -DCMAKE_BUILD_TYPE=Release -DUSE_LD=LLD -DUSE_LIBCXX=1 \
    -DBUILD_JAVA_BINDING=OFF -DBUILD_RUBY_BINDING=OFF \
    -DBUILD_SWIFT_BINDING=OFF -DBUILD_GO_BINDING=OFF -DBUILD_DOCUMENTATION=OFF \
    -DFORCE_ALL_COMPONENTS=OFF '$SRC'
  ninja -j $JOBS fdbserver fdbcli fdb_c fdbbackup fdbmonitor
"
rm -rf "$OUT/dist"; mkdir -p "$OUT/dist/bin" "$OUT/dist/lib" "$OUT/dist/include/foundationdb"
cp "$OUT/bin/fdbserver" "$OUT/bin/fdbcli" "$OUT/bin/fdbbackup" "$OUT/bin/fdbmonitor" "$OUT/dist/bin/"
for tool in fdbrestore backup_agent fdbdr dr_agent; do ln -s fdbbackup "$OUT/dist/bin/$tool"; done # it looks at its name
cp "$OUT/lib/libfdb_c.so" "$OUT/dist/lib/"
cp "$SRC"/bindings/c/foundationdb/*.h "$OUT/dist/include/foundationdb/"
find "$OUT/bindings/c/foundationdb" -maxdepth 1 -name '*.h' -exec cp {} "$OUT/dist/include/foundationdb/" \;
"$OUT/dist/bin/fdbserver" --version
