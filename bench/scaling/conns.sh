#!/bin/bash
# conns.sh LABEL [N...]    one FunDB server with N connections from s2 and s3 that each read a row every 5 s: memory, CPU, latency; and what sysbench
# with 64 threads from router2 reaches beside them
cd /root; P=$(cat .pw); L=$1; shift; R=results/conns-$L; mkdir -p $R; H=10.77.0.10
cpu() { awk '{print $14+$15}' /proc/$(pgrep -x fundb)/stat; }
rss() { awk '/VmRSS/{print int($2/1024)}' /proc/$(pgrep -x fundb)/status; }
sb() { ssh -n router2 "sysbench $1 --db-driver=mysql --mysql-host=$H --mysql-user=tpcc --mysql-password=$P --mysql-db=sb --tables=8 --table-size=1000000 --threads=64 --time=15 --rand-type=uniform --mysql-ignore-errors=1213,1020,1205 run" > $R/$2 2>&1
  awk -v n="$1" '/queries:/&&/per sec/{q=$3} /95th/{p=$3} END{gsub(/\(/,"",q);printf "  %s: %s QPS, p95 %s ms\n",n,q,p}' $R/$2; }
bash sql.sh stop; PEERS= bash sql.sh start 1 $ARGS; sleep 2
for n in ${@:-0 10000 20000 50000 100000}; do
  echo "== $n connections"
  if [ $n -gt 0 ]; then for h in s2 s3; do scp -q /root/connections $h:/root/ 2>/dev/null; ssh -n $h "ulimit -n 200000; /root/connections -dsn 'tpcc:$P@tcp($H:3306)/sb' -n $((n/2)) -every ${EVERY:-5s} -for 80s" > $R/$n-$h 2>&1 & done
    until [ $(cat $R/$n-s2 $R/$n-s3 | grep -c "connections open") = 2 ] || ! pgrep -f "connections -dsn" >/dev/null; do sleep 0.5; done; sleep 12; fi
  a=$(cpu); sleep 10; b=$(cpu); echo "  $(rss) MB, $(((b-a)/10))% of a core"; grep -h "open" $R/$n-s? 2>/dev/null | sed 's/^/  /' | sort | uniq | head -6
  sb oltp_point_select $n-point; sb oltp_read_write $n-rw; echo "  $(rss) MB after that"
  [ $n -gt 0 ] && { wait; tail -qn 2 $R/$n-s? | sed 's/^/  end: /'; }
done; tail -3 fundb.log; bash sql.sh stop; echo CONNS FINISHED
