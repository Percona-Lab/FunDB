#!/bin/bash
# What a container of this image does:
#
#   single [options of fundb]        FoundationDB and FunDB, with all data in /var/lib/foundationdb (default)
#   foundationdb [of fundb-setup]    processes of FoundationDB only, for a cluster
#   fundb [options of fundb]         FunDB only
#   any other program, such as fdbcli or bash
set -uo pipefail
data=/var/lib/foundationdb conf=$data/foundationdb.conf
export FDB_CLUSTER_FILE=${FDB_CLUSTER_FILE:-$data/fdb.cluster}

foundationdb() { # options of fundb-setup
  mkdir -p "$data/data" "$data/log" || { echo "$data has to belong to user 10001" >&2; exit 1; }
  # Fits the configuration to the memory and the cores that the container has now, and makes a cluster file.
  local force=-force
  [ -z "${KEEP_CONFIGURATION:-}" ] || force=
  # shellcheck disable=SC2086
  fundb-setup write $force -user '' -conf "$conf" -cluster-file "$FDB_CLUSTER_FILE" -data "$data/data" -log "$data/log" "$@" ||
    { [ -e "$conf" ] && [ -e "$FDB_CLUSTER_FILE" ]; } || exit 1
}
monitor=(fdbmonitor --conffile "$conf" --lockfile /run/fundb/fdbmonitor.pid)

case "${1:-single}" in
single)
  shift
  foundationdb
  "${monitor[@]}" & fdb=$! sql=
  trap 'stopping=1; if [ -n "$sql" ]; then kill $sql 2> /dev/null; else kill $fdb 2> /dev/null; fi' TERM INT
  fundb-setup create -cluster-file "$FDB_CLUSTER_FILE" -data "$data/data" || exit 1
  if [ -z "${stopping:-}" ]; then
    # shellcheck disable=SC2086
    fundb -listen 0.0.0.0:3306 -socket /run/fundb/fundb.sock ${FUNDB_OPTIONS:-} "$@" & sql=$!
    # If one of them ends, the container ends, and is started again if its restart policy says so.
    wait -n $sql $fdb; code=$?
    # fundb has first to finish what it does.
    kill $sql 2> /dev/null; wait $sql
  fi
  kill $fdb 2> /dev/null; wait $fdb
  [ -n "${stopping:-}" ] && exit 0
  exit "${code:-1}"
  ;;
foundationdb)
  shift
  foundationdb "$@"
  exec "${monitor[@]}"
  ;;
fundb)
  shift
  # shellcheck disable=SC2086
  exec fundb -listen 0.0.0.0:3306 -socket /run/fundb/fundb.sock ${FUNDB_OPTIONS:-} "$@"
  ;;
healthy)
  # FoundationDB answers, and FunDB has got as far as to listen. If it ends, so does the container.
  fdbcli --timeout 5 --exec 'status minimal' | grep -q 'is available' && [ -S /run/fundb/fundb.sock ]
  ;;
*)
  exec "$@"
  ;;
esac
