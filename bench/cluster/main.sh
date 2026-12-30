#!/bin/bash
# main.sh SYSTEM...   the measured runs
log() { echo "$(date -u +%FT%TZ) $*" >> /root/results/main.log; }
for s in "$@"; do
  case $s in single) p=3306 h=n1 d=single;; single16) p=3306 h=10.77.0.10 d=single;; vitess) p=15306 h=${HOSTS:-10.77.0.10} d=tpcc;; tidb) p=4000 h=${HOSTS:-10.77.0.10} d=tpcc;; fundb) p=3306 h=${HOSTS:-10.77.0.10} d=tpcc;; oceanbase) p=2883 h=10.77.0.10 d=tpcc;; esac
  export DBUSER=tpcc; [ $s = oceanbase ] && DBUSER=tpcc@bench
  L=${TAG:-m1}-$s; R=/root/results/$L; mkdir -p $R; export OUT=/root/results/runs.tsv
  log "$s start"; bash /root/sys.sh start $s
  python3 /root/check.py snapshot $R/before.json ${h%%,*} $p $d > $R/before.txt 2>&1; log "$s before: $(tail -1 $R/before.txt)"
  ssh -n router2 /root/bin/go-tpc tpcc run -d mysql -H $h -P $p -D $d -U $DBUSER -p $(cat /root/.pw) --warehouses 200 -T 64 --ignore-error --time ${WARM:-600}s --interval 10s > $R/warmup.txt 2>&1
  for x in ${RUNS:-64:1200 16:300 256:600}; do log "$s $(bash /root/bench.sh $L $p $d ${x%:*} ${x#*:} $h)"; done
  python3 /root/check.py snapshot $R/after.json ${h%%,*} $p $d > $R/after.txt 2>&1; log "$s after: $(tail -1 $R/after.txt)"
  python3 /root/check.py compare $R/before.json $R/after.json > $R/check.txt 2>&1; log "$s check: $(tail -1 $R/check.txt)"
  for n in n1 n2 n3 n4; do echo "$n $(ssh -n $n 'du -sm /var/lib/mysql /data/fdb /tidb-data 2>/dev/null | tr "\n" " "')"; done > $R/disk.txt
  bash /root/sys.sh stop $s; log "$s done"
done
