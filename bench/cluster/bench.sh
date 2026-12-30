#!/bin/bash
# bench.sh LABEL PORT DB THREADS SECONDS [HOST]    one measured go-tpc run; appends to $OUT
L=$1 PORT=$2 DB=$3 TH=$4 SEC=$5 HOST=${6:-10.77.0.10}; OUT=${OUT:-/root/results/runs.tsv}; R=/root/results/$L-$TH; mkdir -p $R
P=$(cat /root/.pw); N="router router2 n1 n2 n3 n4"; ulimit -n 100000
cpu() { local p=(); for h in $N; do if [ $h = router ]; then bash /root/cpu.sh | sed "s/^/$h /"; else ssh -n $h 'bash /root/cpu.sh' | sed "s/^/$h /"; fi & p+=($!); done; wait "${p[@]}"; }
ssh -n router2 ulimit -n 100000\; /root/bin/go-tpc tpcc run -d mysql -H $HOST -P $PORT -D $DB -U ${DBUSER:-tpcc} -p $P --warehouses ${WH:-200} -T $TH --ignore-error --time ${SEC}s --interval 10s > $R/run.txt 2>&1 &
G=$!; sleep 5; cpu > $R/a; T0=$(date +%s.%N); sleep $((SEC-10)); cpu > $R/b; T1=$(date +%s.%N); wait $G
python3 - $R $L $TH $T0 $T1 <<'P' | tee -a $OUT
import re,sys
R,L,TH,t0,t1=sys.argv[1:]; dt=float(t1)-float(t0); s=open(R+'/run.txt').read()
x={m[0]:(int(m[1]),float(m[2]),float(m[3]),float(m[4])) for m in re.findall(r'\[Summary\] (\w+) - Takes\(s\): [\d.]+, Count: (\d+), TPM: [\d.]+, Sum\(ms\): [\d.]+, Avg\(ms\): ([\d.]+), 50th\(ms\): [\d.]+, 90th\(ms\): [\d.]+, 95th\(ms\): ([\d.]+), 99th\(ms\): ([\d.]+)',s)}
tm=re.search(r'tpmC: ([\d.]+)',s); tpmc=float(tm[1]) if tm else 0
tot=float(re.search(r'tpmTotal: ([\d.]+)',s)[1]) if tm else 0
err=sum(v[0] for k,v in x.items() if k.endswith('_ERR')); ok=sum(v[0] for k,v in x.items() if not k.endswith('_ERR')); no=x.get('NEW_ORDER',(0,0,0,0))
def rd(f):
    d={}
    for l in open(f):
        h,k,v=l.split(); d[h,k]=float(v)
    return d
a,b=rd(R+'/a'),rd(R+'/b'); d={k:b[k]-a.get(k,0) for k in b}; tps=tot/60
def c(p,hs): return sum(d.get((h,p),0) for h in hs)/dt
N=['n1','n2','n3','n4']; ms=lambda cores: round(1000*cores/tps,2) if tps else 0
busy={h:round(100*d[h,'busy']/d[h,'all']) for h in ['router','router2']+N}
print('\t'.join(map(str,[L,TH,round(tpmc),round(tps),round(100*err/max(1,ok+err),2),no[1],no[2],no[3],busy['router'],busy['router2'],*[busy[h] for h in N],
 *['%s=%.2f/%.2fms'%(p,c(p,['router','router2']+N),ms(c(p,['router','router2']+N))) for p in ('vtgate','vttablet','mysqld','tidb-server','pd-server','tikv-server','fdbserver','fundb','observer','obproxy','go-tpc') if c(p,['router','router2']+N)>.01],
 'wMB/s='+'/'.join(str(round(d[h,'writtenMB']/dt)) for h in N),'rMB/s='+'/'.join(str(round(d[h,'readMB']/dt)) for h in N)])))
P
