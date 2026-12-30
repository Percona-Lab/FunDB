#!/bin/bash
# locks.sh LABEL    TPC-C with 64 threads per server in each lock mode with 1-3 servers; appends to results/locks.tsv
L=$1; P=$(cat .pw); A=(10.77.0.10 10.77.0.21 10.77.0.22); mkdir -p results
bash sql.sh stop; PEERS=1 bash sql.sh start 3; sleep 3
for m in ${MODES:-LOCAL OPTIMISTIC PESSIMISTIC}; do
  for a in ${A[@]}; do MYSQL_PWD=$P mysql -h$a -utpcc --get-server-public-key -e "set global fundb_lock_mode='$m'"; done
  for s in ${SERVERS:-1 2 3}; do for w in ${WHAT:-tpcc}; do
    o=$(bash load.sh $w $((${PER:-64}*s)) ${SEC:-45} $L-$m-$w-$s $s); echo "$L	$m	$o" | tee -a results/locks.tsv
  done; done
done
