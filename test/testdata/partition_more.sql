create table t (id int auto_increment, k int not null, v varchar(30), g int as (k * 2) stored, w varchar(40) as (concat(v, '-', k)) virtual, primary key (id, k), key (g), key (w)) partition by range (k) (partition p0 values less than (10), partition p1 values less than (20), partition p2 values less than maxvalue)
create table audit (n int auto_increment primary key, what varchar(100))
create trigger bi before insert on t for each row set new.v = coalesce(new.v, 'none')
create trigger ai after insert on t for each row insert into audit (what) values (concat('insert ', new.k, ' ', new.g))
create trigger bu before update on t for each row set new.k = if(new.k = 99, 5, new.k)
create trigger au after update on t for each row insert into audit (what) values (concat('update ', old.k, ' to ', new.k, ' ', new.g))
create trigger ad after delete on t for each row insert into audit (what) values (concat('delete ', old.k))
insert into t (k, v) values (1, 'a'), (11, 'b'), (21, null), (2, 'c')
update t set k = k + 10 where v in ('a', 'c')
update t set k = 99 where v = 'b'
delete from t where k > 20
select what from audit order by n
select id, k, v, g, w from t order by id
select id, k from t partition (p0) order by id
select id, k from t partition (p1) order by id
select w from t force index (w) order by w
select id, g from t force index (g) where g between 10 and 24 order by g, id
alter table t truncate partition p1
alter table t drop partition p2
select count(*) from audit
create table x (id int auto_increment, k int not null, v varchar(30), g int as (k * 2) stored, w varchar(40) as (concat(v, '-', k)) virtual, primary key (id, k), key (g), key (w))
insert into x (k, v) values (12, 'x1'), (13, 'x2')
alter table t exchange partition p1 with table x
drop trigger bi
drop trigger ai
drop trigger bu
drop trigger au
drop trigger ad
create table x (id int auto_increment, k int not null, v varchar(30), g int as (k * 3) stored, w varchar(40) as (concat(v, '-', k)) virtual, primary key (id, k), key (g), key (w))
drop table x
create table x (id int auto_increment, k int not null, v varchar(30), g int as (k * 3) stored, w varchar(40) as (concat(v, '-', k)) virtual, primary key (id, k), key (g), key (w))
alter table t exchange partition p1 with table x
drop table x
create table x (id int auto_increment, k int not null, v varchar(30), g int as (k * 2) stored, w varchar(40) as (concat(v, '-', k)) virtual, primary key (id, k), key (g), key (w))
insert into x (k, v) values (12, 'x1'), (13, 'x2')
alter table t exchange partition p1 with table x
select id, k, v, g, w from t order by id, k
select w from t force index (w) order by w desc
select count(*) from x
drop table t, x, audit
create table t (a int, b varchar(20), key (b)) partition by hash (a) partitions 4
begin
insert into t values (1, 'one'), (2, 'two'), (3, 'three')
savepoint s
update t set a = a + 1
select a, b from t order by a
select a, b from t partition (p3)
rollback to s
select a, b from t order by a
select a, b from t partition (p2, p3) order by a
delete from t where a = 2
select b from t order by b
commit
select count(*) from t
prepare s from 'select a, b from t where a = ?'
set @a = 1
execute s using @a
set @a = 3
execute s using @a
deallocate prepare s
prepare s from 'insert into t partition (p0) values (?, ?)'
set @a = 4, @b = 'four'
execute s using @a, @b
set @a = 5
execute s using @a, @b
deallocate prepare s
select a, b from t order by a
create procedure fill_t(n int) begin declare i int default 0; while i < n do insert into t values (100 + i, concat('p', i)); set i = i + 1; end while; end
call fill_t(20)
select count(*), sum(a) from t
select count(*) from t partition (p1)
create function in_p(x int) returns int reads sql data return (select count(*) from t where a = x)
select in_p(100), in_p(5), in_p(1)
create procedure walk() begin declare done int default 0; declare x, s int default 0; declare c cursor for select a from t where a in (100, 101, 102, 3); declare continue handler for not found set done = 1; open c; r: loop fetch c into x; if done then leave r; end if; set s = s + x; end loop; close c; select s; end
call walk()
drop procedure fill_t
drop procedure walk
drop function in_p
truncate table t
insert into t values (1, 'one')
select * from t
create table t2 (a int, c int) partition by range (a) (partition p0 values less than (10), partition p1 values less than (20))
insert into t2 values (1, 1), (2, 2), (12, 3)
insert into t select a, 'from t2' from t2 partition (p0)
select t.a, t.b, t2.c from t left join t2 on t2.a = t.a order by t.a, t.b
update t, t2 set t.b = 'both', t2.c = 9 where t.a = t2.a and t2.a = 1
select * from t order by a, b
delete t from t join t2 on t.a = t2.a where t2.a = 2
delete t, t2 from t join t2 using (a)
select * from t
select * from t2
with recursive n as (select 1 i union all select i + 1 from n where i < 12) select i, (select max(c) from t2 where t2.a = n.i) m from n where i > 10
select a from t2 union all select a from t2 partition (p1)
select a, row_number() over (order by a desc) r from t2 order by a
select * from t2 where a = 12 for update
select * from t2 partition (p1) where a > 3 lock in share mode
drop table t, t2
create table t (a int, d date, key (d)) partition by range (to_days(d)) (partition p0 values less than (to_days('2024-02-01')), partition p1 values less than (to_days('2024-03-01')), partition p2 values less than maxvalue)
insert into t values (1, '2024-01-31'), (2, '2024-02-01'), (3, '2024-02-29'), (4, '2024-03-01'), (5, null)
select a from t where d < '2024-02-29 10:00:00' order by a
select a from t where d <= '2024-02-29 10:00:00' order by a
select a from t where d > '2024-02-29 10:00:00' order by a
select a from t where d >= '2024-02-29 10:00:00' order by a
select a from t where d = '2024-02-29 10:00:00' order by a
select a from t where d in ('2024-02-29 10:00:00', '2024-02-01', '2024-01-31 00:00:00') order by a
select a from t where d between '2024-02-01' and '2024-02-29 23:59:59' order by a
select a from t where d between timestamp '2024-01-31 00:00:01' and timestamp '2024-02-29 23:59:59' order by a
select a from t where d <> '2024-02-29 10:00:00' order by a
select a from t where not d < '2024-02-29 10:00:00' order by a
drop table t
