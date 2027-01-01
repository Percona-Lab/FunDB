# sbprof.sh OLD NEW: CPU profiles during read-write, from: real sysbench, two Rust programs and Go in turns, 5 rounds, FoundationDB with ssd-redwood-1; CPU of the server per transaction
ulimit -n 200000; cd /root/eng; export LD_LIBRARY_PATH=/root/eng/release/fundb-27.1.1-linux-amd64/lib/fundb
D=$(mktemp -d -p /root); export FDB_CLUSTER_FILE=$D/c; echo "test:x$RANDOM@127.0.0.1:14560" > $FDB_CLUSTER_FILE; mkdir $D/d $D/l
taskset -c 6,7 /root/fdb/bin/fdbserver -p 127.0.0.1:14560 -C $FDB_CLUSTER_FILE -d $D/d -L $D/l > $D/s.log 2>&1 & F=$!
trap 'kill $F ${P[@]} 2>/dev/null; wait 2>/dev/null; rm -rf $D' EXIT
/root/fdb/bin/fdbcli --timeout 30 --exec "configure new single ssd-redwood-1" > /dev/null || exit 1
B=($1 $2 ./release/fundb-27.1.1-linux-amd64/bin/fundb); N=(old new go); P=()
for i in 0 1; do taskset -c 0-3 ${B[i]} -listen 127.0.0.1:$((14561+i)) -keyspace ${N[i]} -user lean -auth-plugin mysql_native_password -cluster-file $FDB_CLUSTER_FILE > $D/$i.log 2>&1 & P+=($!); done; sleep 3
cpu() { awk '{print ($14+$15)*10000}' /proc/$1/stat; }
sb() { taskset -c 4,5 sysbench --db-driver=mysql --mysql-host=127.0.0.1 --mysql-port=$1 --mysql-user=lean --mysql-db=sb --tables=4 --table-size=30000 --threads=16 "${@:2}" 2>&1; }
for i in 0 1; do mysql -h127.0.0.1 -P$((14561+i)) -ulean -e 'CREATE DATABASE sb' || tail -n 3 $D/$i.log; (sb $((14561+i)) oltp_read_write prepare | grep -iE "fatal|error" | head -3) & Q+=($!); done; wait "${Q[@]}"; sleep 10
for r in 1 2; do for i in 0 1; do sb $((14561+i)) oltp_read_write --time=12 run > $D/sb$r$i & sleep 1.5; perf record -q -F 1999 -g -p ${P[i]} -o $D/p$r$i -- sleep 9 2>/dev/null; wait $!; done; done
for i in 0 1; do for r in 1 2; do T=$(awk '/transactions:/{print $2/12*9}' $D/sb$r$i); perf report -i $D/p$r$i --no-children -g none --percent-limit 0 -F sample,dso,symbol --stdio 2>/dev/null | grep -vE "^#|^$" | awk -v t=$T -v n=${N[i]} '{c=$1; $1=""; print n"\t"c/1999*1e6/t"\t"$0}'; done; done > /root/eng/prof.tsv; wc -l /root/eng/prof.tsv
