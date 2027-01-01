#!/bin/bash
# w.sh NAME: waits (at most 115 s) for a background job, shows the end of its log
for i in $(seq 23); do o=$(ssh -F ~/fundb-pg-ops/ssh_config rustb1 "tail -${2:-25} /root/w/ddl-$1.log"); [[ "$o" == *DONE ]] && break; sleep 4; done; echo "$o"
