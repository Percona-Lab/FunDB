#!/bin/bash
# ddl.sh    CREATE INDEX and a rewriting ALTER TABLE on 1 million rows while sysbench reads and writes all tables; throughput every 5 s
cd /root; P=$(cat .pw); R=results/ddl; mkdir -p $R; H=10.77.0.10,10.77.0.21,10.77.0.22
q() { MYSQL_PWD=$P mysql -h10.77.0.10 -utpcc --get-server-public-key sb -N -e "$1"; }
q "alter table sbtest1 drop key later" 2>/dev/null; q "alter table sbtest1 modify k int not null default 0" 2>/dev/null
ssh -n router2 "ulimit -n 100000; sysbench oltp_read_write --db-driver=mysql --mysql-host=$H --mysql-user=tpcc --mysql-password=$P --mysql-db=sb --tables=8 --table-size=1000000 --threads=${TH:-96} --time=${SEC:-150} --report-interval=5 --rand-type=uniform --mysql-ignore-errors=1213,1020,1205 run" > $R/load 2>&1 &
sleep 20; t0=$SECONDS
step() { a=$SECONDS; q "$1" && echo "$1: $((SECONDS-a)) s, from second $((20+a-t0)) on"; }
step "create index later on sbtest1 (c(20))"; sleep 15; step "alter table sbtest1 modify k varchar(20) not null default 0"; wait
awk '/^\[ [0-9]+s/{t=$2;split($0,a,"qps: ");split(a[2],b," ");split($0,l,"95%): ");split(l[2],c," ");printf "%s %d (%s ms)  ",t,b[1],c[1]} /ignored errors/{print "\nignored errors",$3}' $R/load; echo
