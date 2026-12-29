set names utf8mb4 collate utf8mb4_0900_ai_ci
create table t1 (c1 int)
insert into t1 values(1),(2),(3),(4),(5)
set sql_mode='ANSI'
create procedure m(out a int) begin declare x int; declare done int default 0; declare c cursor for select c1 from t1; declare continue handler for not found set done=1; set a=0; open c; repeat fetch c into x; if not done then set a=a+1; end if; until done end repeat; close c; end
set sql_mode=''
set sql_select_limit=1
call m(@a)
set sql_select_limit=default
set sql_mode=default
create procedure p1(a int, b int) select * from t1 limit a, b
call p1(NULL,NULL)
call p1(0,-1)
call p1(-1,0)
call p1(1,2)
create function f1() returns int begin declare a, b, c int; set a = (select count(*) from t1 limit b, c); return a; end
select f1()
create function f2(p1 int, p2 int) returns int begin declare count int; set count = (select count(*) from (select * from t1 limit p1, p2) t_1); return count; end
select f2(0,-1), f2(-1,0), f2(1,5), f2(1,3)
create procedure p2(p1 date, p2 date) select * from t1 limit p1, p2
create procedure p2(p1 int, p2 float) select * from t1 limit p1, p2
create procedure p2(p1 int, p2 float) select * from t1 limit a, b
create procedure p3() begin declare v int default 2; select * from t1 limit v; update t1 set c1=c1+1 order by c1 desc limit v; select * from t1; delete from t1 order by c1 limit v; select * from t1; end
call p3()
drop table if exists t1
drop procedure if exists m
drop procedure if exists p1
drop procedure if exists p2
drop procedure if exists p3
drop procedure if exists p4
drop function if exists f1
drop function if exists f2
set sql_mode=default
create table t1 (id char(16) not null default '', data int not null)
insert into t1 values('a',1),('b',2)
create table t2 (s char(16), i int, d double)
create function f11() returns int begin drop temporary table if exists t3; create temporary table t3 (id int); insert into t3 values (1), (2), (3); return (select count(*) from t3 as a, t3 as b); end
create function f12() returns int begin drop temporary table if exists t4; create temporary table t4 (id int); insert into t4 values (1), (2), (3); return (select count(*) from t4); end
select f12() from t1
select f12() from t1
drop temporary table t4
create procedure o() begin declare x int default 42; begin declare x int default x; select x; end; end
call o()
create procedure o2(x int) begin declare x int default x; select x; end
call o2(4711)
create procedure o3() begin declare x int default x; end
call o3()
create function g() returns int begin insert into t2 values('a',1,2); insert into t1 values('a',3); return 0; end
create unique index i on t2(s)
create procedure gg() begin declare exit handler for sqlexception select 42; select g(); end
select g()
select g()
create function dz() returns int begin declare z int; set sql_mode='TRADITIONAL'; select 1/0 into z; return z; end
create procedure dy() begin declare z int; set sql_mode='TRADITIONAL'; select 1/0 into z; end
create procedure ct(v varchar(10)) begin create table tt as select v; end
call ct('text')
show create table tt
drop table tt
create procedure ci(v int) begin create table tt as select v; end
call ci(3)
show create table tt
create function rr(p int) returns CHAR(10) return 'a'
create function r2(p int) returns enum ('a', 'b') return 'a'
create function r3(p int) returns varchar(20) charset utf8mb4 collate utf8mb4_bin deterministic return 'a'
create function r4(p int) returns bigint(20) unsigned return 1
create function r5(p int) returns DECIMAL(5, 2) return 1
create procedure av() select 1
call av ()
drop table if exists t1, t2
drop procedure if exists av
drop procedure if exists ci
drop procedure if exists ct
drop procedure if exists dd
drop procedure if exists dy
drop procedure if exists gg
drop procedure if exists o
drop procedure if exists o2
drop procedure if exists o3
drop function if exists dz
drop function if exists f11
drop function if exists f12
drop function if exists g
drop function if exists r2
drop function if exists r3
drop function if exists r4
drop function if exists r5
drop function if exists rr
set sql_mode=default
create table t1 (data int)
insert into t1 values (4)
create function c1() returns int begin declare x int; declare c cursor for select data from t1; open c; fetch c into x; close c; return x; end
select c1()
create function c2() returns int begin declare x int; declare c cursor for select data from t1 limit 1; open c; fetch c into x; close c; return x; end
select c2()
drop table if exists t1
drop procedure if exists dd
drop function if exists c1
drop function if exists c2
set sql_mode=default
create procedure p1() comment 'x' select 1
drop procedure p1
create procedure a() select 1
create procedure ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo() select 1
alter procedure ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo comment 'c'
drop procedure ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo
select ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo()
drop function ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo
create procedure q(ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo int) select 1
drop procedure ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo.a
create trigger ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo before insert on t for each row set @a=1
create procedure s1() begin declare continue handler for sqlstate '42x00' begin end; end
create procedure s1() begin declare continue handler for 0 begin end; end
create procedure s1() begin declare c cursor for insert into t values(1); end
create procedure s1() begin declare ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo int; end
create procedure s2() begin ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo: begin end; end
drop procedure if exists a
drop procedure if exists c2048
drop procedure if exists c65535
drop procedure if exists c65536
drop procedure if exists ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo
drop procedure if exists p1
drop procedure if exists q
drop procedure if exists s1
drop procedure if exists s2
drop procedure if exists s3
set sql_mode=default
