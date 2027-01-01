# profile.sh: where FunDB spends CPU, by kind of work
. /root/env.sh; cd /root/fundb; L=$PWD/build/fdb/dist/lib/libfdb_c.so; D=/root/prof; rm -rf $D
PATH=$PWD/build/fdb/dist/bin:$PATH scripts/cluster.sh start $D >/dev/null 2>&1
/root/fundb-bin -cluster-file $D/fdb.cluster -keyspace ab -fdb-client-threads 2 -fdb-client-library $L -debug-listen 127.0.0.1:6071 2>/root/fundb.log & P=$!
export TABLES=2 SIZE=200000; sleep 5; bench/sysbench.sh prepare 2>&1 | tail -2; sleep 3
M="mysql -h127.0.0.1 -uroot sbtest"
prof() { curl -s -o /root/$1.pb "http://127.0.0.1:6071/debug/pprof/profile?seconds=10"; }
for t in oltp_point_select oltp_read_write; do (sleep 3; prof $t) & bench/sysbench.sh sweep $t 15 64 | tail -1; wait %2 2>/dev/null; sleep 1; done
(while [ ! -f /root/stop ]; do $M -e "SELECT k%100 g, COUNT(*), SUM(k), AVG(LENGTH(c)) FROM sbtest1 WHERE pad LIKE '%7%' GROUP BY g ORDER BY 3 DESC LIMIT 5" >/dev/null; done) & rm -f /root/stop; sleep 1; prof scan; touch /root/stop
cat > /root/kinds.py <<'Y'
import subprocess,re,sys,collections
for t in ("oltp_point_select","oltp_read_write","scan"):
    o=subprocess.run(["go","tool","pprof","-top","-nodecount=100000","-nodefraction=0","/root/fundb-bin",f"/root/{t}.pb"],capture_output=True,text=True).stdout
    c=subprocess.run(["go","tool","pprof","-top","-cum","-nodecount=100000","-nodefraction=0","/root/fundb-bin",f"/root/{t}.pb"],capture_output=True,text=True).stdout
    print("==",t); print("\n".join(x for x in o.split("\n")[:6] if "Duration" in x))
    for name in ("runtime.gcBgMarkWorker","runtime.gcAssistAlloc","runtime.mallocgc","runtime.schedule","runtime.cgocall","runtime.cgocallback","runtime.asmcgocall","internal/fdb","go-mysql","parser.(*Parser)","syscall.Syscall"):
        rows=[l for l in c.split("\n") if name in l]
        if rows: print("  cum",rows[0].split()[4] if len(rows[0].split())>4 else "", rows[0].split()[-1][:90])
    print("  top flat:"); print("\n".join("   "+x[:130] for x in o.split("\n")[6:24]))
Y
python3 /root/kinds.py; kill $P; wait $P 2>/dev/null; PATH=$PWD/build/fdb/dist/bin:$PATH scripts/cluster.sh stop $D >/dev/null
