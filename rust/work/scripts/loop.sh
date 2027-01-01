# on rustgate: loop.sh BINARY LANES TIMES PORT [VAR=x...]: runs a test many times, each with its own FoundationDB
. /root/env.sh; B=$1 L=$2 N=$3 P=$4; shift 4; for v; do export "$v"; done; D=/root/w/loop-$P; mkdir -p $D; rm -f $D/*; cd ${IN:-/root/w/st-src/crates/fdb}
one() { for k in $(seq $N); do FDB_TEST_PORT=$((P+$1*10)) /root/w/wc.sh $B > $D/$1.$k 2>&1 && rm $D/$1.$k || echo "failed: $D/$1.$k"; done; }
for l in $(seq $L); do one $l & done; wait; echo "$((L*N)) runs, $(ls $D | wc -l) failed"
