#!/bin/bash
# bg.sh NAME "CMD": runs CMD on rustb1 in the background, output in /root/w/ddl-NAME.log, which ends in DONE
ssh -F ~/fundb-pg-ops/ssh_config rustb1 "cat > /root/w/ddl-$1.sh; setsid nohup bash -c '. /root/env.sh; export CARGO_TARGET_DIR=/root/w/ddl-target; cd /root/w/ddl/rust; bash /root/w/ddl-$1.sh; echo DONE' > /root/w/ddl-$1.log 2>&1 &" <<< "$2"
