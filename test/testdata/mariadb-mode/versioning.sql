set time_zone='+00:00'
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
set time_zone='+00:00'
create or replace table t (id int primary key, a int, b varchar(10) without system versioning, key(a)) with system versioning
show create table t
set timestamp=unix_timestamp('2020-01-01 00:00:00')
insert into t values (1,10,'x'),(2,20,'y'),(3,30,'z')
set timestamp=unix_timestamp('2020-02-01 00:00:00')
update t set a=11 where id=1
update t set b='yy' where id=2
set timestamp=unix_timestamp('2020-03-01 00:00:00')
delete from t where id=3
select * from t
select *, row_start, row_end from t for system_time all order by id, row_end
select * from t for system_time as of '2020-01-15' order by id
select * from t for system_time as of timestamp'2020-02-15' order by id
select * from t for system_time as of '2020-02-01' + interval 1 month order by id
select * from t for system_time from '2020-01-01' to '2020-02-01' order by id
select * from t for system_time between '2020-01-01' and '2020-02-01' order by id,a
select * from t for system_time between '2020-02-01' and '2020-01-01' order by id,a
select count(*), min(a), max(a) from t for system_time all
select max(id) from t for system_time all
select * from t for system_time all where a=30
select * from t for system_time all where id=3
select id from t for system_time all where a>5 order by a limit 2
select x.id, x.a, y.a from t for system_time all as x left join t for system_time as of '2020-01-15' as y on x.id=y.id order by 1,2,3
select x.id, x.a, y.a from t x left join t for system_time as of '2020-01-15' y on x.id=y.id+1 order by 1,2,3
set timestamp=unix_timestamp('2020-04-01 00:00:00')
replace into t values (1,12,'r')
insert into t values (2,99,'q') on duplicate key update a=21
insert into t values (3,31,'zz')
select *, row_start, row_end from t for system_time all order by id, row_end
create or replace view v as select * from t
select * from v for system_time as of '2020-01-15' order by id
select * from (select * from t) for system_time as of '2020-01-15' as q order by id
with c as (select * from t) select * from c for system_time as of '2020-01-15' order by id
create or replace view v2 as select id, a from t for system_time as of '2020-01-15'
select * from v2 order by id
show create view v2
set system_versioning_asof='2020-01-15'
select * from t order by id
select * from v order by id
select @@system_versioning_asof
set system_versioning_asof=default
prepare p from 'select * from t for system_time as of ? where id=?'
set @a='2020-01-15', @b=1
execute p using @a,@b
delete history from t before system_time '2020-02-15'
select row_count()
select *, row_start, row_end from t for system_time all order by id, row_end
delete history from t
select *, row_start, row_end from t for system_time all order by id, row_end
truncate table t
alter table t add column c int
set system_versioning_alter_history=keep
alter table t add column c int default 5
select * from t order by id
alter table t drop system versioning
show create table t
alter table t drop system versioning
alter table t add system versioning
alter table t add system versioning
select id, row_start, row_end from t order by id
select * from t for system_time as of transaction 1
create or replace table n (a int)
select * from n for system_time all
create temporary table tt (a int) with system versioning
create or replace table e (id int, s timestamp(6) generated always as row start, e timestamp(6) generated always as row end, period for system_time(s,e), primary key(id,e), unique key(id)) with system versioning
show create table e
desc e
insert into e (id) values (1)
select * from e
update e set s='2001-01-01'
insert into e values (2,default,default)
insert into e values (3,'2001-01-01',default)
select table_name, table_type from information_schema.tables where table_schema=database() order by 1
select column_name, extra, is_generated, generation_expression, is_system_time_period_start, is_system_time_period_end from information_schema.columns where table_schema=database() order by table_name, ordinal_position
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table t (id int primary key, a int) with system versioning
create or replace view v1 as select * from t for system_time all
show create view v1
create or replace view v2 as select x.id from t for system_time as of timestamp '2020-01-01 00:00:00' x
show create view v2
create or replace view v3 as select x.id from t for system_time as of now() as x join t y on x.id=y.id
show create view v3
select * from v1
select * from v2
select * from v3
select view_definition from information_schema.views where table_schema=database() order by table_name
create or replace table n (id int)
create or replace view nv as select * from n
select * from nv for system_time all
select * from nv for system_time all q
select * from (select * from n) for system_time all q
select * from (select * from t for system_time all) for system_time as of now() q
select * from t for system_time all for update
update t for system_time all set a=1
update t, (select * from t for system_time all) q set t.a=1
delete from t for system_time all
create or replace table x1 (id int primary key, a int invisible, b int without system versioning invisible comment 'q') with system versioning comment 'zz'
show create table x1
show full columns from x1
create or replace table x2 (s timestamp(6) generated always as row start invisible comment 'st', e timestamp(6) as row end, id int primary key, period for system_time(s,e)) with system versioning
show create table x2
insert into x2 values (1)
insert into x2(id) values (2)
alter table x2 drop system versioning
show create table x2
alter table x2 drop column s, drop column e, drop system versioning, drop period for system_time
alter table x2 drop period for system_time
show create table x2
create or replace table x3 (a int with system versioning, b int)
show create table x3
create or replace table x4 (a int without system versioning, b int)
show create table x4
alter table x3 drop column row_start
create or replace table x5 (a int without system versioning) with system versioning
create or replace table x6 (a int, row_start int) with system versioning
create or replace table x7 (a int, s timestamp(6) as row start, e timestamp(6) as row end, period for system_time(s,e))
create or replace table x7 (a int, s timestamp(6) as row start, period for system_time(s,e)) with system versioning
create or replace table x7 (a int, s timestamp(6) as row start, e timestamp(6) as row end) with system versioning
create or replace table x7 (a int, s timestamp as row start, e timestamp(6) as row end, period for system_time(s,e)) with system versioning
create or replace table x7 (a int, s timestamp(6) as row start, e timestamp(6) as row end, period for system_time(e,s)) with system versioning
create or replace table x7 (a int, s timestamp(6) as row start, s2 timestamp(6) as row start, e timestamp(6) as row end, period for system_time(s,e)) with system versioning
create or replace table x7 (a int, period for system_time(s,e)) with system versioning
create or replace table x8 like t
show create table x8
create temporary table x9 like t
create or replace table y1 with system versioning as select 1 as a
select a from y1 for system_time all
create or replace table y2 as select * from t for system_time all
show create table y2
create or replace table y3 as select *, row_start from t
show create table y3
create or replace table y3 (a int) with system versioning
show tables
show full tables like 'x%'
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table t (id int primary key, a int) with system versioning
insert into t values (1,1)
select * from t for system_time as of now()
select * from t for system_time from now() - interval 1 day to now()
create or replace view v3 as select x.id from t for system_time as of now()+interval 1 second as x
show create view v3
select * from t for system_time as of curdate()
select * from t for system_time as of 20200101
select * from t for system_time as of a
select * from t for system_time as of rand()
select * from t for system_time as of @x
set @x=now(6)
select * from t for system_time as of @x
select * from t for system_time as of '2020-13-01'
show warnings
select * from t for system_time from '2020-13-01' to now()
select * from t for system_time as of null
select * from t for system_time as of 'abc'
select 1 from t a where exists (select 1 from t for system_time as of a.a b)
create procedure p1(x datetime(6)) begin select * from t for system_time as of x; select * from t for system_time all where id=1; end
call p1(now(6))
select * from t for system_time as of timestamp now(6)
select * from t for system_time as of timestamp'2030-01-01 00:00:00'
select * from t for system_time as of timestamp('2030-01-01 00:00:00')
select * from t for system_time all use index(primary)
select * from t for system_time all as t1 use index(primary), t as t2 where t1.id=t2.id
select t.a from t for system_time all natural join t as r
delete from t for system_time as of now()
select * from t for system_time as of now() for update
select * from t for system_time all lock in share mode
insert into t select id+1,a from t for system_time all
select a,count(*) from t for system_time all group by a
lock tables t read
select a from t for system_time all
unlock tables
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table t (id int primary key, a int) with system versioning
insert into t values (1,1)
create or replace table ex (id int primary key, a int, s timestamp(6) as row start, e timestamp(6) as row end, period for system_time(s,e)) with system versioning
set system_versioning_alter_history=keep
alter table ex drop system versioning, drop column s, drop column e, drop period for system_time
show create table ex
alter table ex add column s timestamp(6) as row start, add column e timestamp(6) as row end, add period for system_time(s,e), add system versioning
show create table ex
insert into ex(id,a) values (5,5),(6,6)
update ex set a=a+1
select id,a,e>now(6) from ex for system_time all order by id,a
alter table ex drop system versioning, drop column s, drop column e
show create table ex
alter table ex add column s timestamp(6) as row start, add column e timestamp(6) as row end, add period for system_time(s,e)
alter table ex add system versioning
alter table ex add column z int, add system versioning
alter table ex drop column id
alter table ex drop system versioning, add column zz int
show create table ex
alter table t change id id2 int
alter table t add column b int after id2, modify a bigint, add index (a)
show create table t
update t set a=5
select * from t for system_time all order by a
alter table t drop primary key
select * from t for system_time all order by a
update t set a=6
delete from t
select * from t for system_time all order by a
alter table t add primary key(id2)
alter table t drop column a
select * from t for system_time all order by b
alter table t drop index a
create index bi on t (b)
select id2 from t for system_time all where b is null
alter table t rename to t2, add column q int default 4
select * from t2 for system_time all order by b
alter table t2 engine=innodb
alter table t2 force
alter table t2 convert to character set utf8mb4
rename table t2 to t3
select count(*) from t3 for system_time all
create or replace table h (id int primary key, a int) with system versioning
set system_versioning_insert_history=1
insert into h (id,a,row_start,row_end) values (1,1,'2020-01-01','2020-02-01'),(1,2,'2020-02-01','2020-03-01'),(1,3,'2020-03-01','2106-02-07 06:28:15.999999')
insert into h (id,a,row_start,row_end) values (1,1,'2020-01-01','2020-02-01')
insert into h (id,a,row_start,row_end) values (1,1,'2020-03-01','2020-02-01')
insert into h (id,a,row_start) values (2,1,'2020-03-01')
insert into h (id,a,row_end) values (3,1,'2020-03-01')
insert into h (id,a,row_end) values (4,1,default)
insert ignore into h (id,a,row_start,row_end) values (1,9,'2020-01-01','2020-02-01')
replace into h (id,a,row_start,row_end) values (1,9,'2020-01-01','2020-02-01')
insert into h (id,a) values (5,5)
insert into h (id,a,row_start,row_end) select id+10,a,row_start,row_end from h for system_time all
select id,a,if(row_start<'2021-01-01',row_start,'x') s,if(row_end<'2021-01-01' or row_end>'2100-01-01',row_end,'x') e from h for system_time all order by id,a
update h set row_start='2020-01-01'
set system_versioning_insert_history=0
insert into h (id,a,row_start,row_end) values (7,1,'2020-01-01','2020-02-01')
set sql_mode=''
create or replace table ee (id int primary key, a int, s timestamp(6) as row start, e timestamp(6) as row end, period for system_time(s,e)) with system versioning
insert into ee values (1,1,'2020-01-01','2020-02-01'),(2,2,default,default)
show warnings
update ee set s='2020-01-01',a=3
show warnings
select id,a,s>'2021-01-01' from ee
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table h (id int primary key, a int) with system versioning
insert into h(id,a) values (1,1)
select row_start is null, row_end from h
select id, row_start is null from h
select id, row_start is null from h for system_time all
set system_versioning_insert_history=1
insert into h (id,a,row_end) values (4,1,default)
select id, row_start is null from h
insert into h (id,a,row_start) values (2,1,'2020-03-01')
select id, row_start is null from h
insert into h (zz) values (1)
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table t1 (id int primary key, a text, v text as (concat('v-', a)) virtual, key (v(10))) with system versioning
set timestamp= unix_timestamp('2001-01-01 00:00:00')
insert t1 (id, a) values (1, 'one')
delete from t1
select *, row_start,row_end from t1 for system_time all
insert t1 (id, a) values (1, 'two')
select *, row_start,row_end from t1 for system_time all
delete from t1
select *, row_start,row_end from t1 for system_time all
set timestamp= default
create or replace table t (a int) with system versioning
insert into t values (0), (1)
delete from t where a = 0
alter table t add check (a > 1)
alter table t add check (a > 0)
insert into t values (0)
set system_versioning_alter_history=keep
alter table t add check (a > 0)
insert into t values (0)
show create table t
create or replace table emp(id int primary key, name varchar(10)) with system versioning
create or replace table addr(id int primary key, ad varchar(10)) with system versioning
insert into emp values (1,'a')
insert into addr values (1,'x')
select * from emp natural join addr
select * from emp join addr using(id)
select * from emp natural join addr for system_time all
create or replace table t (a int) with system versioning
insert into t values (1), (2), (3)
delete from t where a<3
create or replace table t1 (x int) with system versioning
alter table t1 drop column `row_start`, drop column `row_end`, drop period for system_time, drop system versioning
alter table t1 drop period for system_time
alter table t1 drop column `row_start`, drop column `row_end`, drop system versioning
create or replace table t (a int) with system versioning
alter table t change column a a int without system versioning
alter table t change column a a int without system versioning, add b int
show create table t
alter table t change b b int without system versioning
alter table t modify a int with system versioning, change b b int without system versioning
show create table t
create or replace table t1 (a int, b int primary key) with system versioning
insert into t1 values (1,2)
delete from t1
alter table t1 drop column b
show create table t1
create or replace table t1 (a int, b int primary key, s timestamp(6) as row start, e timestamp(6) as row end, period for system_time(s,e)) with system versioning
alter table t1 drop column b
alter table t1 modify s timestamp(6) as row start
alter table t1 add period for system_time(s,e)
create or replace table t (a int)
alter table t drop period for system_time
alter table t modify a int without system versioning
create or replace table t1 (a int) with system versioning
create temporary table tt1 like t1
show create table tt1
create or replace table t3 (id int primary key, index(row_start)) with system versioning
create or replace table t3 (id int, primary key(id, row_end, row_end)) with system versioning
set system_versioning_alter_history=error
create or replace table t (a int not null) with system versioning
alter table t add primary key (a)
alter table t add unique key (a)
alter table t add key (a)
alter table t engine innodb
alter table t engine=innodb
alter table t comment 'x'
alter table t drop key a
alter table t rename column a to b
alter table t alter a set default 5
alter table t add z int
alter table t rename to tz
rename table tz to t
alter table t convert to character set latin1
alter table t auto_increment=5
alter table t algorithm=inplace
alter table t force
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table a(id int, h int invisible)
create or replace table b(id int, h int invisible)
insert into a(id,h) values (1,1),(2,2)
insert into b(id,h) values (1,1),(2,3)
select * from a natural join b
select * from a join b using(id,h)
create or replace table c(id int, s timestamp(6) as row start, e timestamp(6) as row end, period for system_time(s,e)) with system versioning
create or replace table d(id int, s timestamp(6) as row start, e timestamp(6) as row end, period for system_time(s,e)) with system versioning
insert into c(id) values (1)
insert into d(id) values (1)
select id from c natural join d
create or replace table f(id int) with system versioning
create or replace table g(id int) with system versioning
insert into f(id) values (1)
insert into g(id) values (1)
select id from f join g using(id,row_start)
select id from f join g using(id,row_end)
select * from (select id,row_end from f) x natural join g
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table t (a int, row_start timestamp(6) as row start invisible, row_end timestamp(6) as row end invisible, period for system_time (row_start, row_end)) with system versioning
insert into t values (1), (2)
update t set a=11 where a=1
set @ts1=now(6)
update t set a=22 where a=2
select * from t for system_time all order by a
delete history from t before system_time timestamp @ts1
select * from t for system_time all order by a
prepare stmt from 'delete history from t'
execute stmt
drop prepare stmt
select * from t for system_time all order by a
create or replace table t1 (i int, s timestamp(6) as row start, e timestamp(6) as row end, c varchar(8), period for system_time(s, e)) with system versioning
insert into t1 values (1, null, null, 'foo')
insert into t1 values (1, default, default, 'foo2')
insert into t1(i,s) values (1, null)
select i,c,s>'2020-01-01',e from t1
set time_zone='+00:00'
create or replace table t (a int, b int as (a+1), s timestamp(6) as row start, e timestamp(6) as row end, period for system_time(s,e)) with system versioning
insert into t values (1,1, '2022-01-01','2023-01-01'),(2,2, '2022-02-02','2023-02-02')
show warnings
insert into t (a) values (3),(4)
show warnings
set sql_mode=default, timestamp=default
create or replace table t1 (a int, s timestamp(6) as row start, e timestamp(6) as row end, period for system_time(s,e)) with system versioning
set system_versioning_insert_history=on
set timestamp=unix_timestamp('2010-10-10 10:10:10')
insert t1 (a,s,e) values (1,'2020-01-01',default),(3,default,'2020-03-03')
insert t1 (a,s,e) values (1,'2020-01-01',default)
insert t1 (a,s,e) values (3,default,'2020-03-03')
insert t1 (a,s,e) values (3,'2020-01-01',null),(4,null,'2020-01-01'),(4,null,null)
set timestamp=default
select * from t1 for system_time all order by a,s,e
create or replace table t1 (x int) with system versioning
create or replace table t2 (y int)
insert into t1 values (1)
insert into t2 values (1)
set system_versioning_asof= '1970-01-02 00:00:00'
select * from t1
delete t1, t2 from t1 join t2 where t1.x = t2.y
select * from t1 for system_time as of timestamp now(6)
insert into t1 values (1)
insert into t2 values (1)
update t1, t2 set x= 2, y= 2 where x = y
select * from t1 for system_time as of timestamp now(6)
replace t2 select x + 1 from t1
select * from t2
insert t2 select x + 2 from t1
select * from t2
insert t2 select x + 2 from (select x from t1) q
insert t2 values ((select count(*) from t1))
update t2 set y=100+(select count(*) from t1)
create or replace table t5 as select * from t1
select * from t5
select * from t2
create or replace view vw as select * from t1
select * from vw
insert into t2 select * from vw
set system_versioning_asof= '1991-11-11 11:11:11.1111119'
show variables like 'system_versioning_asof'
set time_zone='+03:00'
show variables like 'system_versioning_asof'
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table t1 (a int, s timestamp(6) as row start, e timestamp(6) as row end, period for system_time(s,e)) with system versioning
set system_versioning_insert_history=on
set timestamp=unix_timestamp('2010-10-10 10:10:10')
insert t1 (a,s,e) values (1,'2020-01-01',default)
insert t1 (a,s,e) values (3,default,'2020-03-03')
insert t1 (a,s,e) values (3,'2020-01-01',null)
insert t1 (a,s,e) values (4,null,'2020-01-01')
insert t1 (a,s,e) values (4,null,null)
insert t1 (a) values (4)
select * from t1 for system_time all order by a,s,e
set system_versioning_alter_history=keep
alter table t1 change column s asdf timestamp(6)
alter table t1 change column s asdf timestamp(6) as row start
alter table t1 modify s bigint unsigned
alter table t1 change column a s2 int
create or replace table g(a int, b int as (a+1))
insert into g values (1,2)
insert into g values (1,null)
insert into g values (1,default)
insert into g select 1,2
update g set b=5
set sql_mode=''
insert into g values (1,2)
insert into g select 1,2
update g set b=5
show warnings
select * from g
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table t (a int primary key, f text) with system versioning
insert into t values (1,'apple pie'),(2,'pear')
update t set f='orange' where a=1
set system_versioning_alter_history=keep
alter table t add fulltext key(f)
select * from t where match(f) against('orange')
select * from t for system_time all where match(f) against('apple')
update t set f='banana' where a=1
delete from t where a=2
select a,f from t for system_time all order by a,f
alter table t drop key f
