#!/bin/bash
# fdb.sh new|start|stop NODES | cli COMMAND | conf    FoundationDB on data nodes; run on router
#   LOGS STATELESS STORAGE: processes per node; CACHE: page cache per storage process; KNOBS: e.g. "--knob_read_sampling_enabled=true"
STORAGE=${STORAGE:-2} LOGS=${LOGS:-1} STATELESS=${STATELESS:-1} CACHE=${CACHE:-3GiB}; CF=/root/fdb.cluster
cli() { /root/fdb/bin/fdbcli -C $CF --timeout ${T:-60} --exec "$1"; }
stop() { for n in "$@"; do ssh -n $n 'pkill -x fdbserver; while pgrep -x fdbserver >/dev/null; do sleep 0.2; done' & done; wait; }
start() { for n in "$@"; do i=${n#n}; scp -q $CF $n:/root/fdb.cluster; ssh $n "bash -s" <<S &
ulimit -n 1000000; mkdir -p /data/fdb/logs
run() { mkdir -p /data/fdb/\$1; setsid nohup /root/fdb/bin/fdbserver -p 10.77.0.1$i:\$1 -C /root/fdb.cluster -d /data/fdb/\$1 -L /data/fdb/logs --class \$2 --locality-machineid n$i --locality-zoneid n$i --memory \$3 --cache-memory \$4 $KNOBS >> /data/fdb/logs/out 2>&1 < /dev/null & }
for x in \$(seq $LOGS); do run \$((4499+x)) log 3GiB 512MiB; done
for x in \$(seq $STATELESS); do run \$((4509+x)) stateless 2GiB 512MiB; done
for x in \$(seq $STORAGE); do run \$((4519+x)) storage 6GiB $CACHE; done
S
done; wait; sleep 3; }
c=$1; shift; case $c in
new) stop n1 n2 n3 n4 n5 n6; for n in n1 n2 n3 n4 n5 n6; do ssh -n $n 'rm -rf /data/fdb'; done
  echo "grow:grow@10.77.0.11:4500,10.77.0.12:4500,10.77.0.13:4500" > $CF; start "$@"
  cli "configure new ${MODE:-double} ssd-redwood-1 logs=$(($#*LOGS)) ${CONF:-}"; sleep 3; cli "status minimal" ;;
start) start "$@" ;; stop) stop "$@" ;; cli) cli "$*" ;;
esac
