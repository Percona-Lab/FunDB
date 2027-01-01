#!/bin/bash
# vd.sh FILE: differences in views between my97 and mine. Databases have the same name; definers are made equal
cd $(dirname $0)
case $1 in *.txt) python3 mkv.py < $1;; *) echo "drop database if exists ddlw; create database ddlw; use ddlw;"; cat $1; echo "drop database ddlw;";; esac > vd.sql
S="ssh -F $HOME/fundb-pg-ops/ssh_config rustb1"
$S "cat > /root/w/ddl-v.sql; cd /root/w; export MYSQL_PWD=\$(cat /root/secret/ref); mysql -h127.0.0.1 -P3397 -uroot -N -r -f --default-character-set=utf8mb4 < ddl-v.sql > ddl-a.out 2>&1; unset MYSQL_PWD; mysql -h127.0.0.1 -P15110 -uroot -N -r -f --default-character-set=utf8mb4 < ddl-v.sql > ddl-b.out 2>&1; sed -i 's/^ERROR \([0-9]*\) \(([^)]*)\) at line \([0-9]*\)/E\3 \1 \2/; s/ENGINE=\(InnoDB\|FoundationDB\)/ENGINE=E/g; s/\`root\`@\`[^\`]*\`/R/; s/root@\(localhost\|%\)/R/; s/CREATE ALGORITHM=UNDEFINED DEFINER=R SQL SECURITY DEFINER VIEW/CV/' ddl-a.out ddl-b.out; cat ddl-a.out | sort > ddl-a1.out; sort ddl-b.out > ddl-b1.out; diff ddl-a$2.out ddl-b$2.out && echo SAME" < vd.sql
