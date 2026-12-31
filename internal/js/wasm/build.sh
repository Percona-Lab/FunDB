#!/bin/bash
# Builds js.wasm from QuickJS and shim.c with the WASI SDK in a container.
#   build.sh [DIR]    DIR keeps the source of QuickJS
#
# quickjs.patch makes scripts end soon after they are interrupted: methods of arrays look
# whether they are to stop while they go through missing elements, which can be 2^53, calls
# of built-in functions and calculations with a BigInt count as more than one step, and a
# BigInt has at most 65,536 bits, as the time for some calculations grows with the square.
# It also notes that there was no memory, for which there may be no exception.
set -e
version=0.19.0
sum=99e20b45dc75293abad3a795957de1a5302e16bdbc707c93550aaf20c9891baf
here=$(cd "$(dirname "$0")" && pwd)
dir=${1:-$(mktemp -d)}
mkdir -p "$dir"
if [ ! -f "$dir/quickjs.c" ]; then
    curl -sSfL -o "$dir/quickjs.tar.gz" "https://github.com/quickjs-ng/quickjs/archive/refs/tags/v$version.tar.gz"
    echo "$sum  $dir/quickjs.tar.gz" | sha256sum -c --quiet
    tar xzf "$dir/quickjs.tar.gz" -C "$dir" --strip-components=1
    patch -s -p1 -d "$dir" <"$here/quickjs.patch"
fi
docker run --rm --network none -v "$dir":/q:ro -v "$here/..":/w -w /w/wasm ghcr.io/webassembly/wasi-sdk@sha256:0a1e96c278f235f8c93ec53da49d3267c44dcea4125c956e438e56fbaf19304b \
    /opt/wasi-sdk/bin/clang --target=wasm32-wasip1 -mexec-model=reactor ${OPT:--O3} -DNDEBUG -D_GNU_SOURCE \
    -D_WASI_EMULATED_PROCESS_CLOCKS -D_WASI_EMULATED_SIGNAL -funsigned-char -w $FLAGS \
    -I/q shim.c /q/quickjs.c /q/libregexp.c /q/libunicode.c /q/dtoa.c \
    -lwasi-emulated-process-clocks -lwasi-emulated-signal \
    -Wl,--strip-all -Wl,--stack-first -Wl,-z,stack-size=1048576 -Wl,--gc-sections \
    -o "${OUT:-../js.wasm}"
ls -l "$here/${OUT:-../js.wasm}"
