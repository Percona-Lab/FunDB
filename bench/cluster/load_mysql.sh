# load_mysql.sh: 200 warehouses, split over the 4 shards (db tpcc) and complete on n1 (db single)
P=$(cat /root/.pw); T="/root/bin/go-tpc tpcc prepare -d mysql -P 3306 -U tpcc -p $P --warehouses 200 -T 16 --no-check"
s=$SECONDS
for i in 0 1 2 3; do n=n$((i+1)); [ $i = 0 ] && unset GOTPC_SKIP_ITEM || export GOTPC_SKIP_ITEM=1
  (GOTPC_WH_LO=$((i*50+1)) GOTPC_WH_HI=$((i*50+50)) $T -H $n -D tpcc > /root/results/load-shard-$n.log 2>&1; echo shard $n rc=$? $((SECONDS-s))s) & done; wait
unset GOTPC_SKIP_ITEM
mysqldump -hn1 -utpcc -p$P --set-gtid-purged=OFF --no-tablespaces tpcc item 2>/dev/null > /tmp/item.sql
for n in n2 n3 n4; do mysql -h$n -utpcc -p$P tpcc < /tmp/item.sql 2>/dev/null; done
s=$SECONDS; mysql -hn1 -utpcc -p$P -e "create database if not exists single" 2>/dev/null
$T -H n1 -D single > /root/results/load-single.log 2>&1; echo single rc=$? $((SECONDS-s))s
for x in n1:tpcc n2:tpcc n3:tpcc n4:tpcc n1:single; do D=${x#*:}
 mysql -h${x%:*} -utpcc -p$P -NBe "analyze table $D.warehouse,$D.district,$D.customer,$D.history,$D.new_order,$D.orders,$D.order_line,$D.stock,$D.item" >/dev/null 2>&1
 mysql -h${x%:*} -utpcc -p$P -NBe "select '$x',round(sum(data_length+index_length)/1e9,2) from information_schema.tables where table_schema='$D'" 2>/dev/null; done
for n in n1 n2 n3 n4; do mysql -h$n -utpcc -p$P -e "purge binary logs before now()" 2>/dev/null; done
echo loaded
