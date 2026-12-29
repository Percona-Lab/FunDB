set names utf8mb4 collate utf8mb4_0900_ai_ci
create table t1 (i int unsigned not null auto_increment primary key)
insert into t1 values (null),(null),(null),(null)
alter table t1 drop i, add i int unsigned not null auto_increment
select * from t1
alter table t1 drop i,add i int unsigned not null auto_increment, drop primary key, add primary key (i)
select * from t1
alter table t1 drop i, add i int unsigned not null auto_increment, auto_increment=10
select * from t1
create table t2(a int, b int, c int, key ab(a,b), unique bc(b,c))
insert into t2 values (3,2,1),(1,2,3)
alter table t2 drop b, add b int default 5
show create table t2
select * from t2 order by a
alter table t2 order by a desc, b
alter table t2 add column z int, order by c
alter table t2 add column d datetime not null
alter table t2 add dd date not null
alter table t2 add tm time not null
create table e(a int)
alter table e add d datetime not null
show create table e
alter table t2 drop c, add c int not null
show create table t2
alter table t2 drop a, drop b
show create table t2
create table if not exists t2(q int, w int) select a,a from t1
show warnings
create table if not exists e(x int, x int)
set sql_require_primary_key=1
create table np(a int)
create table np(a int primary key)
alter table np drop primary key
create table np2 as select 1 x
create table np2 (y int primary key) as select 1 x
create temporary table np3(a int)
alter table e add g int
set sql_require_primary_key=0
drop table if exists e, np, np2, np3, t1, t2
set sql_mode=default
create table t2(a int, b int, c int not null, key ab(a,b), unique bc(b,c), unique c(c), key z(c))
show create table t2
show index from t2
alter table t2 add unique q(a), add key b(b)
show create table t2
create table t3(a int, b int, c int not null)
create index a on t3(a)
create unique index b on t3(b)
create unique index c on t3(c)
show create table t3
alter table t3 modify b int not null
show create table t3
alter table t3 drop b, add primary key(a)
show create table t3
drop table if exists t2, t3
set sql_mode=default
create table t(a int, b varchar(20), c int not null, d varchar(20) not null, key a(a), key p(b(3)), unique up(b(3)), unique dp(d(2)), unique ab(a,b), fulltext f(b), key q(c), unique c(c), key fn((a+1)), unique ufn((c+1)), unique d(d), key z(a))
insert into t values(1,'x',1,'x'),(2,'y',2,'y')
update t set c=1,a=1,b='x',d='x' where a=2
insert into t(a,b,c,d) values (1,'x',5,'x')
drop table if exists t
set sql_mode=default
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
select least(cast('01-01-01' as date), '01-01-02'), greatest(cast('2001-01-01' as datetime), '2002-01-02')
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
set sql_generate_invisible_primary_key=1
create table t1(f1 int, f2 int)
show create table t1
show columns from t1
show keys from t1
insert into t1 values(1,2),(3,4)
select * from t1
select my_row_id,f1 from t1
create table t2(my_row_id int, a int)
create table t2(a int unique not null, b int auto_increment, key(b))
create table t2(a int, b int auto_increment, key(b))
create table t3 as select f1 from t1
select my_row_id,f1 from t3
create table t4 like t1
show create table t4
set show_gipk_in_create_table_and_information_schema=0
show create table t1
show columns from t1
show keys from t1
set show_gipk_in_create_table_and_information_schema=default
alter table t1 drop primary key
alter table t1 drop column my_row_id
alter table t1 drop column my_row_id, drop primary key
alter table t3 alter my_row_id set visible
select * from t3
alter table t4 modify my_row_id int
alter table t4 rename column my_row_id to x
alter table t4 add primary key(f1)
alter table t4 drop primary key, drop my_row_id, add primary key(f1)
show create table t4
create temporary table tt(a int)
show create table tt
create table t5(a int primary key)
show create table t5
create table t6(a int) partition by hash(a)
update t3 set my_row_id=9 where f1=1
insert into t3(my_row_id,f1) values(7,7)
select last_insert_id()
create table gg(a int)
show keys from gg
alter table gg drop primary key, add primary key (a)
drop index `primary` on gg
alter table gg drop primary key
set sql_generate_invisible_primary_key=off
alter table gg drop primary key, add primary key (a)
drop index `primary` on gg
alter table gg drop primary key
alter table gg drop column my_row_id
show create table gg
create table gh(a int primary key, b int, unique(b,a), key(a,b))
drop index `primary` on gh
show create table gh
select index_name, column_name, cardinality from information_schema.statistics where table_name='gh' order by 1,2
drop table if exists gg, gh, t1, t2, t3, t4, t5, t6, tt
set sql_mode=default
create table t1(a int)
create table t2(a int)
create table t3(a int)
lock tables t1 write
drop table t1
create table t9(a int)
select * from t2
lock tables t1 write
lock tables t2 write, t3 write
drop table t2
select * from t9
create table t2(a int)
drop table t3
select * from t2
unlock tables
select 'x'
lock tables t9 write
alter table t9 rename t8
select * from t8
insert into t8 values(1)
unlock tables
select * from t2
drop table if exists t1, t2, t3, t9
set sql_mode=default
