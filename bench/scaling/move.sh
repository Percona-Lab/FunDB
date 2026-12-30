#!/bin/bash
# move.sh LABEL add|drain NODES...    adds data nodes to the cluster, or empties and stops them, while TPC-C runs; prints the phases
L=$1 A=$2; shift 2; R=/root/results/$L; mkdir -p $R; rm -f $R/*; P=$(cat .pw); CLI="/root/fdb/bin/fdbcli -C /root/fdb.cluster --timeout 1800 --exec"
mark() { echo "$(date +%s) $*" | tee -a $R/marks; }
python3 watch.py $R/watch 5 & WP=$!
ssh -n router2 "ulimit -n 100000; /root/bin/go-tpc tpcc run -d mysql -H 10.77.0.10,10.77.0.21,10.77.0.22 -P 3306 -D tpcc -U tpcc -p $P --warehouses ${WH:-100} -T ${TH:-96} --ignore-error --time 40m --interval 5s | while read -r l; do echo \"\$(date +%s) \$l\"; done" > $R/load 2>&1 & G=$!
sleep 15; mark before; sleep ${QUIET:-60}
idle() { q=0; while [ $q -lt 4 ]; do sleep 5; set -- $(tail -1 $R/watch); [ "$3" -lt 100 -a "$4" = 0 ] && q=$((q+1)) || q=0; done; }
if [ $A = add ]; then mark moving; bash fdb.sh start "$@"; sleep 20; idle; mark moved
  if [ "$LOGSNOW" ]; then $CLI "configure logs=$LOGSNOW"; mark logs; fi
else ips=$(for n in "$@"; do echo -n "10.77.0.1${n#n} "; done); mark moving; $CLI "exclude $ips" > $R/exclude 2>&1; mark excluded; tail -2 $R/exclude; bash fdb.sh stop "$@"; mark stopped
fi
sleep ${QUIET:-60}; mark end; ssh -n router2 'pkill -INT -x go-tpc'; sleep 3; ssh -n router2 'pkill -x go-tpc'; kill $WP; wait 2>/dev/null; python3 phases.py $R | tee $R/phases
