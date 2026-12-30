#!/bin/bash
# vt.sh start KS | stop | status     -- Vitess 24: etcd + vtctld + vtgate on router, one unmanaged vttablet per data node
#   KS tpcc (shards by w_id ranges 1-50/51-100/101-150/151-200) | sbtest (id ranges of 1.25M)
set -u
V=/opt/vtx/usr/bin; TOPO="--topo-implementation etcd2 --topo-global-server-address 10.77.0.10:2379 --topo-global-root /vitess/global"
NODES=(n1 n2 n3 n4); L=/var/log/vitess; mkdir -p $L
P=$(cat /root/.pw)
shards() { case $1 in
  tpcc)   echo -0000000000000033 0000000000000033-0000000000000065 0000000000000065-0000000000000097 0000000000000097- ;;
  chq)    echo -0000000000000004 0000000000000004-0000000000000006 0000000000000006-0000000000000009 0000000000000009- ;;   # 10 warehouses
  sbtest) echo -00000000001312d1 00000000001312d1-00000000002625a1 00000000002625a1-0000000000393871 0000000000393871- ;;
esac; }
case $1 in
start)
  KS=$2; S=($(shards $KS))
  pgrep -x etcd >/dev/null || { nohup etcd --data-dir /var/tmp/etcd --listen-client-urls http://10.77.0.10:2379 --advertise-client-urls http://10.77.0.10:2379 > $L/etcd.out 2>&1 & sleep 3; }
  chown -R vitess $L
  echo "{\"tpcc\":[{\"Password\":\"$P\"}]}" > /etc/vitess-auth.json; chown vitess /etc/vitess-auth.json
  pgrep -x vtctld >/dev/null || { nohup runuser -u vitess -- $V/vtctld $TOPO --port 15000 --grpc-port 15999 --service-map grpc-vtctl,grpc-vtctld > $L/vtctld.out 2>&1 & sleep 5; }
  timeout 30 $V/vtctldclient --server 10.77.0.10:15999 AddCellInfo --root /vitess/zone1 --server-address 10.77.0.10:2379 zone1 2>/dev/null
  for i in 0 1 2 3; do h=${NODES[$i]}; uid=$(( (i+1)*100 ))
    ssh -n $h "mkdir -p $L; chown vitess $L; echo '{\"vt\":[\"$P\"]}' > /etc/vitess-db.json; chown vitess /etc/vitess-db.json
      mysql -e \"CREATE USER IF NOT EXISTS vt@localhost IDENTIFIED BY '$P'; GRANT ALL ON *.* TO vt@localhost WITH GRANT OPTION; CREATE USER IF NOT EXISTS vt@'127.0.0.1' IDENTIFIED BY '$P'; GRANT ALL ON *.* TO vt@'127.0.0.1' WITH GRANT OPTION\"
      nohup runuser -u vitess -- $V/vttablet $TOPO --tablet-path zone1-$(printf %010d $uid) --tablet-hostname $h --port 15100 --grpc-port 16100 \
        --service-map grpc-queryservice,grpc-tabletmanager,grpc-updatestream --unmanaged \
        --db-host 127.0.0.1 --db-port 3306 --db-credentials-file /etc/vitess-db.json \
        --db-app-user vt --db-dba-user vt --db-allprivs-user vt --db-filtered-user vt --db-repl-user vt --db-appdebug-user vt --db-erepl-user vt --db-clone-user vt \
        --init-keyspace $KS --init-shard ${S[$i]} --init-tablet-type replica --init-db-name-override $KS \
        --queryserver-config-pool-size 64 --queryserver-config-transaction-cap 300 --queryserver-config-stream-pool-size 64 \
        --queryserver-config-txpool-timeout 10s ${VT_TABLET_EXTRA:-} > $L/vttablet.out 2>&1 &"
  done
  sleep 15
  for i in 0 1 2 3; do timeout 30 $V/vtctldclient --server 10.77.0.10:15999 TabletExternallyReparented zone1-$(printf %010d $(( (i+1)*100 ))); done
  timeout 60 $V/vtctldclient --server 10.77.0.10:15999 ApplyVSchema --vschema-file /root/vschema-$KS.json $KS > /dev/null && echo vschema applied
  pgrep -x vtgate >/dev/null || nohup runuser -u vitess -- $V/vtgate $TOPO --cell zone1 --cells-to-watch zone1 --tablet-types-to-wait PRIMARY --port 15001 --grpc-port 15991 \
      --mysql-server-port 15306 --mysql-auth-server-impl static --mysql-auth-server-static-file /etc/vitess-auth.json \
      --service-map grpc-vtgateservice ${VT_GATE_EXTRA:-} > $L/vtgate.out 2>&1 &
  sleep 10; timeout 30 $V/vtctldclient --server 10.77.0.10:15999 GetTablets ;;
stop)
  pkill -x vtgate; for h in "${NODES[@]}"; do ssh -n $h "pkill -x vttablet; while pgrep -x vttablet >/dev/null; do sleep 1; done"; done
  pkill -x vtctld; while pgrep -x 'vtctld|vtgate' >/dev/null; do sleep 1; done
  # forget the tablets so the next start can use a different keyspace
  ETCDCTL_API=3 etcdctl --endpoints 10.77.0.10:2379 del --prefix /vitess/ > /dev/null; pkill -x etcd ;;
status)
  timeout 30 $V/vtctldclient --server 10.77.0.10:15999 GetTablets ;;
esac
