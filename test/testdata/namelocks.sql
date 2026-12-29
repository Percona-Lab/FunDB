set names utf8mb4 collate utf8mb4_0900_ai_ci
select get_lock(null,0)
select get_lock('',0)
select get_lock(repeat('a',65),0)
select get_lock(repeat('a',64),0)
select is_free_lock(null)
select is_free_lock('')
select release_lock(null)
select release_lock('')
select get_lock('a',null)
select get_lock('a',-1)
select get_lock('a','0')
select get_lock('A ',0.4)
select release_all_locks()
select get_lock('É',0), is_free_lock('e'), is_free_lock('é')
select release_lock('É'), release_lock('é')
show create table t
select get_lock('a')
select get_lock('a',0,1)
select get_lock('a',0) from t where get_lock('b',0)
select release_all_locks()
do get_lock('x',0)
select is_free_lock('x')
do release_lock('x')
drop table if exists t
set sql_mode=default
create table t (a int)
insert into t values(1),(2),(3)
select get_lock('q',0) from t
select release_lock('q') from t
select release_lock('q') from t
select count(*) from t where get_lock(concat('l',a),0)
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
