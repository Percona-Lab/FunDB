#!/bin/bash
# dash.sh: after gate.sh: the built server with load, Prometheus and Grafana on rustgate for DASH_SECONDS (default 400), to look at the dashboard through a tunnel
ssh -F ~/fundb-pg-ops/ssh_config rustgate "cat > /root/w/gate/dash-run.sh; . /root/env.sh; FDB_TEST_PORT=14789 DASH_SECONDS=${DASH_SECONDS:-400} /root/w/wc.sh bash /root/w/gate/dash-run.sh 2>&1 | grep -v 'database is'" <<'Y'
export LD_LIBRARY_PATH=/root/fundb/build/fdb/dist/lib
/root/w/gate-src/target/release/fundb -listen 127.0.0.1:14791 -metrics-listen 127.0.0.1:9306 -user lean -auth-plugin mysql_native_password -keyspace dash > /root/w/gate/dash.log 2>&1 & R=$!
trap 'kill $R $L; docker rm -f dash-prom dash-graf >/dev/null; wait 2>/dev/null' EXIT; sleep 3
cd /root/w/mon; sed 's/15s/5s/' prometheus.yml > p5.yml; cp alerts.yml /root/w/mon/a.yml
docker run -d --name dash-prom --network host -v $PWD:/etc/prometheus:ro prom/prometheus --config.file=/etc/prometheus/p5.yml --web.listen-address=127.0.0.1:9090 >/dev/null
docker run -d --name dash-graf --network host -e GF_SERVER_HTTP_ADDR=127.0.0.1 -e GF_AUTH_ANONYMOUS_ENABLED=true -e GF_AUTH_ANONYMOUS_ORG_ROLE=Viewer -v $PWD/grafana/provisioning:/etc/grafana/provisioning:ro -v $PWD/grafana/dashboards:/dashboards:ro grafana/grafana >/dev/null
M="mysql -h127.0.0.1 -P14791 -ulean"; $M -e "create database sbtest"
B="--mysql-host=127.0.0.1 --mysql-port=14791 --mysql-user=lean --tables=4 --table-size=20000 --threads=4"
sysbench oltp_read_write $B prepare | tail -1
sysbench oltp_read_write $B --time=$DASH_SECONDS --rate=150 --mysql-ignore-errors=all run > /root/w/gate/dash-sb.txt 2>&1 & L=$!
(for i in $(seq 40); do $M sbtest -e "begin; update sbtest1 set k=k+1 where id=1; select sleep(3); commit" ; $M sbtest -e "select pad, count(*) from sbtest2 group by pad order by 2 desc limit 3; selec; insert into sbtest1 (id) values (1)" -f; done >/dev/null 2>&1) &
(for i in $(seq 60); do $M sbtest -e "update sbtest1 set k=k+1 where id=1"; sleep 2; done >/dev/null 2>&1) &
echo ready; sleep $((DASH_SECONDS - 10))
Y
