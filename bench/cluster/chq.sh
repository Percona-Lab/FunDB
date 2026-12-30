#!/bin/bash
# chq.sh STEP...   the 22 CH-benCHmark and 12 cross-shard queries on 10 warehouses; steps: truth fundb oceanbase tidb vitess report
P=$(cat /root/.pw); R=/root/results/chq; D=/root/chqdump; mkdir -p $R $D; cd /root
T="warehouse district customer history new_order orders order_line stock"; X="item nation region supplier"
export MYSQL_PWD=$P; q() { python3 chq.py run "$@" >> $R/chain.log 2>&1; echo "$1 $(grep -c " correct " <(grep "^$1 " $R/chain.log)) correct"; }
for s in "$@"; do case $s in
truth) systemctl start mysql; mysql -e "drop database if exists chq; create database chq"
  bin/go-tpc tpcc prepare -d mysql -H 10.77.0.10 -P 3306 -U tpcc -p $P -D chq --warehouses 10 -T 10 --no-check > $R/load.log 2>&1
  bin/go-tpc ch prepare -d mysql -H 10.77.0.10 -P 3306 -U tpcc -p $P -D chq --warehouses 10 >> $R/load.log 2>&1
  mysqldump -h10.77.0.10 -utpcc --set-gtid-purged=OFF --no-tablespaces --no-data --compact chq $T $X > $D/schema.sql
  for t in $T $X; do mysqldump -h10.77.0.10 -utpcc --set-gtid-purged=OFF --no-tablespaces --single-transaction --compact --no-create-info --net-buffer-length=200000 chq $t > $D/$t.sql & done; wait
  i=0; for r in "1 AND 3" "4 AND 5" "6 AND 8" "9 AND 10"; do i=$((i+1)); for c in warehouse:w_id district:d_w_id customer:c_w_id history:h_w_id new_order:no_w_id orders:o_w_id order_line:ol_w_id stock:s_w_id; do
    mysqldump -h10.77.0.10 -utpcc --set-gtid-purged=OFF --no-tablespaces --single-transaction --compact --no-create-info --where "${c#*:} BETWEEN $r" chq ${c%:*} > $D/${c%:*}.$i.sql & done; wait; done
  for t in $T $X; do mysql chq -NBe "analyze table $t" > /dev/null; echo "$t $(mysql chq -NBe "select count(*) from $t")"; done > $R/rows.txt
  q truth 10.77.0.10:3306:chq --timeout 600; systemctl stop mysql ;;
fundb) bash sys.sh start fundb; M="mysql -h10.77.0.10 -P3306 -utpcc"; $M -e "drop database if exists chq; create database chq"; $M chq < $D/schema.sql
  for t in $T $X; do $M chq < $D/$t.sql & done; wait; for t in $T $X; do $M chq -e "analyze table $t" >/dev/null; done
  q fundb 10.77.0.10:3306:chq --timeout 300; bash sys.sh stop fundb ;;
tidb) bash sys.sh start tidb; M="mysql -h10.77.0.10 -P4000 -utpcc"; $M -e "drop database if exists chq; create database chq"; $M chq < $D/schema.sql
  for t in $T $X; do $M chq < $D/$t.sql & done; wait; for t in $T $X; do $M chq -e "analyze table $t" >/dev/null; done
  q tidb 10.77.0.10:4000:chq --timeout 300; bash sys.sh stop tidb ;;
oceanbase) bash sys.sh start oceanbase; M="mysql -h10.77.0.10 -P2883 -utpcc@bench"; $M -e "drop database if exists chq"; sed 's/ tpcc; USE tpcc/ chq; USE chq/; s/tpcc_group/chq_group/g; s/PARTITIONS 40/PARTITIONS 8/' ob_schema.sql | $M
  for t in nation region supplier; do sed -n "/CREATE TABLE \`$t\`/,/;/p" $D/schema.sql | sed "s/) ENGINE.*/) DUPLICATE_SCOPE='cluster';/" | $M chq; done
  for t in $T $X; do $M chq < $D/$t.sql & done; wait; for t in $T $X; do $M chq -e "analyze table $t" >/dev/null; done
  DBUSER=tpcc@bench q oceanbase 10.77.0.10:2883:chq --timeout 300; bash sys.sh stop oceanbase ;;
vitess) for n in n1 n2 n3 n4; do ssh -n $n systemctl restart mysql & done; wait; i=0
  for r in "1 3" "4 5" "6 8" "9 10"; do i=$((i+1)); set -- $r; (M="mysql -hn$i -utpcc"; $M -e "drop database if exists chq; create database chq"; $M chq < $D/schema.sql
    for c in warehouse:w_id district:d_w_id customer:c_w_id history:h_w_id new_order:no_w_id orders:o_w_id order_line:ol_w_id stock:s_w_id; do
      grep -h . $D/${c%:*}.$i.sql | $M chq; done; for t in $X; do $M chq < $D/$t.sql; done; for t in $T $X; do $M chq -e "analyze table $t" >/dev/null; done) & done; wait
  bash vt.sh start chq > $R/vt.log 2>&1; q vitess 10.77.0.10:15306:chq --timeout 300; q vitess-olap 10.77.0.10:15306:chq --timeout 300 --init "set workload='olap';"; bash sys.sh stop vitess ;;
report) python3 chq.py report | tee $R/report.txt ;;
esac; done
