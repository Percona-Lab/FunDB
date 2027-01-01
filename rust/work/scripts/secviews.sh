# rights and views, by hand
L=/root/w/gate/secv.log; /root/w/gate-src/target/release/fundb -listen 127.0.0.1:14781 -metrics-listen 127.0.0.1:14782 -user lean -keyspace secv > $L 2>&1 & R=$!
sleep 3; kill -0 $R || { tail -3 $L; exit 1; }
trap 'kill $R; wait 2>/dev/null' EXIT; unset MYSQL_PWD
m() { u=$1; shift; MYSQL_PWD="$P" mysql -h127.0.0.1 -P14781 -u$u -N "$@" 2>&1; }
P= m lean -e "create database a; create database b; create table a.t (id int primary key, secret varchar(20), pub int); insert into a.t values (1,'hidden',5); create view b.part as select id, pub from a.t; create view b.whole as select * from a.t; create view b.nested as select * from b.whole; create user v1 identified by 'x1', v2 identified by 'x2', v3 identified by 'x3'; grant select on b.part to v1; grant select (id,pub) on a.t to v2; grant select on b.* to v2; grant all on b.* to v3"
t() { for q in "${Q[@]}"; do printf '  %s: %s -> %s\n' $1 "$q" "$(P=x${1#v} m $1 -e "$q" | head -2 | cut -c1-150 | paste -sd';')"; done; }
Q=('select * from b.part' 'select * from b.whole' 'select * from a.t' 'show create view b.part' 'select view_definition from information_schema.views' 'select table_name from information_schema.tables where table_schema="b"'); t v1
Q=('select * from b.part' 'select id from b.whole' 'select secret from b.whole' 'select * from b.nested' 'select count(*) from b.nested where secret like "h%"' 'select id from b.nested order by secret' 'with w as (select secret s from b.whole) select s from w'); t v2
Q=('create view b.mine as select secret from a.t' 'select * from b.mine' 'create definer=lean view b.mine2 as select secret from a.t' 'select * from b.mine2' 'create or replace view b.part as select secret from a.t' 'alter view b.part as select secret from a.t' 'select * from b.part' 'create view a.x as select 1' 'drop view a.t'  'create table b.c as select * from b.whole' 'insert into b.part values (9,9)' 'delete from b.whole' 'update b.whole set pub=1'); t v3
Q=('insert into b.part values (9,9)' 'update b.part set pub=1' 'delete from b.part' 'insert into b.nested values (1,2,3) on duplicate key update pub=3' 'replace into b.part values (1,1)'); P= m lean -e "create user v4 identified by 'x4'; grant all on b.* to v4; grant select on a.t to v4"; t v4
P= m lean -e "grant update on a.t to v4"; t v4
P= m lean -e "select * from a.t"
