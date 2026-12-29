#!/usr/bin/env bash
# Get what the TPC-DS queries need:
#
#   bench/tpcds.sh DIR [SCALE]         (default scale: 0.01, about 10 MB)
#
# DuckDB, if it is not in PATH or in DUCKDB, is downloaded to generate the data.
# The queries are those of Apache Doris (Apache License 2.0), which are close to
# MySQL's SQL. Then: bin/queries -suite ds -dir DIR -load ...
set -euo pipefail
DIR=$(realpath -m "${1:?directory}") SCALE=${2:-0.01}
mkdir -p "$DIR/queries" "$DIR/data" "$DIR/tool"
DUCKDB=${DUCKDB:-$(command -v duckdb || true)}
if [ -z "$DUCKDB" ]; then
  DUCKDB=$DIR/tool/duckdb
  [ -x "$DUCKDB" ] || curl -fsSL "https://github.com/duckdb/duckdb/releases/download/${DUCKDB_VERSION:-v2.0.1}/duckdb-cli-linux-amd64.tar.gz" | tar -xz -C "$DIR/tool" duckdb
fi
"$DUCKDB" -c "INSTALL tpcds; LOAD tpcds; CALL dsdgen(sf = $SCALE); EXPORT DATABASE '$DIR/data' (FORMAT csv, HEADER true);" > /dev/null
if [ ! -e "$DIR/queries/query1.sql" ]; then
  rm -rf "$DIR/doris"
  git clone -q --depth 1 --filter=blob:none --sparse https://github.com/apache/doris "$DIR/doris"
  git -C "$DIR/doris" sparse-checkout set tools/tpcds-tools/queries/sf1
  cp "$DIR"/doris/tools/tpcds-tools/queries/sf1/query*.sql "$DIR/queries/"
fi
mv "$DIR"/data/* "$DIR/"
rmdir "$DIR/data"
