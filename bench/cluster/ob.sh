#!/bin/bash
# ob.sh new|start|stop    OceanBase on n1..n4, OBProxy on router; run on router
P=$(cat /root/.pw); sql() { mysql -h10.77.0.11 -P2881 -uroot@${T:-sys} -p$P -c "$@" 2>&1 | grep -v "Using a password"; }
case $1 in
new) obd env set IO_DEFAULT_CONFIRM 1; obd cluster deploy cmp -c /root/ob.yaml -f && obd cluster start cmp
  # one tenant with everything that is left on the four servers; hash partitions of the same warehouse stay together
  obd cluster tenant create cmp -n bench --unit-num 4 --optimize express_oltp --primary-zone RANDOM ;;
start) obd cluster start cmp
  for i in $(seq 90); do mysql -h10.77.0.10 -P2883 -utpcc@bench -p$P tpcc -e "select count(*) from district" 2>/dev/null && break; sleep 2; done ;;
stop) obd cluster stop cmp ;;
sql) shift; sql "$@" ;;
esac
