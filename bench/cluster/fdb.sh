#!/bin/bash
# fdb.sh new|start|stop|status    FoundationDB on n1..n4, one copy of the data; run on router
#   STORAGE LOGS STATELESS: processes per node;  CACHE: page cache per storage process
STORAGE=${STORAGE:-2} LOGS=${LOGS:-1} STATELESS=${STATELESS:-1} CACHE=${CACHE:-3GiB}
CF=/root/fdb.cluster; echo "cmp:cmp@10.77.0.11:4500,10.77.0.12:4500,10.77.0.13:4500" > $CF.seed
cli() { /root/fdb/bin/fdbcli -C $CF --timeout ${T:-60} --exec "$1"; }
stop() { for n in n1 n2 n3 n4; do ssh -n $n 'pkill -x fdbserver; while pgrep -x fdbserver >/dev/null; do sleep 0.2; done' & done; wait; }
start() {
  [ -s $CF ] || cp $CF.seed $CF
  for i in 1 2 3 4; do scp -q $CF n$i:/root/fdb.cluster; ssh n$i "bash -s" <<S &
ulimit -n 1000000; p=4500; mkdir -p /data/fdb/logs
run() { mkdir -p /data/fdb/\$p; setsid nohup /root/fdb/bin/fdbserver -p 10.77.0.1$i:\$p -C /root/fdb.cluster -d /data/fdb/\$p -L /data/fdb/logs --class \$1 --locality-machineid n$i --locality-zoneid n$i --memory \$2 --cache-memory \$3 >> /data/fdb/logs/out 2>&1 < /dev/null & p=\$((p+1)); }
for x in \$(seq $LOGS); do run log 3GiB 512MiB; done
for x in \$(seq $STATELESS); do run stateless 2GiB 512MiB; done
p=4503
for x in \$(seq $STORAGE); do run storage 6GiB $CACHE; done
S
  done; wait; sleep 3; }
case $1 in
new) stop; rm -f $CF; for n in n1 n2 n3 n4; do ssh -n $n 'rm -rf /data/fdb; mkdir -p /data/fdb'; done; start
     cli "configure new single ${ENGINE:-ssd-redwood-1} logs=$((LOGS*4)) ${CONF:-}"; sleep 3; cli status ;;
start) start; for i in $(seq 60); do T=5 cli "status json" | python3 -c 'import json,sys
c=json.load(sys.stdin)["cluster"]
l=[r["data_lag"]["seconds"] for p in c["processes"].values() for r in p["roles"] if r["role"]=="storage"]
sys.exit(not l or max(l)>2)' 2>/dev/null && break; sleep 2; done; cli "status minimal" ;;
stop) stop ;;
status) cli "status ${2:-}" ;;
esac
