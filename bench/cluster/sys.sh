#!/bin/bash
# sys.sh start|stop single|vitess|tidb|fundb|oceanbase     only one system runs at a time; run on router
M() { for n in $2; do ssh -n $n "systemctl $1 mysql" & done; wait; }
FUNDB_ARGS=${FUNDB_ARGS:--fdb-client-threads 7 -fdb-client-library /root/fdb/lib/libfdb_c.so}
case $1:$2 in
start:single) ssh -n n1 'printf "[mysqld]\ndatadir=/var/lib/mysql-single\n" > /etc/mysql/mysql.conf.d/zzy-single.cnf'; M restart n1 ;;
start:single16) systemctl restart mysql ;;
start:vitess) M restart "n1 n2 n3 n4"; bash /root/vt.sh start tpcc > /root/results/vt.log 2>&1 ;;
start:tidb) /root/.tiup/bin/tiup cluster start cmp > /root/results/tidb.log 2>&1; sleep 10 ;;
start:fundb) bash /root/fdb.sh start > /root/results/fdb.log 2>&1
  export LD_LIBRARY_PATH=/root/fdb/lib FUNDB_PASSWORD=$(cat /root/.pw); ulimit -n 100000
  for i in $(seq 0 $((${SERVERS:-1}-1))); do nohup /root/bin/fundb -user tpcc -listen 0.0.0.0:$((3306+i)) -cluster-file /root/fdb.cluster $FUNDB_ARGS > /root/results/fundb$i.log 2>&1 < /dev/null & done; sleep 4 ;;
start:oceanbase) bash /root/ob.sh start > /root/results/ob.log 2>&1 ;;
stop:oceanbase) bash /root/ob.sh stop > /root/results/ob.log 2>&1 ;;
stop:single) M stop n1; ssh -n n1 rm /etc/mysql/mysql.conf.d/zzy-single.cnf ;;
stop:single16) systemctl stop mysql ;;
stop:vitess) bash /root/vt.sh stop > /dev/null 2>&1; M stop "n1 n2 n3 n4" ;;
stop:tidb) /root/.tiup/bin/tiup cluster stop cmp --yes > /root/results/tidb.log 2>&1 ;;
stop:fundb) pkill -x fundb; while pgrep -x fundb >/dev/null; do sleep 0.2; done; bash /root/fdb.sh stop ;;
esac
[ "$TWO" ] && case $1:$2 in   # a second router on router2
start:vitess) cmd=$(tr '\0' ' ' < /proc/$(pgrep -x vtgate | head -1)/cmdline); ssh -n router2 "mkdir -p /var/log/vitess; chown vitess /var/log/vitess; ls /etc/vitess-auth.json >/dev/null 2>&1" || scp -q /etc/vitess-auth.json router2:/etc/; ssh -n router2 "chown vitess /etc/vitess-auth.json; nohup runuser -u vitess -- $cmd > /var/log/vitess/vtgate.out 2>&1 < /dev/null &"; sleep 10 ;;
stop:vitess) ssh -n router2 pkill -x vtgate ;;
start:tidb) rsync -a /tidb-deploy/tidb-4000/bin/tidb-server router2:/root/bin/; ssh -n router2 "ulimit -n 1000000; nohup /root/bin/tidb-server --store tikv --path 10.77.0.10:2379 --host 0.0.0.0 --advertise-address 10.77.0.20 -P 4000 -L warn > /root/results/tidb2.log 2>&1 < /dev/null &"; sleep 15 ;;
start:fundb) rsync -a /root/bin/fundb router2:/root/bin/; scp -q /root/fdb.cluster router2:/root/; ssh -n router2 "ulimit -n 100000; LD_LIBRARY_PATH=/root/fdb/lib FUNDB_PASSWORD=$(cat /root/.pw) nohup /root/bin/fundb -user tpcc -listen 0.0.0.0:3306 -cluster-file /root/fdb.cluster $FUNDB_ARGS > /root/results/fundb-r2.log 2>&1 < /dev/null &"; sleep 5 ;;
esac
[ "$TWO" ] && [ $1 = stop ] && ssh -n router2 'pkill -x tidb-server; pkill -x fundb; pkill -x vtgate'
true
