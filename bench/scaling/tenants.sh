#!/bin/bash
# tenants.sh    a quiet tenant beside a noisy one: alone, together, with a limit, in processes of their own; then 100 idle tenants
cd /root; P=$(cat .pw); R=results/tenants; mkdir -p $R; SEC=${SEC:-30}
CLI="/root/fdb/bin/fdbcli -C /root/fdb.cluster --timeout 20 --exec"
op() { MYSQL_PWD=$P mysql -h10.77.0.10 -P3306 -uop --get-server-public-key -N -e "$1"; }
serve() { # HOST ARGS
  h=$1; shift; ssh -n $h "ulimit -n 100000; LD_LIBRARY_PATH=/root/fdb/lib FUNDB_PASSWORD=$P nohup /root/bin/fundb -user op -keyspace ops -listen 0.0.0.0:3306 -cluster-file /root/fdb.cluster -fdb-client-threads 7 -fdb-client-library /root/fdb/lib/libfdb_c.so $* > /root/fundb.log 2>&1 < /dev/null &"; }
stop() { bash sql.sh stop; }
sb() { # HOST PORT THREADS TEST ACTION
  ssh -n router2 "ulimit -n 100000; sysbench $4 --db-driver=mysql --mysql-host=$1 --mysql-port=$2 --mysql-user=t --mysql-password=$P --mysql-db=sb --tables=2 --table-size=200000 --threads=$3 --time=$SEC --rand-type=uniform --mysql-ignore-errors=1213,1020,1205 $5" 2>&1; }
line() { awk -v n="$1" '/queries:/&&/per sec/{q=$3} /avg:/{a=$2} /95th/{p=$3} END{gsub(/\(/,"",q);printf "%s qps %s avg %s p95 %s\t",n,q,a,p}' $2; }
login() { MYSQL_PWD=$P mysql -h$1 -P$2 -ut --get-server-public-key -e "${3:-select 1}" > /dev/null; }
pair() { # LABEL HOST-OF-NOISY
  login 10.77.0.10 3310; login $2 3311
  sb 10.77.0.10 3310 16 oltp_read_write run > $R/$1.quiet & q=$!
  [ "$3" ] && sb $2 3311 256 oltp_read_write run > $R/$1.noisy; wait $q
  printf "$1\t"; line quiet $R/$1.quiet; [ "$3" ] && line noisy $R/$1.noisy; echo; }
stop; serve router -tenants all; sleep 5
if [ -z "$(op 'show tenants')" ]; then
  op "create tenant quiet admin 't' identified by '$P' port 3310; create tenant noisy admin 't' identified by '$P' port 3311"; sleep 3
  for p in 3310 3311; do login 10.77.0.10 $p "create database sb"; sb 10.77.0.10 $p 2 oltp_read_write prepare | tail -1 & done; wait
fi
sleep 5; pair alone 10.77.0.10; pair together 10.77.0.10 y
op "select tenant_name, request_units, statements, bytes_written from information_schema.fundb_tenant_usage"
op "alter tenant noisy max_request_units 10000"; sleep 7; pair limited 10.77.0.10 y
op "alter tenant noisy max_request_units 0"; stop; serve router -tenants quiet; serve s2 -tenants noisy; sleep 6; pair separate 10.77.0.21 y
# idle tenants
stop; serve router -tenants all; sleep 10
cost() { ssh -n router 'p=$(pgrep -x fundb); a=$(awk "{print \$14+\$15}" /proc/$p/stat); sleep 20; b=$(awk "{print \$14+\$15}" /proc/$p/stat); echo "cpu $(( (b-a)*100/2000 ))% of a core, $(awk "/VmRSS/{print int(\$2/1024)}" /proc/$p/status) MB"'; $CLI status | grep -A5 "^Workload" | grep "Transactions started\|Read rate"; }
echo "2 idle tenants:" $(cost)
for i in $(seq 100); do echo "create tenant idle$i admin 't' identified by '$P';"; done > /tmp/mk; op "$(cat /tmp/mk)"; sleep 20
echo "102 idle tenants:" $(cost)
for i in $(seq 100); do echo "drop tenant idle$i;"; done > /tmp/mk; op "$(cat /tmp/mk)"; sleep 35; op "select count(*) from information_schema.fundb_tenants"
stop; echo TENANTS FINISHED
