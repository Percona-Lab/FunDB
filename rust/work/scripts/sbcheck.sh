# real sysbench, own check: Rust first, FoundationDB with ssd-redwood-1, 2 rounds
ulimit -n 200000; cd /root/eng; export LD_LIBRARY_PATH=/root/eng/release/fundb-27.1.1-linux-amd64/lib/fundb
D=$(mktemp -d -p /root); export FDB_CLUSTER_FILE=$D/c; echo "test:x$RANDOM@127.0.0.1:14560" > $FDB_CLUSTER_FILE; mkdir $D/d $D/l
taskset -c 6,7 /root/fdb/bin/fdbserver -p 127.0.0.1:14560 -C $FDB_CLUSTER_FILE -d $D/d -L $D/l > $D/s.log 2>&1 & F=$!
trap 'kill $F $R $G 2>/dev/null; wait 2>/dev/null; rm -rf $D' EXIT
/root/fdb/bin/fdbcli --timeout 30 --exec "configure new single ssd-redwood-1" > /dev/null || exit 1
A="-user lean -auth-plugin mysql_native_password -cluster-file $FDB_CLUSTER_FILE"
taskset -c 0-3 ./fundb -listen 127.0.0.1:14561 -keyspace rust $A > $D/r.log 2>&1 & R=$!
taskset -c 0-3 ./release/fundb-27.1.1-linux-amd64/bin/fundb -listen 127.0.0.1:14562 -keyspace go $A > $D/g.log 2>&1 & G=$!
sleep 3
cpu() { awk '{print ($14+$15)*10000}' /proc/$1/stat; }   # microseconds
rss() { awk '/VmRSS/{printf "%d", $2/1024}' /proc/$1/status; }
sb() { taskset -c 4,5 sysbench --db-driver=mysql --mysql-host=127.0.0.1 --mysql-port=$1 --mysql-user=lean --mysql-db=sb --tables=4 --table-size=50000 --threads=16 "${@:2}" 2>&1; }
for p in 14561 14562; do mysql -h127.0.0.1 -P$p -ulean -e 'CREATE DATABASE sb' || tail -n 3 $D/*.log; sb $p oltp_read_write prepare | grep -iE "fatal|error" | head -3; done
t() { # name port pid args
 a=$(cpu $3); o=$(sb $2 "${@:4}" --time=8 run); b=$(cpu $3)
 echo "$o" | awk -v n="$1" -v c=$((b-a)) -v m=$(rss $3) '/transactions:/{x=$2} /95th/{l=$3} /FATAL/{print} END{if(x)printf "%-26s %8.0f/s %8.0f us CPU  95%% %6.2f ms  %d MB\n", n, x/8, c/x, l, m}'; }
for r in 1 2; do for w in "oltp_point_select" "oltp_point_select --db-ps-mode=disable" "oltp_read_write" ; do
 t "Rust ${w/oltp_/}" 14561 $R $w; t "Go   ${w/oltp_/}" 14562 $G $w; done; done
for p in 14561 14562; do mysql -h127.0.0.1 -P$p -ulean sb -e 'SELECT COUNT(*), SUM(k) > 0 FROM sbtest1'; done
