create table r (a int primary key, b varchar(20), key(b)) partition by range(a) (partition p0 values less than (10), partition p1 values less than (20))
insert into r values (1,'x'),(5,'y'),(11,'x'),(19,'z')
alter table r add partition (partition p2 values less than (15))
alter table r add partition (partition p1 values less than (30))
alter table r add partition (partition p2 values less than (30))
insert into r values (25,'w')
alter table r add partition (partition pm values less than maxvalue comment 'rest')
insert into r values (125,'w')
show create table r
alter table r add partition (partition p3 values less than (1000))
alter table r add partition partitions 2
alter table r add partition
alter table r add partition (partition p3 values in (1))
alter table r add partition (partition p3)
alter table r reorganize partition pm into (partition p3 values less than (100), partition pm values less than maxvalue)
show create table r
analyze table r
select partition_name, partition_description, table_rows from information_schema.partitions where table_schema = database() and table_name = 'r' order by partition_ordinal_position, subpartition_ordinal_position
select * from r partition(pm)
select * from r where b = 'w' order by a
alter table r reorganize partition p0,p1 into (partition p01 values less than (20))
alter table r reorganize partition p01,p3 into (partition p9 values less than (100))
alter table r reorganize partition p2 into (partition p2 values less than (25))
alter table r reorganize partition p2 into (partition p2a values less than (22), partition p2b values less than (29))
alter table r reorganize partition p2 into (partition p2a values less than (22), partition p2b values less than (30))
alter table r reorganize partition px into (partition p2a values less than (22))
alter table r reorganize partition p2a into (partition p2b values less than (22))
alter table r reorganize partition p2a into (partition p2a values less than (22), partition p2a values less than (23))
alter table r reorganize partition p2a,p2b into (partition p2 values less than (30))
alter table r reorganize partition p2,p2 into (partition p2 values less than (30))
alter table r reorganize partition
show create table r
select * from r order by a
select * from r partition(p01) order by b
alter table r drop partition px
alter table r drop partition p01,px
alter table r drop partition p01
alter table r drop partition p01
select * from r order by a
insert into r values (3,'low')
select * from r partition(p2) order by a
alter table r truncate partition p2
select * from r order by a
alter table r truncate partition p2, nope
alter table r truncate partition all
select count(*) from r
alter table r drop partition p2,p3,pm
alter table r drop partition p2,p3
show create table r
alter table r drop partition pm
alter table r coalesce partition 1
alter table r add partition partitions 1
alter table r rebuild partition pm
alter table r rebuild partition all
alter table r rebuild partition px
alter table r analyze partition pm
alter table r analyze partition all
alter table r analyze partition px
alter table r check partition pm
alter table r check partition all
alter table r optimize partition pm
alter table r optimize partition all
alter table r repair partition pm
alter table r repair partition all
analyze table r
check table r
alter table r remove partitioning
show create table r
alter table r remove partitioning
alter table r add partition (partition p3 values less than (1000))
alter table r drop partition p3
alter table r truncate partition p3
alter table r reorganize partition p3 into (partition p2 values less than (30))
alter table r coalesce partition 1
alter table r rebuild partition p3
alter table r analyze partition p3
alter table r check partition p3
alter table r optimize partition p3
alter table r exchange partition p3 with table r
drop table r
create table l (a int, b int, key(b)) partition by list(a) (partition p0 values in (1,2,3), partition p1 values in (4,5,null))
insert into l values (1,1),(2,2),(3,3),(4,4),(5,5),(null,6)
alter table l add partition (partition p2 values in (3))
alter table l add partition (partition p2 values in (6,7), partition p3 values in (8))
alter table l add partition (partition p4 values less than (8))
alter table l reorganize partition p0 into (partition n0 values in (1), partition n1 values in (2))
alter table l reorganize partition p0 into (partition n0 values in (1), partition n1 values in (2,3,33))
alter table l reorganize partition n0,p1 into (partition n0 values in (1,4,5,null))
alter table l reorganize partition n0,n1 into (partition n0 values in (1,4,5,null,2,3,33))
show create table l
select * from l partition(n0) order by b
alter table l reorganize partition n0 into (partition n0 values in (1,4,5,2))
select * from l order by b
alter table l drop partition n0
select * from l order by b
drop table l
create table h (a int primary key, b int, unique(b,a)) partition by hash(a) partitions 4
insert into h values (1,1),(2,2),(3,3),(4,4),(5,5),(6,6),(7,7),(8,8)
alter table h add partition partitions 2
show create table h
select * from h partition(p5)
analyze table h
select partition_name, table_rows from information_schema.partitions where table_schema = database() and table_name = 'h' order by partition_ordinal_position, subpartition_ordinal_position
alter table h coalesce partition 3
select * from h partition(p0) order by a
alter table h coalesce partition 3
alter table h coalesce partition 0
alter table h add partition (partition px)
show create table h
alter table h add partition (partition py, partition pz)
alter table h add partition (partition pz)
alter table h drop partition px
alter table h reorganize partition p0 into (partition q0)
alter table h reorganize partition p0 into (partition q0, partition q1)
show create table h
alter table h reorganize partition q0,p1 into (partition q0)
alter table h truncate partition p1
select * from h order by a
alter table h partition by key(a) partitions 3
select count(*) from h
alter table h add partition partitions 0
alter table h add partition partitions 9000
alter table h partition by linear hash(a) partitions 3
alter table h add partition partitions 2
select a from h partition(p4)
alter table h coalesce partition 1
select a from h partition(p1) order by a
drop table h
create table s (a int, b int) partition by range(a) subpartition by hash(b) subpartitions 2 (partition p0 values less than (10), partition p1 values less than (20))
insert into s values (1,1),(1,2),(11,1),(11,2),(12,3)
alter table s add partition (partition p2 values less than (30))
alter table s add partition (partition p3 values less than (40) (subpartition x1, subpartition x2))
alter table s add partition (partition p4 values less than (50) (subpartition y1, subpartition y2, subpartition y3))
show create table s
alter table s drop partition p0sp0
alter table s truncate partition p0sp0
select * from s order by a, b
alter table s truncate partition p1
select * from s order by a, b
alter table s reorganize partition p0,p1 into (partition p01 values less than (20))
show create table s
select * from s partition(p01sp1)
alter table s coalesce partition 1
drop table s
create table t (a int not null, b int, c varchar(10) not null, primary key (a,c)) partition by range columns(a) (partition p0 values less than (10), partition p1 values less than (maxvalue))
insert into t values (1,1,'a'),(2,2,'b'),(20,20,'c')
alter table t drop column a
alter table t rename column a to x
alter table t change a x int not null
alter table t modify a bigint not null
alter table t modify a varchar(10) not null
alter table t modify a varchar(10) not null, partition by key(a)
show create table t
alter table t modify a int not null, partition by hash(a) partitions 2
alter table t add column d int default 5, add key(d)
alter table t drop column b
alter table t add unique (c)
alter table t add unique u (c, a)
alter table t drop primary key
show create table t
alter table t add primary key (c)
alter table t add primary key (c,a)
alter table t engine=innodb
alter table t auto_increment=5
alter table t comment 'hello'
alter table t add column e int auto_increment unique
alter table t add fulltext(c)
create fulltext index f on t(c)
create unique index u2 on t(c)
create index u3 on t(c)
alter table t add foreign key (a) references t(a)
show create table t
select * from t order by a
alter table t drop column a, remove partitioning
alter table t remove partitioning, drop primary key, drop key u
alter table t add partition partitions 1, add column z int
alter table t partition by hash(a) partitions 2, add column z int
alter table t add column z int partition by hash(z) partitions 2
show create table t
drop table t
create table par (id int primary key)
create table kid (id int primary key, p int, foreign key (p) references par(id))
alter table par partition by hash(id)
alter table kid partition by hash(id)
drop table kid, par
create table e (a int primary key, b varchar(10), key(b)) partition by range(a) (partition p0 values less than (10), partition p1 values less than (20))
insert into e values (1,'one'),(11,'eleven')
create table x like e
alter table x remove partitioning
insert into x values (2,'two'),(3,'three')
alter table e exchange partition p0 with table x
select * from e order by a
select * from x
select * from e where b = 'two'
select * from x where b = 'one'
insert into x values (15,'fifteen')
alter table e exchange partition p0 with table x
alter table e exchange partition p0 with table x with validation
alter table e exchange partition p0 with table x without validation
select * from e partition(p0) order by a
select * from e where a = 15
alter table e check partition p0
alter table e rebuild partition p0
select * from e order by a
alter table e exchange partition px with table x
alter table e exchange partition p0 with table nope
alter table e exchange partition p0 with table e
create temporary table tm (a int primary key, b varchar(10), key(b))
alter table e exchange partition p0 with table tm
drop temporary table tm
create table d (a int primary key, b varchar(11), key(b))
alter table e exchange partition p0 with table d
drop table d
create table d (a int primary key, b varchar(10))
alter table e exchange partition p0 with table d
drop table d
create table d (a int, b varchar(10), key(b))
alter table e exchange partition p0 with table d
drop table d
create table d (b varchar(10), a int primary key, key(b))
alter table e exchange partition p0 with table d
drop table d
create table d (a int primary key, b varchar(10), key bb(b))
alter table e exchange partition p0 with table d
drop table d
create table d (a int primary key, b varchar(10), key(b)) comment 'other'
alter table e exchange partition p0 with table d
drop table d
create table o (b varchar(10) primary key)
create table d (a int primary key, b varchar(10), key(b), foreign key (b) references o(b))
alter table e exchange partition p0 with table d
drop table d, o
create table d (a int primary key, b varchar(10), key(b)) partition by hash(a)
alter table e exchange partition p0 with table d
drop table d, e, x
create table e (a int, b int) partition by range(a) subpartition by hash(b) subpartitions 2 (partition p0 values less than (10))
create table x (a int, b int)
insert into x values (1,2)
alter table e exchange partition p0 with table x
alter table e exchange partition p0sp1 with table x
alter table e exchange partition p0sp0 with table x
select * from e
drop table e, x
create table e (a int auto_increment primary key, b int) partition by hash(a) partitions 2
create table x (a int auto_increment primary key, b int)
insert into e(b) values (1),(2),(3)
insert into x values (100,5)
alter table e exchange partition p0 with table x
insert into e(b) values (7)
insert into x(b) values (8)
select * from e order by a
select * from x order by a
drop table e, x
create table w (a int, b int) partition by hash(a) partitions 2
create table x (a int, b int)
insert into w values (1,1),(2,2),(3,3),(4,4)
insert into x values (2,20),(4,40),(6,60)
alter table w exchange partition p0 with table x
insert into w values (8,80),(1,10)
insert into x values (10,100)
select * from w order by a, b
select * from x order by a, b
alter table w remove partitioning
select * from w order by a, b
alter table w partition by range(b) (partition p0 values less than (10), partition p1 values less than (60), partition p2 values less than (maxvalue))
alter table x add primary key (a, b)
truncate table x
alter table x drop primary key
insert into x values (6,6),(7,7),(8,8)
alter table w exchange partition p1 with table x
alter table x modify a int, modify b int
alter table w exchange partition p0 with table x
insert into w values (9,9),(1,11),(2,22)
alter table w reorganize partition p0,p1,p2 into (partition p values less than maxvalue)
select * from w order by a, b
select * from x order by a, b
drop table w, x
drop table if exists t, x
create table t (a int) partition by range(a) subpartition by hash(a) subpartitions 2 (partition p0 values less than (1))
alter table t add partition (partition p1 values less than (2))
show create table t
alter table t add partition (partition p2 values less than (4) (subpartition a, subpartition b, subpartition c))
alter table t reorganize partition p0 into (partition p0 values less than (1) (subpartition a, subpartition b, subpartition c))
alter table t reorganize partition p0, p1, p2 into (partition p9 values less than (2))
alter table t algorithm = inplace, lock = shared, reorganize partition p0, p1 into (partition p9 values less than (2))
show create table t
drop table t
create table t (a int, constraint tc check (a > 0)) partition by range (a) (partition p0 values less than (100))
create table x (a int)
insert into x values (5)
alter table t algorithm = inplace, lock = exclusive, exchange partition p0 with table x
select * from t
insert into x values (-5)
alter table t exchange partition p0 with table x
alter table t exchange partition p0 with table x without validation
drop table x
create table x (a int, constraint xc check (a > 50))
alter table t exchange partition p0 with table x
insert into x values (80)
alter table t exchange partition p0 with table x
delete from t
alter table t exchange partition p0 with table x
select * from t
alter table t exchange partition p0 with table x
select * from x
drop table t, x
