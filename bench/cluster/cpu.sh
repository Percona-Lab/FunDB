# CPU seconds of the database and client processes on this machine, busy and total CPU time, bytes read and written
for p in vtgate vttablet mysqld tidb-server pd-server tikv-server fdbserver fundb observer obproxy go-tpc etcd; do s=0; for i in $(pgrep -x $p); do s=$(awk -v s=$s '{print s+($14+$15)/100}' /proc/$i/stat); done; echo $p $s; done
awk '/^cpu /{t=0;for(i=2;i<=9;i++)t+=$i; print "busy",(t-$5-$6)/100; print "all",t/100}' /proc/stat
awk '$3=="sda"{print "readMB",$6/2048; print "writtenMB",$10/2048; print "writes",$8}' /proc/diskstats
