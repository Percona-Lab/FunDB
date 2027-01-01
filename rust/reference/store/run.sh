#!/bin/sh
# Runs the programs in this directory with the Go code of package internal/store, of which
# they see everything. Start it in the root of the repository.
#
#   OUT=dir rust/reference/store/run.sh TestWriteTables
#   OUT=dir N=factor rust/reference/store/run.sh TestWriteVectors
#   rust/reference/store/run.sh TestBenchTransactions -v     with a cluster
set -e
root=$(pwd)
overlay=$(mktemp)
{
  echo '{"Replace": {'
  sep=''
  for f in rust/reference/collate/*.go rust/reference/store/*.go; do
    [ -e "$f" ] || continue
    echo "$sep\"$root/internal/store/reference_$(echo "$f" | tr '/' '_' | sed 's/^rust_reference_//')\": \"$root/$f\""
    sep=','
  done
  echo '}}'
} > "$overlay"
test=$1
shift
go test -tags reference -overlay "$overlay" -count 1 -timeout 2h -run "^$test\$" "$@" ./internal/store
rm "$overlay"
