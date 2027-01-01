#!/usr/bin/env bash
# Build the pinned, unmodified FoundationDB source (third_party/foundationdb)
# with FoundationDB's official build image. The source is mounted read-only.
# That image has OpenSSL 1.1.1, which gets no public security fixes any more, so
# a current OpenSSL with long-term support takes its place for the build.
# The image's gRPC is compiled for the old one and left out: it is a control
# interface that only addresses ending in :grpc turn on, and FunDB does not use it.
#
# Result: build/fdb/dist/{bin,lib,include}
#   JOBS=8 scripts/build-foundationdb.sh     limit parallelism (about 2 GB RAM per job)
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
SRC=$ROOT/third_party/foundationdb
OUT=$ROOT/build/fdb
IMAGE=${FDB_BUILD_IMAGE:-foundationdb/build:rockylinux9-20261120210123-c79f7cf1aa}
JOBS=${JOBS:-$(nproc)}
OPENSSL=3.5.10 # supported until April 2030; its license is in packaging/licenses
OPENSSL_SHA256=809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03

[ -f "$SRC/CMakeLists.txt" ] || git -C "$ROOT" submodule update --init --depth 1
if [ -n "$(git -C "$SRC" status --porcelain)" ]; then
  echo "third_party/foundationdb has local changes; FunDB must build on unmodified FoundationDB" >&2
  exit 1
fi
mkdir -p "$OUT"
SSL=$OUT/openssl-$OPENSSL
if [ ! -f "$SSL.tar.gz" ]; then
  curl -fL --retry 3 -o "$SSL.tmp" "https://github.com/openssl/openssl/releases/download/openssl-$OPENSSL/openssl-$OPENSSL.tar.gz"
  mv "$SSL.tmp" "$SSL.tar.gz"
fi
echo "$OPENSSL_SHA256  $SSL.tar.gz" | sha256sum -c --quiet
docker run --rm -v "$ROOT:$ROOT" -v "$SRC:$SRC:ro" -w "$OUT" "$IMAGE" bash -c "
  set -euo pipefail
  git config --global --add safe.directory '*'
  export CC=clang CXX=clang++
  if [ ! -d '$SSL' ]; then
    mkdir /tmp/openssl && cd /tmp/openssl
    tar --strip-components 1 -xzf '$SSL.tar.gz'
    ./config --prefix=/usr/local --libdir=lib64 --openssldir=/usr/local/ssl no-shared no-module no-tests no-docs > /dev/null
    make -s -j $JOBS build_libs > /dev/null
    make -s install_dev DESTDIR='$SSL.new' > /dev/null
    mv '$SSL.new' '$SSL'
    cd '$OUT'
  fi
  # Where the image has its own, so that no file is compiled for the one and linked with the other. Its
  # programs, such as git, keep the shared libraries that they need.
  rm -rf /usr/local/include/openssl /usr/local/lib64/lib{ssl,crypto}.{a,so} /usr/local/lib64/pkgconfig/{openssl,libssl,libcrypto}.pc
  cp -r '$SSL/usr/local/.' /usr/local/
  cmake -G Ninja -DCMAKE_BUILD_TYPE=Release -DUSE_LD=LLD -DUSE_LIBCXX=1 \
    -DBUILD_JAVA_BINDING=OFF -DBUILD_RUBY_BINDING=OFF \
    -DBUILD_SWIFT_BINDING=OFF -DBUILD_GO_BINDING=OFF -DBUILD_DOCUMENTATION=OFF \
    -DWITH_GRPC=OFF -DFORCE_ALL_COMPONENTS=OFF '$SRC'
  ninja -j $JOBS fdbserver fdbcli fdb_c fdbbackup fdbmonitor
"
rm -rf "$OUT/dist"; mkdir -p "$OUT/dist/bin" "$OUT/dist/lib" "$OUT/dist/include/foundationdb"
cp "$OUT/bin/fdbserver" "$OUT/bin/fdbcli" "$OUT/bin/fdbbackup" "$OUT/bin/fdbmonitor" "$OUT/dist/bin/"
for tool in fdbrestore backup_agent fdbdr dr_agent; do ln -s fdbbackup "$OUT/dist/bin/$tool"; done # it looks at its name
cp "$OUT/lib/libfdb_c.so" "$OUT/dist/lib/"
cp "$SRC"/bindings/c/foundationdb/*.h "$OUT/dist/include/foundationdb/"
find "$OUT/bindings/c/foundationdb" -maxdepth 1 -name '*.h' -exec cp {} "$OUT/dist/include/foundationdb/" \;
"$OUT/dist/bin/fdbserver" --version
for file in "$OUT"/dist/bin/{fdbserver,fdbcli,fdbbackup} "$OUT/dist/lib/libfdb_c.so"; do
  grep -aq "OpenSSL $OPENSSL " "$file" && ! grep -aq "OpenSSL 1\." "$file" || { echo "$file does not have OpenSSL $OPENSSL alone" >&2; exit 1; }
done
