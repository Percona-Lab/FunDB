set names utf8mb4 collate utf8mb4_0900_ai_ci
create table t1 (a int)
create table t2 (a int, b int)
create table t3 (a int)
create table t4 (a int not null, b int not null)
insert into t1 values (2)
insert into t2 values (1,7),(2,7)
insert into t4 values (4,8),(3,8),(5,9)
insert into t3 values (6),(7),(3)
select * from t2 where t2.b=(select a from t3 order by 1 desc limit 1)
select * from t4 where t4.b=(select max(t2.a)*4 from t2) order by a
(select * from t2 where t2.b=(select a from t3 order by 1 desc limit 1)) union (select * from t4 where t4.b=(select max(t2.a)*4 from t2) order by a)
select unix_timestamp('2020-01-01 00:00:00.5'), unix_timestamp(cast('2020-01-01' as datetime(3)))
create table f1 (f float)
insert into f1 values (1.25)
create table f2 select f from f1 union select f from f1
show create table f2
create table f3 select ifnull(f,f) x, coalesce(f,f) y, f+1 z, max(f) m, if(1,f,f) k from f1 group by f
show create table f3
create table f4 select 1 a union select 2
show create table f4
create table d1 (d decimal(10,2))
insert into d1 values (1),(null)
select (select a) as a
select (select a from t1 where t1.a = a1) as a2, (select b from t2 where t2.b=a2) as a1
create table u4 (select 1 as x) union (select 2 as x)
select * from u4
create table r1 (i int unsigned auto_increment primary key, c char(10))
insert into r1(c) values (rand())
select length(c) <= 10 from r1
insert into r1(c) values (1.0/3)
insert into r1(c) values (1e0/3)
insert into r1(c) values (1e30/3)
select c from r1 where i>1
select 1 from t1 order by nosuch.a
(select a from t1) union (select a from t2) order by t2.a
select cast(1e400 as decimal(5,2))
select 1 from t1 where exists (select distinct a from t2 order by b)
insert into t1 values ((select x.a from t1 x))
select a from t1
drop table if exists d1, f1, f2, f3, f4, r1, t1, t2, t3, t4, u4
set sql_mode=default
create table t1 (a int, t time(6), d datetime(3), s varchar(10), y year)
insert into t1 values (1,'10:10:10.5','2020-01-01 01:01:01.5','x',2020)
select year(d), month(d), length(s), ascii(s), extract(day from d), week(d), y+0, y, max(y), locate('a',s), abs(a), round(a), floor(1.5), sign(a), a div 2, bit_count(a), hour(t), to_days(d) from t1 group by a,t,d,s,y
drop table if exists t1
set sql_mode=default
create table d (g datetime not null)
insert ignore into d values ('0000-00-00'),('2001-01-01 01:01:01')
select '2001-04-10 12:34:56' between g and '01-05-01' from d
select '2001-04-10 12:34:56' >= g from d
select '2001-04-10 12:34:56' between g and g from d
select g from d where '2001-04-10 12:34:56' between g and '01-05-01'
select g from d where '2001-04-10' between g and '2001-05-01'
select g from d where '2001-04-10' >= g
drop table if exists d
set sql_mode=default
drop table if exists t1,t2,t4,t5,t6
create table t1(a int,b int)
insert into t1 values(1,2),(2,3),(3,4)
create table t2 like t1
insert into t2 select * from t1
insert into t2 values(5,5)
create table t4 (select a,b from t1) union (select a,b from t2) limit 2
select * from t4
(select sql_calc_found_rows  a,b from t1 limit 2)  union all (select a,b from t2 order by a) limit 2
select found_rows()
select sql_calc_found_rows  a,b from t1  union select a,b from t2 limit 2
select found_rows()
select a from t1 order by a union select 1
create table t5(a int) engine=foo
set default_storage_engine=foo
set sql_mode=''
create table t5(a int, e enum('a','a')) engine=foo
create table t6(`primary` int, key(`primary`))
show create table t6
create table t7(a int, index `` (a))
create table t7(b char(0) not null, index(b))
create temporary table nodb.t1(a int)
drop table if exists nodb, t1, t2, t4, t5, t6, t7
set sql_mode=default
drop table if exists t1,t2
create table t1(id int primary key, a int, b varchar(20), key(a), key ab(a,b))
create table t2(id int primary key, t int, c decimal(10,2), key(t))
insert into t1 with recursive s(n) as (select 1 union all select n+1 from s where n<500) select n, n%50, concat('x',n) from s
insert into t2 select id, id%100, id from t1
drop table if exists t1, t2
set sql_mode=default
create table d(d date, dt datetime, t time, i int)
insert into d values ('2004-01-01','2004-01-01 00:00:00','10:00:00',1),('2004-01-02','2004-01-02 00:00:00','11:00:00',2)
select i from d where d='2004-01-01x'
select i from d where d>'2004-01-01x'
select i from d where '2004-01-01x'=d
select i from d where dt='2004-01-01x'
select i from d where dt<='2004-01-01 00:00:00x'
select i, d='2004-01-01x' from d
select i from d where d in ('2004-01-01x','2004-01-02')
select i from d where d between '2004-01-01x' and '2004-01-02'
select i from d where date(dt)='2004-01-01x'
show warnings
select i from d where d='2004-01-01 00:00:00.0000001x'
show warnings
select i from d where d+interval 0 day='2004-01-01x'
show warnings
select i from d where d=concat('2004-01-01','x')
select i from d where d='2004-01-01 10:00:00'
show warnings
select i from d where d=''
show warnings
select i from d where d='abc'
show warnings
select i from d where dt=''
show warnings
delete from d where d='2004-01-01x'
update d set i=3 where d='2004-01-02x'
drop table if exists d
set sql_mode=default
