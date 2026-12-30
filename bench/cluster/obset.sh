#!/bin/bash
# obset.sh   settings that OceanBase's own deployer applies for TPC-C (obdeploy/optimize/*/tpcc.yaml), and statistics
P=$(cat /root/.pw); S="mysql -h10.77.0.11 -P2881 -uroot@sys -p$P"; T="mysql -h10.77.0.11 -P2881 -uroot@bench"
$S -e "alter system set enable_sql_audit=false; alter system set enable_perf_event=false; alter system set syslog_level='ERROR'; alter system set enable_record_trace_log=false"
mysql -h10.77.0.10 -P2883 -uroot@proxysys -p$P -e "alter proxyconfig set proxy_mem_limited='4G'; alter proxyconfig set enable_compression_protocol=false"
$S -e "alter system set open_cursors=5000 tenant=bench"   # 50 statements per session do not suffice for go-tpc
$T -e "set global ob_query_timeout=36000000000; set global ob_trx_timeout=36000000000"
$T tpcc -e "call dbms_stats.gather_schema_stats('tpcc', degree=>8)" ; $T -e "alter system major freeze"
sleep 5; for i in $(seq 60); do [ "$($S -NBe "select count(*) from oceanbase.CDB_OB_MAJOR_COMPACTION where status<>'IDLE'" 2>/dev/null)" = 0 ] && break; sleep 5; done; $S -e "select tenant_id,status,last_finish_time from oceanbase.CDB_OB_MAJOR_COMPACTION"
