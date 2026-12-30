#!/bin/bash
# load.sh SYSTEM THREADS SECONDS OUT [SERVERS]    tpcc | rw | ro | point from router2 against N FunDB servers; prints one summary line
P=$(cat /root/.pw); N=${5:-3}; A=(10.77.0.10 10.77.0.21 10.77.0.22); H=$(IFS=,; echo "${A[*]:0:$N}"); W=${WH:-100}; O=/root/results/$4; mkdir -p $(dirname $O)
case $1 in
tpcc) ssh -n router2 "ulimit -n 100000; /root/bin/go-tpc tpcc run -d mysql -H $H -P 3306 -D tpcc -U tpcc -p $P --warehouses $W -T $2 --ignore-error --time $3s --interval 5s" > $O 2>&1
  python3 - $O $1 $2 $N <<'P'
import re,sys
s=open(sys.argv[1]).read(); f=lambda k:sum(int(x) for x in re.findall(r'\[Summary\] '+k+r' - Takes\(s\): [\d.]+, Count: (\d+)',s))
ok,er=f('[A-Z_]+?(?<!_ERR)'),f('[A-Z_]+_ERR'); n=re.search(r'\[Summary\] NEW_ORDER - .*?Avg\(ms\): ([\d.]+).*?95th\(ms\): ([\d.]+), 99th\(ms\): ([\d.]+)',s); t=re.search(r'tpmC: ([\d.]+)',s)
print(*sys.argv[2:],'servers tpmC',t and t[1],'avg/p95/p99 ms',n and n.groups(),'failed %.2f%%'%(100*er/max(1,ok+er)),sep='\t')
P
;;
*) declare -A T=([rw]=oltp_read_write [ro]=oltp_read_only [point]=oltp_point_select [write]=oltp_write_only)
  ssh -n router2 "ulimit -n 100000; sysbench ${T[$1]} --db-driver=mysql --mysql-host=$H --mysql-user=tpcc --mysql-password=$P --mysql-db=sb --tables=8 --table-size=1000000 --threads=$2 --time=$3 --report-interval=5 --rand-type=uniform --mysql-ignore-errors=1213,1020,1205 run" > $O 2>&1
  printf "$1\t$2\t$N\tservers "; awk '/transactions:/{t=$3} /queries:/&&/per sec/{q=$3} /ignored errors/{e=$3} /avg:/{a=$2} /95th/{p=$3} END{gsub(/\(/,"",t);gsub(/\(/,"",q);print "tps",t,"qps",q,"avg",a,"p95",p,"conflicts",e}' $O ;;
esac
