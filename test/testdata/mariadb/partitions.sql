create table t (a int, b int, key(b)) partition by range(a) (partition p0 values less than (10), partition p1 values less than (20), partition p2 values less than (30))
insert into t values (1,1),(11,2),(21,3)
alter table t convert partition p0 to table x
show create table x
show create table t
select * from x
alter table t convert partition nope to table y
alter table t convert partition p1 to table x
alter table t convert partition p1, p2 to table x
alter table t convert table x to partition p3 values less than (5)
alter table t convert table x to partition p3 values less than (40)
alter table t convert table x to partition p3 values less than (40) without validation
show create table t
select * from t
select * from t partition(p3)
show tables like 'x'
create table y (a int, b int)
alter table t convert table y to partition p4 values less than (50)
drop table y
create table y (a int, b int, key(b))
insert into y values (45,1)
alter table t convert table y to partition p4 values less than (50) with validation
alter table t convert table y to partition p4
alter table t convert table y to partition p5 values in (50)
alter table t convert partition p1 to table y, add column c int
alter table t convert partition p1 to table y
alter table t convert partition p2 to table y
alter table t convert partition p3 to table z
alter table t convert partition p4 to table w
show create table t
alter table y convert partition p2 to table yy
drop table if exists t, x, y, z, w
create table t (a int, b int) partition by hash(a) partitions 2
alter table t convert partition p0 to table x
create table x (a int, b int)
alter table t convert table x to partition p2
drop table t
create table t (a int, b int) partition by list(a) (partition p0 values in (1), partition p1 default)
insert into t values (1,1),(2,2),(3,3)
alter table t convert partition p1 to table y
insert into x values (5,5)
alter table t convert table x to partition p2 values in (5)
create table x (a int, b int)
insert into x values (6,6)
alter table t convert table x to partition p3 default
select * from t partition(p3)
drop table if exists t, x, y
create table t (a int, b int) partition by range(a) subpartition by hash(b) subpartitions 2 (partition p0 values less than (10), partition p1 values less than (20))
alter table t convert partition p0 to table x
alter table t convert partition p0sp0 to table x
drop table t
create table t (a int) partition by key algorithm=mysql55 (a) partitions 2
show create table t
alter table t partition by key algorithm=mysql51 (a) partitions 2
show create table t
show create table t
drop table t
show create table t
drop table t
create table t (a int auto_increment primary key, b varchar(10), c int default 7, key kb (b)) partition by range(a) (partition p0 values less than (10), partition p1 values less than (maxvalue))
insert into t(b) values ('one'),('two')
alter table t reorganize partition p1 into (partition p1 values less than (100))
alter table t convert partition p0 to table x
insert into t(b) values ('three')
select * from t
select * from x
show create table x
alter table x add column d int
alter table t convert table x to partition p2 values less than (1000)
alter table x drop column d
update x set a = a + 500
alter table t convert table x to partition p2 values less than (1000)
insert into t(b) values ('four')
select * from t order by a
select * from t where b = 'one'
alter table t add column d int default 9, drop column c
select * from t order by a
alter table t convert partition p2 to table x
select * from x order by a
drop table t, x
create table t (a int, b int) partition by list(a) (partition p0 values in (1), partition p1 default)
insert into t values (1,1),(2,2),(3,3),(null,4)
select * from t partition(p1) order by a
delete from t where a = 2 or a is null
alter table t add partition (partition p2 values in (2,null))
insert into t values (2,2),(null,4)
select * from t partition(p1)
select * from t partition(p2) order by a
alter table t add partition (partition p3 default)
alter table t reorganize partition p1 into (partition p4 values in (3), partition p5 default)
select * from t partition(p4)
insert into t values (9,9)
show create table t
alter table t reorganize partition p5 into (partition p6 values in (9))
alter table t drop partition p6
insert into t values (9,9)
drop table t
create table t (a int, b varchar(10)) partition by list columns(a,b) (partition p0 values in ((1,'x'),(2,'y')), partition p1 default)
insert into t values (1,'x'),(2,'x'),(2,'y')
select * from t partition(p0) order by a
show create table t
select * from t where a = 2 and b = 'x'
drop table t
