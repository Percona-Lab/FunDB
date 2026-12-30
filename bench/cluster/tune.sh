# tune.sh LABEL PORT DB [threads...]: 40 s warm-up at 64 threads, then 40 s per thread count
L=$1 P=$2 D=$3; shift 3
ssh -n router2 /root/bin/go-tpc tpcc run -d mysql -H ${H:-10.77.0.10} -P $P -D $D -U ${DBUSER:-tpcc} -p $(cat /root/.pw) --warehouses 200 -T 64 --ignore-error --time 40s > /dev/null 2>&1
for t in ${@:-64 256}; do OUT=/root/results/tune.tsv bash /root/bench.sh tune-$L $P $D $t 40 ${H:-10.77.0.10}; done
