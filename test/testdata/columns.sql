set names utf8mb4 collate utf8mb4_0900_ai_ci
CREATE TABLE t1(a INTEGER, b BLOB(1), c BLOB(1), PRIMARY KEY(a,b(1)), UNIQUE KEY (a,c(1)))
INSERT INTO t1 VALUES(1,2,1)
INSERT INTO t1 VALUES (2,4,1)
select * from t1
show create table t1
CREATE TABLE product (value INT NOT NULL AUTO_INCREMENT, code VARCHAR(255), name VARCHAR(255), KEY idx_key (value))
insert into product(code,name) values ('a','b'),('a','b')
SELECT COUNT(*) FROM ( SELECT ANY_VALUE(value) FROM product GROUP BY code, name) derived
SELECT ANY_VALUE(value) FROM product GROUP BY code, name
create table t (a int, b int)
insert into t values (1,1),(2,2)
SELECT t1.b FROM t t1, t t2 WHERE t1.a = t1.b AND t1.a = t2.b GROUP BY t1.b ORDER BY t2.b
SELECT SUM(a) AS s, (SELECT 1 HAVING s) FROM t
SELECT COUNT(*) AS c FROM t ORDER BY (SELECT c)
SELECT COUNT(*) AS c FROM t HAVING (SELECT c)
create table w (field1 int, field2 int)
insert into w values (1,1)
select * from w where (field1,field2) in (select a as field1, b as field2 from t where b>0 group by field1, field2)
update w set field1=9 where field1 not in (select a as field1 from t group by field1)
update w set field1=9 where field1 in (select a as field1 from t group by field1)
select * from w
create table d (f date not null, g datetime not null, h date)
insert ignore into d values ('0000-00-00','0000-00-00',null),('2001-01-01','2001-01-01 01:01:01','2001-01-01')
select * from d where f is null
select * from d where g is null
select * from d where h is null
select f is null from d
select * from d where f is not null
select g from d where '2001-04-10 12:34:56' between g and '01-05-01'
select g from d where g between '01-01-01' and '01-05-01'
select f from d where f between 20010101 and 20020101
select f from d where f in ('01-01-01',20020202)
select f in (20010101) from d
select 1 from t group by a asc
select 1 from t group by a desc
select if(@x=f,'',@x:=f) from d
create table i (t datetime)
insert ignore into i values (101),(691231),(700101),(991231),(10000101),(99991231),(101000000),(691231000000),(700101000000),(991231235959),(10000101000000),(99991231235959),(20030100000000),(20030000000000)
select * from i
drop table if exists d, i, product, t, t1, w
set sql_mode=default
drop table if exists t1,t2
CREATE TABLE t1 (f1 INT INVISIBLE, f2 INT INVISIBLE)
CREATE TABLE t1 (f1 INT, f2 INT VISIBLE, f3 INT INVISIBLE, f4 INT GENERATED ALWAYS AS ((`f1` + `f2`)) VIRTUAL INVISIBLE, f5 int not null default 5 invisible comment 'x', key k(f1) invisible, key(f3))
show create table t1
show columns from t1
insert into t1 values(1,2)
insert into t1(f1,f3) values(3,4)
select * from t1
select t1.*, f3, f4 from t1
alter table t1 alter f3 set visible, alter column f1 set invisible, alter index k visible
show create table t1
alter table t1 add column g int invisible, add (h int invisible, i int), modify f2 int invisible
show create table t1
select * from t1
create table t2 select * from t1
show create table t2
select * from t2 natural join t1
create table t2(a int /*!80023 INVISIBLE */, b int)
show create table t2
alter table t2 alter b set invisible
drop table if exists t1, t2
set sql_mode=default
CREATE TABLE a1(i INT) SECONDARY_ENGINE_ATTRIBUTE=''
CREATE TABLE a2(i INT) ENGINE_ATTRIBUTE='{"a":1}'
create table p1(a tinytext, b blob, c varchar(50), primary key (a(3),b(4)))
create table p2(a char(10) primary key, b text, unique key (b(5)))
create table au2(c char(10) not null, i int not null auto_increment, unique(c,i))
create view v2 as select 'p','p' union select 'k','s'
start transaction read only, with consistent snapshot
commit
start transaction with consistent snapshot, read write
commit
create table d(i int not null, j int)
insert into d values (default(i),1)
insert into d values (default,1)
insert into d values ('1a',1)
insert into d values (cast(1000 as char(3)),1)
insert into d(j) values (10E+0+'a')
create table f(a float, b float, c float)
insert into f values ( 0.314152e+1, 0.314152e+1, 0.314152e+1)
insert into f values (-0.314152e+1,-0.314152e+1,-0.314152e+1)
select 1.7e+309
select * from d where i like 'x' escape 'ab'
select all distinct i from d
create table y(y year(0))
select ~5, cast(~5 as signed), cast(0xb3 as signed), cast('18446744073709551616' as signed), cast('1x' as signed), cast(1e300 as signed), cast(-1.5 as unsigned)
select timediff(cast('2004-12-30 12:00:00' as time), '12:00:00')
set sql_mode='no_engine_substitution'
insert ignore into d values (-9223372036854775809,-1)
create table dt(d date, t datetime)
insert into dt values ('2004-1-2','2004-1-2'), ('2004-13-31','2004-13-31 00:00:00')
show warnings
select * from dt
select * from dt where d='x'
show local variables like 'sql_mode'
set session connection_memory_limit=1048576
alter table d rename to d
select cast(1/3 as float), cast(timestamp'2000-01-01 23:59:59.123456' as double)
select round(1.2345,2), 1/3*3, 2/3+1.23456789
set sql_mode=''
select a, b, c from f group by a order by b
drop view if exists v2, v3
drop table if exists a1, a2, a3, au, au2, d, dt, f, p1, p2, y
set sql_mode=default
