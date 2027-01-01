create table vt (a int primary key, b varchar(10), c int)
insert into vt values (1,'x',10),(2,'y',20),(3,'z',30)
create view v1 as select a,b as bb,c+1 as d from vt
create algorithm=temptable view v2 as select a,b from vt
create view v3 (p,q) as select sum(a),b from vt group by b
select * from v1
select x.bb,x.d from v1 x
select * from v2
select p,q from v3
create table vu (a int primary key, s varchar(5))
insert into vu values (1,'A'),(5,'B')
create view v4 as select vt.a, vu.s from vt left join vu on vt.a=vu.a
create view v5 as select * from v4 where a<3
create view v6 as select a,s from vu
create view v7 as select now() n, 'x' || 'y' t, 1/3 d, 'é' e
create view v8 as select distinct c from vt order by c desc limit 2
create view v9 as select b,count(*) n from vt group by b
select * from v5
select * from v5 where s='A'
select * from v8
select * from v8 order by 1
select v4.s, v6.s from v4 join v6 using(a)
select * from v9 where b='x'
select a from v6 where a in (select a from v5)
drop table vu
create table vu (a int primary key)
select * from v6
select * from v4
select * from v5
select a from v6
drop table vu
select * from v6
select count(*) from v5
select 1 from v5,nothere
create table vu(a int, s int)
select * from v6
select nope from v6
select v6.nope from v6
select * from v6 v6, v6 v6
select e,t,d,length(e) from v7
select * from v9 for update
select * from v1 where a=1 for update
set sql_mode='only_full_group_by'
with v1 as (select 7 z) select * from v1
with vt as (select 7 z) select * from v1
select * from v1 use index (b)
select * from v1 x force index for join (primary)
