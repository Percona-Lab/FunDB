set names utf8mb4 collate utf8mb4_0900_ai_ci
create table t (a int, b int, primary key(a), key b(b))
select * from t use index (zz)
select * from t force index (primary,b) where b=1
select * from t x ignore key(zz)
select * from t use index ()
update t use index(zz) set a=1
delete from t using t use index(zz)
create view v as select * from t
select * from v use index(b)
select * from t use index (`Primary`), t y force index for order by (nn)
CREATE TABLE t1 (a1 INT, c INT DEFAULT 0)
CREATE TABLE t2 (a2 INT)
INSERT INTO t1 (a1) VALUES (1),(2)
INSERT INTO t2 (a2) VALUES (1),(2)
CREATE VIEW v1 AS SELECT t1.a1, t1.c FROM t1 JOIN t2 ON t1.a1=t2.a2 AND t1.c < 3 WITH CHECK OPTION
UPDATE v1 SET c=3
INSERT INTO v1(a1, c) VALUES (3, 3)
UPDATE v1 SET c=1 WHERE a1=1
update v1 set a1=7 where a1=1
SELECT * FROM v1
update v1 set a1=2 where a1=1
update v1 set a1=a1
select * from t1
insert into v1(a1,c) values (2,1)
create table s1 (s1 int)
create table s2 (s1 int)
create view w2 as select * from s2 where s1 in (select s1 from s1)
insert into w2 values (5)
insert into s1 values (5)
update w2 set s1=0
select * from s2
alter view w2 as select * from s2 where s1 in (select s1 from s1) with check option
insert into w2 values (5)
insert into w2 values (6)
update w2 set s1=1
insert ignore into w2 values (6),(5)
select * from s2
create view n1 as select 'a', a from t
show columns from n1
create view n2 as select 'a','a',1 as a
show columns from n2
create view n3 as select 'a',a,1 as Name_exp_a from t
show columns from n3
create view n4 as select 1 as Name_exp_a, 'a', a from t
show columns from n4
create view n5 as select a a, b a from t
create table nn(a int not null, b int not null)
create view nv as select a x from nn
insert into nv values (1)
insert ignore into nv values (2)
create view jv as select t.a from t, t x
replace into jv(a) select 1
alter table v1
alter table nosuch
alter table v1 add column z int
create view ov as select * from t where a<2 with check option
insert into ov(a) values (1) on duplicate key update a=2
insert into ov(a) values (1) on duplicate key update a=2
insert ignore into ov(a) values (1) on duplicate key update a=2
select * from t
drop view if exists jv, n1, n2, n3, n4, n5, nv, ov, v, v1, w2
drop table if exists nn, s1, s2, t, t1, t2
set sql_mode=default
drop table if exists t1
drop view if exists v1,v2,v3
create table t1(a int, b int)
insert into t1 values(1,2)
create view v1 as select a+1 from t1
select * from v1
create view v2 as select count(*) from t1
select * from v2
create view v3 as select a+1 as c, b from t1
select * from v3
select `a+1` from v1
drop view if exists v1, v2, v3
drop table if exists t1
set sql_mode=default
drop view if exists v1,v2,v3,v4,v5,v6
drop table if exists t1,t2
create table t1(a int primary key, b int)
create table t2(a int, c int)
insert into t1 values(1,2),(2,3)
insert into t2 values(1,5)
create view v1 as select a+1 as c, a, b from t1
update v1 set b=c+1 where c=2
select * from t1
update v1 set c=1
insert into v1 values(1,2,3)
insert into v1(a,b) values(7,7)
delete from v1 where c=8
select * from v1
create view v2 as select a,a as x from t1
insert into v2 values(1,1)
create view v3 as select t1.a, t2.c as cc from t1 join t2 on t1.a=t2.a where t1.b between 1 and 9 or t1.b in (select x.a from t1 x)
create view v4 as select x.a from t1 x left join t2 y on x.a=y.a and y.c>1 order by x.a limit 3
create view v5 as select * from t1, t2 z
create view v5 as select t1.*, z.c, count(*) from t1, t2 z group by t1.a, z.c having count(*)>0
show create view v3
show create view v4
show create view v5
select * from v3
select * from v4
select * from v5
alter algorithm=merge view v1 as select * from t1 with check option
show create view v1
alter algorithm=undefined definer=root@localhost sql security invoker view v1 as select b,a from t1
create view v6 as select distinct a from t1 with check option
create view v6 as select * from v1 union select 1,2
show create view v6
select * from v6
create or replace view v6 as with q as (select a from t1) select q.a, case when q.a>1 then 'x' else 'y' end from q
show create view v6
select * from v6
create or replace view v6 as select not a, a is null, -a, a in (1,2), a like 'x%', exists(select 1 from t2), concat(a,'x') as k, count(*) over (order by a) from t1
show create view v6
select * from v6
drop view if exists v1, v2, v3, v4, v5, v6
drop table if exists t1, t2
set sql_mode=default
drop view if exists v1,v2,v3,v4
drop table if exists t1,t2
create table t1(a int primary key, b int)
create table t2(a int, c int)
insert into t1 values(1,2),(2,3),(3,4)
insert into t2 values(1,5),(2,6),(9,9)
create view v1 as select t1.a, t1.b, t2.c, t1.b+t2.c as s, t2.a as a2 from t1 join t2 on t1.a=t2.a where t1.b<100
update v1 set b=b+10 where c=5
select * from v1
update v1 set c=s where a=2
select * from v1
update v1 set b=1,c=2
update v1 set s=1
delete from v1
insert into v1 values(1,2,3,4,5)
insert into v1(a,c) values(1,2)
insert into v1(a,b) values(7,8)
insert into v1(a2,c) values(7,8)
insert into v1(s) values(1)
select * from v1
select * from t1
select * from t2
create view v2 as select a as x, c from v1
update v2 set c=100 where x=7
select * from v2
insert into v2(x) values(50)
select * from t1
create view v3(p,q,r) as select t1.a, y.a, y.c from t1 left join t2 y on t1.a=y.a
update v3 set r=1 where p<3
update v3 set q=1 where p=50
select * from v3
select * from v3
update t1 join v2 on v2.x=t1.a set t1.b=-1 where v2.c=100
select * from t1
insert into v1(a,b) values(7,8) on duplicate key update b=b+1
select * from t1
create view v4 as select t1.a, t2.c from t1, t2 where t1.a=t2.a and t1.b<5 with check option
update v4 set c=3
update v4 set a=a+100 where a=1
select * from v4
drop view if exists v1, v2, v3, v4
drop table if exists t1, t2
set sql_mode=default
drop table if exists n,q
drop view if exists v2,v4
create view v2 as select 'p','p' union select 'k','s'
show create view v2
create view v4 as select 1, 1, 1
desc v4
create table n(i int, f float, d decimal(5,2), t time, y year, b bit(4), e enum('a'), dt date, ts datetime)
insert into n(i) values ('1a')
insert into n(i) values ('a')
insert into n(i) values ('')
insert into n(f) values ('1a')
insert into n(f) values ('a')
insert into n(d) values ('1a')
insert into n(d) values ('a')
insert into n(d) values ('')
insert into n(y) values ('1a')
insert into n(y) values ('a')
insert into n(t) values ('1a')
insert into n(t) values ('a')
insert into n(e) values ('b')
insert into n(i) values ('1.7')
insert into n(i) values ('1.7e1x')
set sql_mode=''
insert into n(i) values ('1a')
show warnings
insert into n(i) values ('a')
show warnings
insert into n(i) values ('')
show warnings
insert into n(f) values ('1a')
show warnings
insert into n(f) values ('a')
show warnings
insert into n(d) values ('1a')
show warnings
insert into n(d) values ('a')
show warnings
insert into n(y) values ('1a')
show warnings
insert into n(y) values ('a')
show warnings
insert into n(t) values ('1a')
show warnings
insert into n(t) values ('a')
show warnings
insert into n(t) values ('25:61:00')
show warnings
insert into n(dt) values ('2004-02-31')
show warnings
insert into n(dt) values ('x')
show warnings
insert into n(dt) values ('2004-01-01x')
show warnings
insert into n(dt) values ('2004-01-01 10:00:00')
insert into n(ts) values ('2004-02-31')
show warnings
insert into n(ts) values ('x')
show warnings
insert into n(ts) values ('2004-01-01x')
show warnings
insert into n(dt) values (20041301)
show warnings
insert into n(ts) values (5)
show warnings
select * from n
select * from n where dt='x'
select * from n where ts='x'
select count(*) from n where dt='2004-01-01x'
show warnings
select 1/3, 1/3*3, concat(1/3), round(1/3,6), 1/3=0.3333, 2/3+1.23456789, if(1,1/3,0)*3, avg(a)*3, avg(a), sum(a)/3*3 from (select 1 a union all select 0 union all select 0) x
select cast(1/3 as decimal(20,10)), cast(1/3 as char), -(1/3)*3, abs(1/3)*3, 1/3%0.1, 1.00/3.000, 1.00/3.000*3, 10/3 div 1, floor(1/3*3), (1/3)*(1/3), 5.05/0.014, 1/7*7
create table q as select 1/3 a, 1/3*3 b, 1/3+0.12345678901 c
select * from q
show create table q
set @x=1/3
drop view if exists v2, v4
drop table if exists n, q
set sql_mode=default
create view v2 as select 'p','p' union select 'k','s'
show create view v2
select * from v2
create view v3 as (select 'p','p') union (select 'k','s')
create view v4 as select 1 a, 1 a union select 2,3
create table d (a int)
alter table d rename to d
alter table d rename to d, add b int
rename table d to d
desc d
create table t1 (a int, b int)
create view w1 as with q as (select a from t1), r as (select a+1 from t1) select *, (select max(a) from t1), (select b from t1 limit 1) x from q join r
show create view w1
create view w2 as select * from (select a, b+1 from t1 union select 1, 2 union all select b, a from t1 order by 1) z where a in (select b from t1)
show create view w2
create view w3 as (select * from t1 union select 5,5) except select 1, 2 order by a limit 3
show create view w3
select * from w3
create view w4 as select a, count(*) over (order by a), row_number() over (partition by b order by a desc) from t1 union all select 1,2,3
show create view w4
create algorithm=merge view w5 as select a from t1
show create view w5
create algorithm=merge view w6 as select count(*) from t1
show warnings
show create view w6
create algorithm=temptable view w7 as select a from t1
show create view w7
create table r1(a int, b int)
insert into r1 values(1,1),(2,2),(3,3)
select * from r1 x where exists (select x.a union select 9 from dual where 0) order by 1
select x.a, y.a from r1 x join r1 y where y.b in (select x.b union select 7) order by 1,2
select x.a, (select x.a+1 union select x.b+1) z from r1 x order by 1
create view w8 as select sum(a) over (partition by b order by a rows between 1 preceding and current row) s, sum(a) over (order by a desc, b rows unbounded preceding) t, rank() over () u, avg(a) over w v from r1 window w as (order by b)
select * from w8 order by 1,2,3
drop view if exists v2, v3, v4, w1, w2, w3, w4, w8
drop table if exists d, r1, t1
set sql_mode=default
create table pu(a int, b int)
insert into pu (a,b) values (999, (select a union select a))
insert into pu values (4, (select a union select a))
insert into pu set a=6, b=(select pu.a union select 6)
insert into pu set a=6, b=(select a limit 1)
select * from pu order by 1,2
update pu set b=(select a union select a)
select * from pu order by 1,2
drop table if exists pu
set sql_mode=default
