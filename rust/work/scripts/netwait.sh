#!/bin/bash
# netwait.sh NAME: waits until each.sh of net.sh part NAME ends, then counts results
S="ssh -F $HOME/fundb-pg-ops/ssh_config rustgate"; B=/root/w/net/$1
$S "while pgrep -f '[t]est/each.sh $B/fundb' >/dev/null; do sleep 5; done; cut -f1 $B/out/results.txt | awk '{print \$1}' | sort | uniq -c; tail -3 $B/console | cut -c1-200"
