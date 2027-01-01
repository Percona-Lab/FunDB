# on rustgate: random.sh SEED COUNT: statements of all kinds, Rust against MySQL
. /root/env.sh; cd /root/w/stm-src && go vet . && go build -o /root/w/random/statements . || exit 1; cd /root/w/random
cat > run.sh <<'Y'
/root/w/gate-src/target/release/fundb -listen 127.0.0.1:14791 -user lean -auth-plugin mysql_native_password -keyspace rnd > r.log 2>&1 & R=$!; trap 'kill $R; wait 2>/dev/null' EXIT; sleep 3
time ./statements -seed $1 -count $2 -database rnd -results r.tsv "rust=lean@tcp(127.0.0.1:14791)/" "mysql=root:$(cat /root/secret/ref)@tcp(127.0.0.1:3497)/" > out.txt 2>&1; echo "exit $?"; cat r.tsv; tail -2 out.txt | cut -c1-600
Y
FDB_TEST_PORT=14780 /root/w/wc.sh bash run.sh $1 $2
