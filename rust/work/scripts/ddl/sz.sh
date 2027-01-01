export LD_LIBRARY_PATH=/root/eng/release/fundb-27.1.1-linux-amd64/lib/fundb
T=/sys/kernel/tracing
D=$(mktemp -d -p /root); echo "test:x$RANDOM@127.0.0.1:15150" > $D/c; mkdir $D/d $D/l
/root/fdb/bin/fdbserver -p 127.0.0.1:15150 -C $D/c -d $D/d -L $D/l > /dev/null 2>&1 & F=$!
trap 'kill $F; wait 2>/dev/null; rm -rf $D; sleep 1; echo "-:ddlp/ddl_m" >> $T/uprobe_events' EXIT
export FDB_CLUSTER_FILE=$D/c CASES="${CASES:-point prepared}" CLIENTS=1 ROWS=2000
/root/fdb/bin/fdbcli -C $D/c --timeout 30 --exec "configure new single memory" >/dev/null
L=$(readlink -f /lib/x86_64-linux-gnu/libc.so.6)
a=$(nm -D $L | awk '/ T malloc@/{print $1}'); set -- $(readelf -lW $L | awk '/LOAD.*R E/{print $2, $3}')
off=$(printf '0x%x' $((0x$a - ($2 - $1))))
echo "p:ddlp/ddl_m $L:$off a=%di:u64" >> $T/uprobe_events || exit
for b in "$@"; do :; done
for b in ${BINS:-sold snew}; do
 perf record -q -c 1 -m 4096 -o $D/p.$b -e "ddlp:ddl_m" env SECONDS=1 /root/w/ddl/$b | tail -1
 perf script -i $D/p.$b -F comm,trace 2>/dev/null | grep -v fdb-net | sed 's/(.*a=/a=/' | sort | uniq -c | sort -rn | head -26
done
