set names utf8mb4 collate utf8mb4_0900_ai_ci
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
create table t (a int)
insert into t values(1),(2),(3)
select get_lock('q',0) from t
select release_lock('q') from t
select release_lock('q') from t
select count(*) from t where get_lock(concat('l',a),0)
select sum(release_lock(concat('l',a))) from t
show create table u
insert into v(b) values(1),(2)
select count(*) from v
prepare s from 'select get_lock(?,?)'
set @a='x',@b=0
execute s using @a,@b
execute s using @a,@b
select release_all_locks()
drop table if exists t, u, v
set sql_mode=default
create table t (a int)
insert into t values(1),(2),(3)
select get_lock('q',0) from t
select release_all_locks()
select get_lock('q',0), get_lock('q',0),get_lock('q',0)
select release_all_locks()
do get_lock('x',0)
select release_all_locks()
drop table if exists t
set sql_mode=default
