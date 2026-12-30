#!/bin/bash
# limits.sh    a noisy tenant with a limit of 3000 request units per second beside a quiet one; and the quiet one alone, on the present cluster
cd /root; source <(sed -n '/^P=/p' load.sh | cut -d';' -f1); R=results/limits; mkdir -p $R
source <(sed -n '/^op()/,/^pair()/p' tenants.sh | sed '$d')
stop() { bash sql.sh stop; }
stop; serve router -tenants all; sleep 6
SEC=30; login 10.77.0.10 3310; login 10.77.0.10 3311
sb 10.77.0.10 3310 16 oltp_read_write run > $R/alone; line "alone: quiet" $R/alone; echo
op "alter tenant noisy request_units 0"; sleep 2
sb 10.77.0.10 3310 16 oltp_read_write run > $R/q0 & sb 10.77.0.10 3311 256 oltp_read_write run > $R/n0; wait; line "no limit: quiet" $R/q0; line noisy $R/n0; echo
op "alter tenant noisy request_units 3000"; sleep 7
u() { op "select sum(request_units) from information_schema.fundb_tenant_usage where tenant_name='noisy'"; }
SEC=60; sb 10.77.0.10 3311 256 oltp_read_write "--report-interval=10 run" > $R/n1 & sleep 20; a=$(u); t=$(date +%s%N); SEC=30; sb 10.77.0.10 3310 16 oltp_read_write run > $R/q1; b=$(u); e=$(date +%s%N); wait
line "limit 3000: quiet" $R/q1; line noisy $R/n1; echo "noisy used $(( (b-a)*1000000000/(e-t) )) units/s"; grep "^\[" $R/n1 | cut -c1-90
op "alter tenant noisy request_units 0"; stop; echo LIMITS FINISHED
