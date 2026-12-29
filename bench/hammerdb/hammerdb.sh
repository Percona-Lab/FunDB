#!/usr/bin/env bash
# TPROC-C and TPROC-H of HammerDB 6 against FunDB or MySQL.
#
#   bench/hammerdb/hammerdb.sh build-c | build-h
#   bench/hammerdb/hammerdb.sh run-c VIRTUAL_USERS... | run-h
#
# HAMMERDB is where HammerDB is unpacked. It needs libmysqlclient.so.24, which can be in
# the directory CLIENT_LIB.
# Settings: HOST PORT USER_NAME PASSWORD WAREHOUSES RAMPUP MINUTES NOPROCS
set -euo pipefail
export HOST=${HOST:-127.0.0.1} PORT=${PORT:-3306} USER_NAME=${USER_NAME:-bench} PASSWORD=${PASSWORD:-bench}
export WAREHOUSES=${WAREHOUSES:-50} RAMPUP=${RAMPUP:-1} MINUTES=${MINUTES:-2} NOPROCS=${NOPROCS:-false} BUILDERS=${BUILDERS:-8}
export TMP=${TMP:-$(mktemp -d)} WHAT=${1:?} ; shift
export USERS="$*"
here=$(cd "$(dirname "$0")" && pwd)
sql() { MYSQL_PWD=$PASSWORD mysql --get-server-public-key -h"$HOST" -P"$PORT" -u"$USER_NAME" -N -e "$1"; }
# The first login over a connection without TLS needs the server's key, which
# HammerDB does not ask for. Later ones do not.
isfundb=$(sql "SELECT @@version LIKE '%FunDB%'")
# HammerDB's loads take longer than FoundationDB's limit of 5 seconds per transaction.
bulk() { [ "$isfundb" = 0 ] || sql "SET GLOBAL fundb_bulk_load = $1"; }
case $WHAT in build-*) bulk ON; trap 'bulk OFF' EXIT ;; esac
cd "${HAMMERDB:?}" && LD_LIBRARY_PATH=${CLIENT_LIB:-}${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH} ./hammerdbcli auto "$here/hammerdb.tcl"
