create table t(a int primary key, b int, c int)
insert into t values (1, 1, 2), (2, 2, 4)
alter table t rename column b to c, rename column c to b
show create table t
select a, b, c from t order by a
alter table t change b c int, change c b bigint
show create table t
alter table t rename column a to b, rename column b to c, rename column c to a
show create table t
alter table t rename column a to b, rename column c to d
alter table t rename column a to b, drop column b
create index i on t(b)
alter table t rename column b to c, rename column c to b, rename index i to j
show create table t
select * from t order by 1
alter table t add z int, algorithm=copying
alter table t add z int, lock=many
alter table t add z int, algorithm=instant
