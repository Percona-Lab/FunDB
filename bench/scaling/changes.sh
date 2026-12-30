#!/bin/bash
# changes.sh    how long commits pause when coordinators and the number of logs change; one client inserts without pause
cd /root; P=$(cat .pw); CLI="/root/fdb/bin/fdbcli -C /root/fdb.cluster --timeout 60 --exec"
python3 - "$P" <<'P' &
import subprocess,sys,time
P=sys.argv[1]
m=subprocess.Popen(["mysql","-h10.77.0.10","-utpcc","--get-server-public-key","-N","--unbuffered","--force"],env={"MYSQL_PWD":P,"PATH":"/usr/bin:/bin"},stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
q=lambda s:(m.stdin.write(s+"\n"),m.stdin.flush())
q("create database if not exists chg; drop table if exists chg.t; create table chg.t(id int auto_increment primary key);select 0;"); m.stdout.readline()
t0=last=time.time(); n=bad=0; worst=[]
while time.time()-t0<50:
    q("insert into chg.t values();select 1;"); l=m.stdout.readline()
    while l.strip()!="1": bad+=1; print(round(time.time()-t0,1),l.strip()); l=m.stdout.readline()
    x=time.time(); n+=1
    if x-last>0.15: worst.append((round(x-t0,1),round(x-last,2)))
    last=x
print(n,"inserts",bad,"errors; pauses (at, seconds):",worst)
q("drop database chg;")
P
sleep 8; echo "8 s: coordinators"; $CLI "coordinators 10.77.0.11:4500 10.77.0.12:4500 10.77.0.13:4520" | tail -1
sleep 10; echo "18 s: logs"; $CLI "configure logs=${1:-2}" | tail -1; sleep 10; $CLI "configure logs=${2:-3}" | tail -1; echo "28 s: logs"
sleep 8; $CLI "coordinators 10.77.0.11:4500 10.77.0.12:4500 10.77.0.13:4500" | tail -1; echo "36 s: coordinators"; wait
