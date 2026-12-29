set names utf8mb4 collate utf8mb4_0900_ai_ci
select regexp_like('abc','abc') /* Result: y */
select 1 /* a */ + /* b */ 2 /* c */ , 3 -- x
select 1 /* a */ x /* b */
select 0,256,00000000000000065536,2147483647,-2147483648,2147483648,+4294967296
select N'abc', _utf8mb4'abc', _binary'abc', x'41', 0x41, b'1'
select 'a\\b', 'a\\\"b', 'a''\\b'
select 1   +   1, a.b from (select 1 b) a
select "" , '', "a" "b", 'a' 'b'
select (1), ((2)), - 1, -1, +1, !0, not 1
create table t1(a int, b int, c int default 3, primary key(a))
create table t2(a int, b int)
insert into t1 values (1,1,1)
insert into t2 values(1,5),(2,6)
insert into t1 select a from t2
insert into t1(a) select a from t2 on duplicate key update a= t1.a + t2.b
select * from t1
insert into t1(a,b) select a,b x from t2 on duplicate key update c=t2.b+t1.b
insert into t1(a,b) select a,b x from t2 on duplicate key update c=x
insert into t1(a,b) select t2.a, t3.b from t2 join t2 t3 using(a) on duplicate key update c=t3.b*10, b=values(b)
select * from t1
insert into t1 select 1, a, 7 from t2 on duplicate key update c=a
insert into t1 select 1, t2.a, 7 from t2 on duplicate key update c=t2.a
select * from t1
insert into t1 select 1, sum(t2.a), 7 from t2 on duplicate key update c=t2.a
insert into t1 select 1, t2.a, 7 from t2 group by t2.a on duplicate key update c=t2.a
insert into t1 select distinct 1, t2.a, 7 from t2 on duplicate key update c=t2.b
insert into t1 select 1, a, 7 from (select * from t2) d on duplicate key update c=d.b
insert into t1 select 1, 2,3 union select 1,3,4 on duplicate key update c=c+1
select * from t1
(SELECT a, b AS c FROM t1) ORDER BY b+1
select (1+1), (('a')), +'a', +a from t1
insert into t1 select 1, t2.a, 7 from t2 group by t2.a on duplicate key update c=7
(select a from t1 order by a desc) order by a
(select a from t1 order by a limit 2) order by a desc
(select a from t1) limit 1
((select a from t1 order by a desc)) limit 1
(select b from t1 order by a) limit 1,1
(select a from t1 limit 3) limit 1
create view vo as (select a,b from t1) order by b+1 desc
select * from vo
select * from ((select a, b from t1) order by b desc limit 1) z
drop view if exists vo
drop table if exists t1, t2
set sql_mode=default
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
show warnings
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
show warnings
select i from d where d>'2004-01-01x'
show warnings
select i from d where '2004-01-01x'=d
show warnings
select i from d where dt='2004-01-01x'
show warnings
select i from d where dt<='2004-01-01 00:00:00x'
show warnings
select i, d='2004-01-01x' from d
show warnings
select i from d where d in ('2004-01-01x','2004-01-02')
show warnings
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
create table t1(a int, b int, c int)
insert into t1 values (1,2,3),(1,2,4),(2,3,4)
create algorithm=merge view v1 as select t1.a*2 as a, t1.b as b, t1.c as c, t1.a as e from t1
create algorithm=temptable view v2 as select t1.a*2 as a, t1.b as b, t1.c as c, t1.a as e from t1
select v1.a from v1 group by v1.e order by 1
select v2.a from v2 group by v2.e order by 1
select v1.b from v1 group by v1.e
select v1.c from v1 where v1.c=v1.a group by v1.e
select v1.b from v1 group by v1.a
create view v3 as select a*2 as a, b from t1 where a=b
select a from v3 group by b
select r from v4 group by a,d
select d.b, d.s from (select b, sum(1) as s from t1 where a=b group by a) as d group by d.b
select x.c from t1 left join (select 2*a as b, coalesce(a,3) as c, a from t1) x on 1 group by x.a
create table t (a int, b int, c int, d int, unique(a,b))
insert into t values (1,1,1,1),(1,2,2,2),(null,1,4,4),(null,1,5,5),(4,1,6,6)
SELECT a,b,c FROM t WHERE a IS NOT NULL GROUP BY a,b order by a,b
SELECT a,b,c FROM t WHERE a IS NOT NULL and b > 0 GROUP BY a,b order by a,b
SELECT a,b,c FROM t WHERE not (a IS NULL or b is null) GROUP BY a,b order by a,b
SELECT a,b,c FROM t WHERE a in (1,4) and b like '1' GROUP BY a,b order by a,b
SELECT a,b,c FROM t WHERE a = 1 and b is not null GROUP BY b order by a,b
SELECT a,b,c FROM t WHERE (a > 1 or b > 0) and a > 0 GROUP BY a,b order by a,b
SELECT a,b,c FROM t WHERE a > 1 or b > 0  GROUP BY a,b order by a,b
SELECT a,b,c FROM t WHERE a <=> 1 and b=1 GROUP BY a,b order by a,b
SELECT a,b,c FROM t WHERE a not in (select 1 from t1 where a > 100) and b=1 GROUP BY a,b order by a,b
SELECT a,b,c FROM (SELECT * FROM t WHERE a IS NOT NULL and b is not null) AS dt GROUP BY a,b order by a,b
SELECT t.a, t.c FROM t RIGHT JOIN t AS t2 ON t.a IS NOT NULL and t.b > 0 GROUP BY t.a,t.b order by t.a,t.b
SELECT t.a, t.c FROM t RIGHT JOIN t AS t2 ON t.a IS NOT NULL GROUP BY t.a,t.b order by t.a,t.b
CREATE TABLE g ( a INT, c INT GENERATED ALWAYS AS (a+2), d INT GENERATED ALWAYS AS (c+2) )
insert into g(a) values (1),(1),(2)
SELECT c FROM g GROUP BY a
SELECT d FROM g GROUP BY c
SELECT 1+d FROM g GROUP BY a
SELECT a FROM g GROUP BY d
SELECT t1.d FROM g as t1, g as t2 WHERE t2.d=t1.c GROUP BY t2.a
select x.n, x.k from t1 left join (select count(*) n, 5 k from t1) x on x.n = t1.a
select x.k, count(*) from t1 left join (select count(*) n, 5 k from t1) x on x.n = t1.a
select x.k, count(*) from t1 left join (select count(*) n, 5 k from t1) x on x.n = t1.a group by x.n
select x.k, count(*) from t1 join (select 5 k from t1) x on t1.a=1
select b from t1 group by a
select a, b from t1 group by a
select a from t1 group by a order by a, b
select a from t1 group by a having b > 1
select a, sum(b) from t1
select sum(b) from t1 having a > 1
select x.a, x.b from t1 x join t1 y using (a) group by x.a
select max(a)+b from t1 a
select sum(a) from t1 order by b
select * from t1 group by a
select 1 from t1 group by a having sum(b) > c
select 1 from t1 group by a order by sum(b) + c
drop view if exists v3, v4
drop table if exists g, t, t1
set sql_mode=default
create table t1(a int, b int)
insert into t1 values (1,2),(1,3),(2,5),(3,null)
create table t2(c int, m int, d int)
insert into t2 values (1,1,4),(1,3,5),(2,2,7),(3,1,8)
SELECT t1.a FROM t1 GROUP BY t1.a HAVING t1.a IN (SELECT t2.c FROM t2 GROUP BY t2.c HAVING AVG(SUM(t1.b)) > 20)
SELECT t1.a FROM t1 GROUP BY t1.a HAVING t1.a IN (SELECT t2.c FROM t2 GROUP BY t2.c HAVING AVG(SUM(t1.b)) > 4)
SELECT t1.a FROM t1 GROUP BY t1.a HAVING t1.a IN (SELECT t2.c FROM t2 GROUP BY t2.c HAVING SUM(t1.b) > 4)
SELECT t1.a FROM t1 GROUP BY t1.a HAVING t1.a IN (SELECT t2.c FROM t2 GROUP BY t2.c HAVING SUM(t1.b+t2.c) >= 6)
SELECT t1.a FROM t1 GROUP BY t1.a HAVING t1.a IN (SELECT t2.c FROM t2 GROUP BY t2.c HAVING t2.c = SUM(t1.a))
SELECT COUNT(*) c, a, (SELECT GROUP_CONCAT(COUNT(a)) FROM t2 WHERE m = a) FROM t1 GROUP BY a
SELECT COUNT(*) c, a, (SELECT GROUP_CONCAT(COUNT(a)+1) FROM t2 WHERE m = a) FROM t1 GROUP BY a
SELECT 1 FROM t1 GROUP BY t1.a HAVING (SELECT AVG(SUM(t1.b) + 1) FROM t2 ORDER BY SUM(t2.c) LIMIT 1)
SELECT a FROM t1 WHERE (SELECT COUNT(b) FROM DUAL) > 0 GROUP BY a
SELECT a, (SELECT COUNT(b) FROM DUAL) x FROM t1 GROUP BY a
SELECT a, (SELECT SUM(b) FROM t2 limit 1) x FROM t1 GROUP BY a
SELECT a, (SELECT SUM(b+d) FROM t2) x FROM t1 GROUP BY a
SELECT (SELECT SUM(t1.b) FROM t2 limit 1) x FROM t1
SELECT (SELECT SUM(t1.b) + max(d) FROM t2 limit 1) x FROM t1
SELECT a, (SELECT max(d + a) FROM t2) x FROM t1
SELECT a, (SELECT d from t2 order by sum(b), d limit 1) x FROM t1 group by a
SELECT a, (SELECT group_concat(distinct sum(b), d order by d) from t2) x FROM t1 group by a
SELECT a, (SELECT sum(sum(b))) x FROM t1 group by a
SELECT a, (SELECT sum(sum(d)) from t2) x FROM t1 group by a
SELECT a, (SELECT sum(sum(b)) from t2 where sum(b) > 3) x FROM t1 group by a
SELECT a FROM t1 group by a having exists (select 1 from t2 where c = count(b))
SELECT a FROM t1 group by a order by (select max(d) + sum(b) from t2 where c = a)
SELECT a FROM t1 where a in (select c from t2 where sum(b) > 1)
SELECT sum((select sum(b) from t2 where c=1 limit 1)) from t1
SELECT sum((select max(d) from t2 where c=a)) from t1
SELECT max((select max(b) from t2)) from t1
SELECT (SELECT 1 AS foo UNION SELECT 2 ORDER BY COUNT(*)) AS x FROM t1
select (select t1.b from t2 limit 1) from t1 group by a
select (select t1.a from t2 limit 1) from t1 group by a
select (select count(*) from t2 where d > t1.b) from t1 group by a
select sum((select max(d) from t2 where d > t1.b)) from t1 group by a
select a from t1 group by a order by (select t1.b from t2 limit 1)
select a from t1 where (select t1.b from t2 limit 1) > 0 group by a
select distinct a from t1 order by (select t1.b from t2 limit 1)
select b+1 as x, (select x) from t1 group by x
select b+1 as x, (select x+max(d) from t2) from t1 group by b
select max(b) as x, (select x+max(d) from t2) from t1
select a, (select max(d) from t2 where m = a) q, sum(b) from t1 group by a, q
select count(*), (select max(d) from t2 where m = t1.a) q from t1
drop table if exists t1, t2
set sql_mode=default
create table t1(a int, b int)
insert into t1 values (1,5),(2,4),(3,3),(4,4)
create table t0(k int primary key, m int)
insert into t0 values (1,1),(5,1)
(SELECT a, b AS c FROM t1) ORDER BY b+1
(SELECT a, b AS c FROM t1) ORDER BY b+1 limit 1
INSERT INTO t0 SELECT a,1 FROM (SELECT DISTINCT a FROM t1) AS dt ON DUPLICATE KEY UPDATE k= a + 10
select * from t0
INSERT INTO t0 SELECT a,1 FROM (SELECT a FROM t1 union select 7) AS dt ON DUPLICATE KEY UPDATE m= a + 10
select * from t0
INSERT INTO t0 SELECT a,count(*) FROM t1 group by a ON DUPLICATE KEY UPDATE m= t0.m + 10
select * from t0
INSERT INTO t0(k) SELECT a FROM t1 ON DUPLICATE KEY UPDATE m= b
select * from t0
INSERT INTO t0(k) SELECT distinct a FROM t1 ON DUPLICATE KEY UPDATE m= b
create table dt(f1 date)
insert into dt values ('2005-05-05'),('2006-01-01')
select if(@b = f1, '', @b:=f1) from dt
set @b='2005-05-05'
select if(@b = f1, '', @b:=f1) from dt
select '' = f1 from dt
select f1 from dt where f1=@undefd
select f1 from dt where f1=''
select f1 from dt where f1 = concat('')
set @e=''
select f1 = @e from dt
create view v1 as select t1.a c1, t1.b c2, t1.a+t1.b c3 from t1
select x.c3 from v1 x join v1 y on x.c1 < y.c1 where x.c3 between 2 and 6 or (x.c3 in (4) and x.c3 <> 2) or x.c2 >= 8
create table d1(a int, b int, key(a desc, b desc))
insert into d1 values (1,2),(2,3),(1,1)
show create table d1
insert into t1 values ()
insert into t1 values row(7,8), row(9,10)
insert into t1 values row(default, 1)
insert into t1 () values (),()
select * from t1
select * from (values row(1,2),row(3,4)) as t(x,y) where x>1
create view vv(q,r) as values row(1,2)
select * from vv
create view v9 as select * from (values row(1,2)) as t(x,y)
select * from v9
create table ch(c char(5), v varchar(5))
insert into ch values ('ab ','ab ')
set sql_mode=default
set names binary
select 'a'='A', collation('a'), charset('a')
set names utf8mb4
select 5/2, 7/3
set div_precision_increment=0
set div_precision_increment=default
select {d '2020-01-01'}, {t '10:00:00'}, {ts '2020-01-01 10:00:00'}
select date '2020-01-01'
select 'a' like 'a' escape '**'
select 'a' like 'a' escape ''
select 'a|%' like 'a||%' escape '|'
select * from (select a,b from t1) dt(foo,bar) where foo=1
select * from (select a,b from t1) dt(foo)
select t1.a, d.q from t1, lateral (select t1.b+1) d(q) order by 1,2
select * from (select 1) a(x) join (select 2 union select 3) `b`(`y`) on x<y, (select 4) c(z)
select * from (select m from (select k+2 as l from (select a from t1) as dt(k)) as dt2(m)) as x(n)
insert into t0 values row(100,1),row(101,default)
insert into t0(k) values row(102) on duplicate key update m=1
select * from t0 where k>=100
insert into t0 values row(1)
insert into t0 values row(1,2,3)
insert into t0 values row()
insert into t0 values row(103,1) limit 0
insert into t0 values row(105,1),row(104,2) order by column_0 limit 1
create view w1 as select * from (select 1,2) dt(foo,bar)
select * from w1
show columns from w1
set names binary
select concat('a','b')='AB', hex('é'), length('é')
create table nb as select 'a' x, concat('a',1) y
insert into nb values ('é','ü')
insert into ch values ('é',1)
select * from ch where c='é'
select * from ch where v='1'
select upper('a'), 'a' like 'A'
set names utf8mb4
drop view if exists v1, v9, vv, w1
drop table if exists ch, d1, dt, nb, t0, t1
set sql_mode=default
create table t1(a int, b int)
insert into t1 values (1,5),(2,4),(3,3),(4,4)
SELECT a, b AS c FROM t1 ORDER BY b+1
(SELECT a, b AS c FROM t1) ORDER BY b
(SELECT a, b AS c FROM t1) ORDER BY b+1
(SELECT a, b AS c FROM t1) ORDER BY -b
drop table if exists t1
set sql_mode=default
create table dt(f1 date, f2 datetime)
insert into dt values ('2005-05-05','2005-05-05 01:02:03'),('2006-01-01','2006-01-01 00:00:00')
set @e='', @x='abc', @g='2005-05-05', @t='2005-05-05x'
select f1=@e, f2=@e from dt
select f1=@x, f2=@x from dt
select f1=@g, f2=@g from dt
show warnings
select f1=@t, f2=@t from dt
select f1 from dt where f1>@x
select f1 from dt where f1 in (@x,@g)
select f1 from dt where f1 between @x and '2010-01-01'
prepare s from 'select f1=? from dt'
execute s using @x
show warnings
execute s using @g
execute s using @e
show warnings
prepare s from 'select f1 from dt where f1=?'
execute s using @x
show warnings
prepare s from 'select f1 from dt where f1<?'
execute s using @x
show warnings
execute s using @t
select f1 = concat('a','b') from dt
show warnings
select f1 from dt where f1=concat('2005-05-','05')
update dt set f2=now() where f1=@x
delete from dt where f1=@x
drop table if exists dt
set sql_mode=default
create table t1(a int primary key, b int, c int, key(b))
insert into t1 values (1,1,1),(2,2,2),(3,3,3)
create table t2(a int, d int)
insert into t2 values (1,1),(2,2)
set sql_safe_updates=1
select @@sql_safe_updates
update t1 set c=5
update t1 set c=5 where c=1
update t1 set c=5 where b=1
update t1 set c=5 where a>2
update t1 set c=6 limit 1
update t1 set c=6 where c=3 limit 1
update t1 set c=6 where 1=0
delete from t1
delete from t1 where c=1
delete from t1 where a=1
delete from t1 where b between 2 and 2
delete from t1 where a+1=4
delete from t1 where 1
delete from t2 where a=1
delete from t2 limit 1
update t1,t2 set t1.c=t2.d where t1.a=t2.a
update t1,t2 set t2.d=t1.c where t1.a=t2.a
update t1 join t2 using(a) set t1.c=1
delete t1 from t1,t2 where t1.a=t2.a
prepare s from 'update t1 set c=9'
execute s
set sql_safe_updates=0
execute s
set sql_safe_updates=1
execute s
set sql_safe_updates=default
delete from t1
drop table if exists t1, t2
set sql_mode=default
