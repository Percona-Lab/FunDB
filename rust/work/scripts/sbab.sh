# sbab.sh OLD NEW: real sysbench, two Rust programs and Go in turns, 5 rounds, FoundationDB with ssd-redwood-1; CPU of the server per transaction
ulimit -n 200000; cd /root/eng; export LD_LIBRARY_PATH=/root/eng/release/fundb-27.1.1-linux-amd64/lib/fundb
D=$(mktemp -d -p /root); export FDB_CLUSTER_FILE=$D/c; echo "test:x$RANDOM@127.0.0.1:14560" > $FDB_CLUSTER_FILE; mkdir $D/d $D/l
taskset -c 6,7 /root/fdb/bin/fdbserver -p 127.0.0.1:14560 -C $FDB_CLUSTER_FILE -d $D/d -L $D/l > $D/s.log 2>&1 & F=$!
trap 'kill $F ${P[@]} 2>/dev/null; wait 2>/dev/null; rm -rf $D' EXIT
/root/fdb/bin/fdbcli --timeout 30 --exec "configure new single ssd-redwood-1" > /dev/null || exit 1
B=($1 $2 ./release/fundb-27.1.1-linux-amd64/bin/fundb); N=(old new go); P=()
for i in 0 1 2; do taskset -c 0-3 ${B[i]} -listen 127.0.0.1:$((14561+i)) -keyspace ${N[i]} -user lean -auth-plugin mysql_native_password -cluster-file $FDB_CLUSTER_FILE > $D/$i.log 2>&1 & P+=($!); done; sleep 3
cpu() { awk '{print ($14+$15)*10000}' /proc/$1/stat; }
sb() { taskset -c 4,5 sysbench --db-driver=mysql --mysql-host=127.0.0.1 --mysql-port=$1 --mysql-user=lean --mysql-db=sb --tables=4 --table-size=30000 --threads=16 "${@:2}" 2>&1; }
for i in 0 1 2; do mysql -h127.0.0.1 -P$((14561+i)) -ulean -e 'CREATE DATABASE sb' || tail -n 3 $D/$i.log; (sb $((14561+i)) oltp_read_write prepare | grep -iE "fatal|error" | head -3) & Q+=($!); done; wait "${Q[@]}"; sleep 10
for r in 1 2 3 4 5; do for w in "oltp_point_select" "oltp_read_write"; do for i in $( [ $((r%2)) = 1 ] && echo 0 1 2 || echo 2 1 0); do
 a=$(cpu ${P[i]}); o=$(sb $((14561+i)) $w --time=3 run); b=$(cpu ${P[i]}); echo "$o" | awk -v n="${N[i]} ${w#oltp_}" -v c=$((b-a)) '/transactions:/{print n, c/$2, $2/4} /FATAL/{print "FATAL", n}'; done; done; done > $D/res
python3 - $D/res <<'Y'
import sys,collections,statistics as s
d=collections.defaultdict(list)
for l in open(sys.argv[1]):
    f=l.split()
    if f[0]=='FATAL': print(l); continue
    d[f[1],f[0]].append((float(f[2]),float(f[3])))
for k in sorted(d): c=[x[0] for x in d[k]]; print(f"{k[0]:14}{k[1]:5} CPU {s.median(c):7.0f} us ({min(c):.0f}-{max(c):.0f})  {s.median(x[1] for x in d[k]):7.0f}/s")
Y
for i in 0 1 2; do echo "${N[i]} $(awk '/VmRSS/{print int($2/1024)}' /proc/${P[i]}/status) MB"; done
