create table t (id int primary key, v int, key (v))
insert into t values (1,10),(2,20),(3,30)
xa start 'a'
update t set v=v+1 where id=1
xa end 'a'
xa prepare 'a'
xa recover
select * from t order by id
xa commit 'a'
xa recover
select * from t order by id
xa begin 'a','b',7
insert into t values (4,40)
delete from t where id=2
xa end 'a','b',7
xa end 'a','b',7
select 1
select * from t
update t set v=1
savepoint x
create table u (a int)
begin
commit
rollback
set autocommit=1
do 1
set @x=1
explain select * from t
show tables
show variables like 'xa%'
show warnings
xa prepare 'a','b'
xa prepare 'a','b',7
xa recover
xa recover convert xid
xa commit 'a','b'
xa rollback 'a','b',7
select * from t order by id
xa start 'a'
xa start 'b'
xa start 'a' join
xa start 'a' resume
xa prepare 'a'
xa commit 'a'
xa commit 'a' one phase
xa rollback 'a'
xa end 'b'
xa end 'a' suspend
xa end 'a' suspend for migrate
begin
start transaction
commit
rollback
create table u (a int)
drop table t
truncate table t
alter table t add x int
create index i on t (v)
create view w as select 1
drop view if exists w
create procedure p() select 1
create user zz
lock tables t read
unlock tables
flush tables
analyze table t
create temporary table tt (a int)
set transaction read only
set session transaction read write
set xa_detach_on_prepare=off
savepoint s
insert into t values (9,90)
rollback to s
release savepoint s
insert into t values (1,1)
insert into t values (5,50)
xa end 'a'
xa start 'b'
xa start 'b' resume
xa start 'a' resume
insert into t values (6,60)
xa end 'a'
xa commit 'a'
xa commit 'b' one phase
xa rollback 'b'
xa commit 'a' one phase
select * from t order by id
xa commit 'a' one phase
xa commit 'a'
xa rollback 'a'
xa prepare 'a'
xa end 'a'
xa start 'j' join
xa start 'j' resume
begin
xa start 'a'
xa commit 'a'
xa rollback 'a'
xa commit 'a' one phase
xa recover
commit
lock tables t write
xa start 'a'
unlock tables
xa start 'a'
xa end 'a'
xa prepare 'a'
xa start 'a'
xa start 'a','',5
xa start 'a',''
xa rollback 'a'
xa start ''
xa end ''
xa prepare ''
xa recover
xa commit ''
xa start 'gtrid','bqual',0
insert into t values (7,70)
xa end 'gtrid','bqual',0
xa prepare 'gtrid','bqual',0
xa recover
xa commit 'gtrid','bqual',0
xa start 'x1',0x41,4294967295
xa end 'x1',0x41,4294967295
xa prepare 'x1',0x41,4294967295
xa recover convert xid
xa rollback 'x1','A',4294967295
xa start X'4142',b'01000001'
xa end 'AB','A'
xa prepare 'AB','A',1
xa recover
xa rollback 'AB','A'
select * from t order by id
xa
xa start
xa start 1
xa start a
xa start 'a','b',-1
xa start 'a','b','c'
xa start 'a','b',1,2
xa start 'a' join resume
xa end 'a' suspend for
xa commit 'a' one
xa commit 'a' two phase
xa recover convert
xa recover 'a'
xa foo 'a'
xa start 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
xa start 'a','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
prepare p from 'xa start ''a'''
prepare p from 'xa recover'
create procedure p() begin xa start 'p'; insert into t values (8,80); xa end 'p'; xa prepare 'p'; end
call p()
select count(*) from t
xa commit 'p'
select count(*) from t
drop procedure p
create procedure p() xa start 'p'
call p()
xa end 'p'
xa rollback 'p'
drop procedure p
create function f() returns int begin xa start 'f'; return 1; end
create temporary table tt (a int)
xa start 'tt'
select * from tt
insert into tt values (1)
select count(*) from t
drop temporary table tt
xa end 'tt'
xa rollback 'tt'
drop temporary table tt
set xa_detach_on_prepare=off
xa start 'tt'
create temporary table tt (a int)
insert into t values (20,20)
xa end 'tt'
xa prepare 'tt'
select 1
select * from t
xa start 'b'
xa end 'tt'
xa prepare 'tt'
begin
commit
set xa_detach_on_prepare=on
xa commit 'tt' one phase
xa commit 'other'
xa rollback 'other'
xa recover
xa commit 'tt'
drop temporary table tt
set xa_detach_on_prepare=on
select count(*) from t
set transaction read only
xa start 'ro'
select count(*) from t
insert into t values (21,21)
xa end 'ro'
xa prepare 'ro'
xa recover
xa commit 'ro'
set autocommit=0
xa start 'n'
insert into t values (22,22)
xa end 'n'
xa prepare 'n'
select count(*) from t
xa commit 'n'
commit
xa commit 'n'
select count(*) from t
commit
set autocommit=1
xa start 'e'
xa end 'e'
xa prepare 'e'
xa commit 'e'
xa start 'c'
select f()
drop table t
xa end 'c'
xa rollback 'c'
drop table t
create table w (a int)
begin work
insert into w values (1)
rollback work
begin work
insert into w values (2)
commit work and no chain
select * from w
rollback work to x
drop table w
