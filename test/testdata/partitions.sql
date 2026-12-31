create table t (a int) partition by hash(a) partitions 4
show create table t
drop table t
create table t (a int) partition by hash(a)
show create table t
drop table t
create table t (a int, b int) partition by hash(a+b) (partition x, partition y comment 'c' max_rows 10 min_rows 2, partition `z z`)
show create table t
select partition_name, subpartition_name, partition_ordinal_position, subpartition_ordinal_position, partition_method, subpartition_method, partition_expression, subpartition_expression, partition_description, table_rows, partition_comment from information_schema.partitions where table_schema = database() and table_name = 't' order by partition_ordinal_position, subpartition_ordinal_position
drop table t
create table t (a int primary key, b varchar(20)) partition by key() partitions 3
show create table t
drop table t
create table t (a int, b varchar(20)) partition by linear key algorithm=1 (a,b) partitions 5
show create table t
drop table t
create table t (a int, b varchar(20)) partition by linear key algorithm=2 (a,b) partitions 5
show create table t
drop table t
create table t (a int, b date) partition by linear hash(year(b)) partitions 6
show create table t
drop table t
create table t (a int, b date) partition by range(to_days(b)) (partition p0 values less than (to_days('2020-01-01')), partition p1 values less than (737821), partition pm values less than maxvalue)
show create table t
select partition_name, partition_method, partition_expression, partition_description from information_schema.partitions where table_schema = database() and table_name = 't' order by partition_ordinal_position, subpartition_ordinal_position
drop table t
create table t (a int) partition by range(a) (partition p0 values less than (10-5) engine=innodb, partition p1 values less than (maxvalue) engine innodb)
show create table t
drop table t
create table t (a int) partition by list(a) (partition p0 values in (1,2,null,-3), partition p1 values in (5+5))
show create table t
select partition_name, partition_method, partition_expression, partition_description from information_schema.partitions where table_schema = database() and table_name = 't' order by partition_ordinal_position, subpartition_ordinal_position
insert into t values (1),(null),(10),(-3)
insert into t values (4)
insert into t values (1),(4)
insert ignore into t values (1),(4)
show warnings
update t set a = 4 where a = 10
update ignore t set a = 4 where a = 10
show warnings
replace into t values (4)
select a from t partition(p0) order by a
select a from t partition(p1)
drop table t
create table t (a int, b varchar(10), c date) partition by range columns(b,c) (partition p0 values less than ('a','2020-01-01'), partition p1 values less than ('b',maxvalue), partition p2 values less than (maxvalue,maxvalue))
show create table t
select partition_name, partition_method, partition_expression, partition_description from information_schema.partitions where table_schema = database() and table_name = 't' order by partition_ordinal_position, subpartition_ordinal_position
insert into t values (1,'a','2019-01-01'),(2,'a','2020-01-01'),(3,'b','2021-01-01'),(4,'c',null),(5,null,null),(6,'A','2019-12-31')
select a from t partition(p0) order by a
select a from t partition(p1) order by a
select a from t partition(p2) order by a
drop table t
create table t (a int, b varchar(10)) partition by list columns(a,b) (partition p0 values in ((1,'x'),(2,null)), partition p1 values in ((null,null),(3,'it''s')))
show create table t
select partition_name, partition_method, partition_expression, partition_description from information_schema.partitions where table_schema = database() and table_name = 't' order by partition_ordinal_position, subpartition_ordinal_position
insert into t values (1,'X'),(2,null),(null,null),(3,'it''s')
insert into t values (1,'y')
select * from t partition(p1) order by a
drop table t
create table t (a int, d datetime(3), t time, e decimal(5,2), v varbinary(5)) partition by range columns(d) (partition p0 values less than ('2020-01-01 10:00:00'), partition p1 values less than ('2021-01-01'))
create table t (a int, d datetime(3)) partition by range columns(d) (partition p0 values less than ('2020-01-01 10:00:00'), partition p1 values less than ('2021-01-01'))
show create table t
drop table t
create table t (v varbinary(5)) partition by list columns(v) (partition p0 values in ('a',x'00ff'), partition p1 values in (0x41))
show create table t
drop table t
create table t (v char(5), n int) partition by list columns(v) (partition p0 values in ('a','b '), partition p1 values in ('ü',''))
show create table t
drop table t
create table t (a int, b int) partition by range(a) subpartition by hash(b) subpartitions 2 (partition p0 values less than (10), partition p1 values less than (20))
show create table t
select partition_name, subpartition_name, partition_ordinal_position, subpartition_ordinal_position, partition_method, subpartition_method, partition_expression, subpartition_expression, partition_description, table_rows from information_schema.partitions where table_schema = database() and table_name = 't' order by partition_ordinal_position, subpartition_ordinal_position
insert into t values (1,1),(1,2),(11,3),(11,4)
select * from t partition(p0) order by b
select * from t partition(p0sp1) order by b
select * from t partition(p0sp0,P1) order by b
select * from t partition(p0,p0sp1,p0) order by b
insert into t partition(p0) values (11,1)
insert into t partition(p1sp1) values (11,1)
insert into t partition(p1sp1) values (11,2)
drop table t
create table t (a int, b int) partition by range(a) subpartition by key(b) (partition p0 values less than (10) (subpartition s0, subpartition s1 comment 'c'), partition p1 values less than (20) (subpartition s2, subpartition s3))
show create table t
drop table t
create table t (a int, b int) partition by list(a) subpartition by linear key algorithm=1 (b) subpartitions 3 (partition p0 values in (10), partition p1 values in (20))
show create table t
drop table t
create table t (a int, b int) partition by range(a) subpartition by linear hash(b+1) (partition p0 values less than (10))
show create table t
drop table t
create table t (a int, b int, c varchar(10), d date, e enum('a','b'), f text, g float, h decimal(10,2), i datetime, j timestamp, k time, l bit(3), m json, y year, u int unsigned)
alter table t partition by hash(c)
alter table t partition by hash(g)
alter table t partition by hash(h)
alter table t partition by hash(d)
alter table t partition by hash(e)
alter table t partition by hash(x)
alter table t partition by hash(1)
alter table t partition by hash(a+1.5)
alter table t partition by hash(a/2)
alter table t partition by hash(a div 2)
alter table t partition by hash(a*2-1)
alter table t partition by hash(a|1)
alter table t partition by hash(a<<1)
alter table t partition by hash(-a)
alter table t partition by hash(a mod 5)
alter table t partition by hash(a > 5)
alter table t partition by hash(a = 1 and b = 2)
alter table t partition by hash(a in (1,2))
alter table t partition by hash(if(a,1,2))
alter table t partition by hash(case a when 1 then 1 else 2 end)
alter table t partition by hash(ifnull(a,0))
alter table t partition by hash(coalesce(a,0))
alter table t partition by hash(cast(a as signed))
alter table t partition by hash(abs(a))
alter table t partition by hash(floor(a))
alter table t partition by hash(ceiling(h))
alter table t partition by hash(floor(h))
alter table t partition by hash(floor(g))
alter table t partition by hash(mod(a,3))
alter table t partition by hash(to_days(d))
alter table t partition by hash(to_days(c))
alter table t partition by hash(to_days(j))
alter table t partition by hash(to_seconds(i))
alter table t partition by hash(day(i))
alter table t partition by hash(dayofmonth(d))
alter table t partition by hash(dayofweek(d))
alter table t partition by hash(dayofyear(d))
alter table t partition by hash(weekday(d))
alter table t partition by hash(week(d))
alter table t partition by hash(yearweek(d))
alter table t partition by hash(quarter(d))
alter table t partition by hash(month(i))
alter table t partition by hash(year(i))
alter table t partition by hash(hour(k))
alter table t partition by hash(minute(k))
alter table t partition by hash(second(i))
alter table t partition by hash(microsecond(i))
alter table t partition by hash(time_to_sec(k))
alter table t partition by hash(hour(d))
alter table t partition by hash(datediff(d,'2020-01-01'))
alter table t partition by hash(extract(year from d))
alter table t partition by hash(extract(week from d))
alter table t partition by hash(extract(hour from k))
alter table t partition by hash(extract(day_hour from i))
alter table t partition by hash(unix_timestamp(j))
alter table t partition by hash(unix_timestamp(i))
alter table t partition by hash(unix_timestamp())
alter table t partition by hash(rand())
alter table t partition by hash(length(c))
alter table t partition by hash(ascii(c))
alter table t partition by hash(crc32(c))
alter table t partition by hash(sign(a))
alter table t partition by hash(greatest(a,b))
alter table t partition by hash(y)
alter table t partition by hash(l)
alter table t partition by hash(l+0)
alter table t partition by hash((select 1))
alter table t partition by hash(sum(a))
alter table t partition by hash(@x)
alter table t partition by hash(year(now()))
alter table t partition by hash(default(a))
alter table t partition by hash(isnull(a))
alter table t partition by hash(a is null)
alter table t partition by hash(not a)
alter table t partition by hash(nofunc(a))
alter table t partition by key(f)
alter table t partition by key(m)
alter table t partition by key(x)
alter table t partition by key(a,a)
alter table t partition by key(a,A,b)
alter table t partition by key(c,d,e,g,h,i,j,k,l,y)
show create table t
alter table t partition by range columns(e) (partition p values less than ('a'))
alter table t partition by range columns(f) (partition p values less than ('a'))
alter table t partition by range columns(g) (partition p values less than (1))
alter table t partition by range columns(h) (partition p values less than (1))
alter table t partition by range columns(j) (partition p values less than ('2020-01-01'))
alter table t partition by range columns(k) (partition p values less than ('10:00:00'))
alter table t partition by range columns(l) (partition p values less than (1))
alter table t partition by range columns(y) (partition p values less than (2020))
alter table t partition by range columns(x) (partition p values less than (2020))
alter table t partition by range columns(a,a) (partition p values less than (1,2))
alter table t partition by range columns(a) (partition p values less than ('1'))
alter table t partition by range columns(a) (partition p values less than (1.5))
alter table t partition by range columns(a) (partition p values less than (99999999999))
alter table t partition by range columns(c) (partition p values less than (1))
alter table t partition by range columns(c) (partition p values less than ('more than ten characters'))
alter table t partition by range columns(d) (partition p values less than (20200101))
alter table t partition by range columns(d) (partition p values less than ('never'))
alter table t partition by range columns(d) (partition p values less than ('2020-02-30'))
alter table t partition by range columns(d) (partition p values less than ('2020-01-01 10:00:00'))
alter table t partition by range columns(d) (partition p values less than (date'2020-01-01'))
show create table t
alter table t partition by range columns(a) (partition p values less than (null))
alter table t partition by range columns(a) (partition p values less than (1,2))
alter table t partition by range columns(a,b) (partition p values less than (1))
alter table t partition by range columns(a) (partition p values less than (5), partition q values less than (5))
alter table t partition by range columns(a) (partition p values less than (maxvalue), partition q values less than (5))
alter table t partition by range columns(a) (partition p values less than (maxvalue), partition q values less than (maxvalue))
alter table t partition by range columns(a) (partition p values less than (b))
alter table t partition by range columns(a) (partition p values less than (1+1))
alter table t partition by range columns(d) (partition p values less than (now()))
alter table t partition by range columns(a) (partition p values less than (rand()))
alter table t partition by range columns(a+1) (partition p values less than (1))
alter table t partition by range(a) (partition p values less than (null))
alter table t partition by range(a) (partition p values less than ('1'))
alter table t partition by range(a) (partition p values less than (1.5))
alter table t partition by range(a) (partition p values less than (1,2))
alter table t partition by range(a) (partition p values less than (5), partition q values less than (5))
alter table t partition by range(a) (partition p values less than (5), partition q values less than (4))
alter table t partition by range(a) (partition p values less than maxvalue, partition q values less than (4))
alter table t partition by range(a) (partition p values less than maxvalue, partition q values less than maxvalue)
alter table t partition by range(a) (partition p values less than (b))
alter table t partition by range(a) (partition p values less than (99999999999999999999))
alter table t partition by range(a) (partition p values less than (18446744073709551615))
alter table t partition by range(u) (partition p values less than (-1))
alter table t partition by range(u) (partition p values less than (0))
alter table t partition by range(u) (partition p values less than (18446744073709551615))
show create table t
alter table t partition by range(a)
alter table t partition by range(a) partitions 2
alter table t partition by range(a) partitions 2 (partition p values less than (1))
alter table t partition by range(a) (partition p, partition q)
alter table t partition by range(a) (partition p values in (1))
alter table t partition by list(a) (partition p values less than (1))
alter table t partition by list(a) (partition p)
alter table t partition by hash(a) (partition p values in (1))
alter table t partition by hash(a) (partition p values less than (1))
alter table t partition by hash(a) partitions 3 (partition p, partition q)
alter table t partition by hash(a) partitions 0
alter table t partition by hash(a) partitions 8193
alter table t partition by hash(a) (partition p, partition P)
alter table t partition by hash(a) (partition p, partition ` `)
alter table t partition by hash(a) (partition p, partition `x `)
alter table t partition by hash(a) (partition p engine=innodb, partition q)
alter table t partition by hash(a) (partition p engine=myisam)
alter table t partition by hash(a) (partition p engine=nothing)
alter table t partition by list(a) (partition p values in (1,2), partition q values in (2))
alter table t partition by list(a) (partition p values in (1,1))
alter table t partition by list(a) (partition p values in (null), partition q values in (null))
alter table t partition by list(a) (partition p values in ((1,2)))
alter table t partition by list(a) (partition p values in (maxvalue))
alter table t partition by list(a) (partition p values in ('a'))
alter table t partition by list(a) (partition p values in (b))
alter table t partition by list(a) (partition p values in ())
alter table t partition by list(u) (partition p values in (-1))
alter table t partition by list columns(a) (partition p values in ((1)))
alter table t partition by list columns(a,b) (partition p values in (1,2))
alter table t partition by list columns(a,b) (partition p values in ((1,2),(1,2)))
alter table t partition by list columns(a,b) (partition p values in ((1,2),(1,2,3)))
alter table t partition by list columns(c) (partition p values in ('a','A'))
alter table t partition by list columns(c) (partition p values in ('a','b'), partition q values in ('B'))
alter table t partition by list columns(d) (partition p values in ('2020-01-01','20200101'))
alter table t partition by list columns(a) (partition p values in (maxvalue))
alter table t partition by hash(a) subpartition by hash(b)
alter table t partition by key(a) subpartition by hash(b) subpartitions 2
alter table t partition by range(a) subpartition by range(b) (partition p values less than (1))
alter table t partition by range(a) subpartition by hash(b) subpartitions 0 (partition p values less than (1))
alter table t partition by range(a) subpartition by hash(b) (partition p values less than (1) (subpartition s1, subpartition s2), partition q values less than (2))
alter table t partition by range(a) subpartition by hash(b) (partition p values less than (1) (subpartition s1, subpartition s2), partition q values less than (2) (subpartition s3))
alter table t partition by range(a) subpartition by hash(b) (partition p values less than (1) (subpartition s1, subpartition s1))
alter table t partition by range(a) subpartition by hash(b) (partition p values less than (1) (subpartition p, subpartition s1))
alter table t partition by range(a) subpartition by hash(b) subpartitions 3 (partition p values less than (1) (subpartition s, subpartition s1))
alter table t partition by range(a) (partition p values less than (1) (subpartition s, subpartition s1))
alter table t partition by range(a) subpartition by hash(1) subpartitions 3 (partition p values less than (1))
alter table t partition by range(a) subpartition by hash(b) subpartitions 5000 (partition p values less than (1), partition q values less than (2))
alter table t partition by range(a) subpartition by key(x) subpartitions 3 (partition p values less than (1))
alter table t partition by range(a) subpartition by key() subpartitions 3 (partition p values less than (1))
alter table t partition by key()
show create table t
drop table t
create table t (a int, b int, primary key (a)) partition by hash(b)
create table t (a int, b int, primary key (a)) partition by key(b)
create table t (a int, b int, unique (a)) partition by hash(b)
create table t (a int, b int, primary key (a,b), unique (a)) partition by hash(b)
create table t (a int, b int, primary key (a)) partition by range columns(a,b) (partition p values less than (1,1))
create table t (a int, b int, primary key (a)) partition by range(a) subpartition by hash(b) (partition p values less than (1))
create table t (a varchar(10), b int, primary key (a(5),b)) partition by key(a)
create table t (a varchar(10), b int, primary key (a(5),b)) partition by key()
create table t (a int, b int, unique (b)) partition by key()
create table t (a int not null, b int not null, unique (b)) partition by key() partitions 2
show create table t
drop table t
create table t (a int, fulltext(b), b text) partition by hash(a)
create table t (a int, b int, foreign key (a) references t(b)) partition by hash(a)
create temporary table t (a int) partition by hash(a)
create table t (a int, b int as (a+1), c int as (a+2) stored) partition by hash(b) partitions 3
insert into t(a) values (1),(2),(3)
select a from t partition (p0)
show create table t
drop table t
create table t (a int, b int as (a+1), c int as (a+2) stored) partition by hash(c) partitions 3
insert into t(a) values (1),(2),(3)
select a from t partition (p0)
drop table t
create table t (`a b` int, `select` int) partition by hash(`a b`+`select`) partitions 2
show create table t
drop table t
create table t (`a b` int, `select` int) partition by key(`a b`,`select`) partitions 2
show create table t
drop table t
create table t (`a b` int, `select` int) partition by list columns(`a b`,`select`) (partition `x``y` values in ((1,1)))
show create table t
create table u like t
show create table u
drop table t, u
create table t (a int primary key) partition by hash(a) partitions 4 as select 1 a union select 5 union select 2
show create table t
select * from t partition(p1) order by a
select * from t partition(p1,p2) where a > 1 order by a
select * from t partition(px)
select * from t partition(p1,px)
create table n (a int)
select * from n partition(p0)
insert into n partition(p0) values (1)
select x.a from t partition(p1) x join t partition(p1,p2) y on x.a=y.a order by 1
delete from t partition(p2) where a > 0
select * from t order by a
update t partition(p1) set a = 9 where a = 5
update t partition(p1) set a = 10 where a = 9
insert into t partition(p2) values (3)
insert into t partition(p2) values (2),(3)
insert ignore into t partition(p2) values (2),(3)
show warnings
insert into t partition(p2) select a+4 from t where a=2
replace into t partition(p2) values (2)
replace into t partition(p2) values (1)
delete t from t partition(p2), n where t.a = 2
update t partition(p2), n set t.a = 1
insert into n values (1)
update t partition(p2), n set t.a = 1
truncate table t
select count(*) from t
drop table t, n
drop table if exists t
create table t (a timestamp not null) partition by hash(a+0) partitions 2
create table t (a timestamp not null) partition by range(abs(a)) (partition p values less than maxvalue)
create table t (a timestamp not null) partition by hash(unix_timestamp(a) + a) partitions 2
create table t (d time) partition by range columns(d) (partition p0 values less than ('2000-01-01'))
create table t (a varchar(769)) partition by key(a)
create table t (a varchar(766), b varchar(10)) partition by key(a,b)
create table t (a varchar(760), b varchar(9)) partition by list columns(a,b) (partition p0 values in (('a','b')))
create table t (a int) partition by hash(from_days(a))
create table t (a date) partition by hash(from_days(a))
create table t (a int) partition by hash(extract(hour from convert_tz(a,'+00:00','+01:00')))
create table t (a int) partition by hash(x.a)
create table t (a int) partition by hash(t.a)
drop table t
create table t (a int) partition by list(a) subpartition by hash(a) subpartitions 2 (partition p1 values in (1) comment 'one' (subpartition a comment 'two', subpartition b), partition p2 values in (2) comment 'three')
show create table t
select partition_name, subpartition_name, partition_comment from information_schema.partitions where table_name = 't' and table_schema = database()
drop table t
create table t (a datetime) partition by range(to_seconds(a)) (partition p values less than maxvalue)
show create table t
drop table t
create table t (a int primary key, b int) partition by hash(a) partitions 2
insert into t values (1,1),(2,2),(3,3),(4,4)
create view v as select a, b from t partition (p0) where b < 100
create view w as select * from v
create table u (x int primary key, y int)
insert into u values (1,1),(2,2),(3,3),(4,4)
create view j as select t.a, t.b, u.x, u.y from t partition (p1) join u on u.x = t.a
select * from j order by a
update j set b = 50
update w set b = b + 1
select * from t order by a
insert into v values (7,7)
insert into w values (7,7)
insert into v values (8,8)
insert into j (a,b) values (8,9)
insert into j (a,b) values (9,9)
update w set a = 9 where a = 8
replace into w values (8, 1)
replace into w values (9, 1)
insert into w values (8,2) on duplicate key update b = 77
delete from w where a > 5
select * from t order by a
delete from v
select * from t order by a
update t x join t y using (a) set x.b = 1, y.a = 5
update t x join t y using (a) set x.b = 1, y.b = 1
drop view j, w, v
drop table t, u
