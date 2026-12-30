#!/bin/bash
# matrix.sh LABEL   throughput with 1, 2 and 3 FunDB servers on the present FoundationDB cluster; CPU of machines during each run
L=$1; SEC=${SEC:-45}; N="router s2 s3 router2 $NODES"; R=/root/results/matrix.tsv
busy() { for h in $N; do ssh -n $h "awk '/^cpu /{t=0;for(i=2;i<=9;i++)t+=\$i; print \"$h\",t-\$5-\$6,t}' /proc/stat" & done; wait; }
for s in ${SERVERS:-1 2 3}; do for w in ${WHAT:-tpcc rw point}; do case $w in tpcc) t=$((64*s));; rw) t=$((64*s));; point) t=$((256*s));; esac
  (sleep 8; busy > /tmp/a; sleep $((SEC-14)); busy > /tmp/b) & o=$(bash load.sh $w $t $SEC m-$L-$w-$s $s); wait
  c=$(sort /tmp/a | join - <(sort /tmp/b) | awk '{printf "%s=%d%% ",$1,100*($4-$2)/($5-$3)}'); echo "$L	$o	$c" | tee -a $R; done; done
