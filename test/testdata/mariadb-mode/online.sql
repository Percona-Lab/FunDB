create table t(a int primary key, b int)
alter online table t add c int
alter online ignore table t add d int
alter table t add e int, algorithm=nocopy, lock=none
alter table t add f int, algorithm = nocopy
create online index i on t(b)
create online unique index j on t(b, c) algorithm=nocopy
drop online index i on t
create table online(online int, nocopy int)
alter table online add nocopy2 int, algorithm=instant
show create table t
show create table online
