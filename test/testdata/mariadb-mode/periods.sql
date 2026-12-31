set time_zone='+00:00'
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table t (id int, s date, e date, v int, period for p(s,e))
show create table t
select table_name, period, start_column_name, end_column_name from information_schema.periods where table_schema=database() order by table_name
select column_name,is_nullable,extra,is_generated from information_schema.columns where table_schema=database() and table_name='t'
insert into t values (1,'2000-01-01','1999-01-01',1)
insert into t values (1,'2000-01-01','2000-01-01',1)
insert into t values (1,'2000-01-01','2001-01-01',1),(2,'2000-01-01','2002-01-01',2),(3,'2005-01-01','2006-01-01',3)
insert into t values (1,null,'2001-01-01',1)
delete from t for portion of p from '2000-03-01' to '2000-04-01'
select row_count()
select * from t order by id,s
update t for portion of p from '2000-05-01' to '2000-06-01' set v=v*10
select row_count()
select * from t order by id,s
update t for portion of p from '2000-05-01' to '2000-06-01' set v=v*10, s='2000-01-01'
update t for portion of p from '2000-06-01' to '2000-05-01' set v=v*10
select row_count()
update t for portion of q from '2000-06-01' to '2000-05-01' set v=v*10
update t for portion of p from null to '2000-05-01' set v=v*10
update t for portion of p from s to '2000-05-01' set v=v*10
update t for portion of p from now() to '2000-05-01' set v=v*10
delete from t for portion of p from '2000-03-01' to '2000-04-01' where id=2 order by v limit 1
update t for portion of p from '2000-05-01' to '2000-06-01' set v=1 order by id limit 1
create or replace table u (id int, s date, e date, v int, period for p(s,e), unique(id, p without overlaps))
show create table u
select index_name,seq_in_index,column_name,nullable from information_schema.statistics where table_schema=database()
show index from u
insert into u values (1,'2000-01-01','2001-01-01',1),(1,'2001-01-01','2002-01-01',1)
insert into u values (1,'2000-05-01','2000-06-01',1)
insert into u values (null,'2000-05-01','2000-06-01',1),(null,'2000-05-01','2000-06-01',1)
insert into u values (1,'2000-05-01','2000-06-01',1) on duplicate key update v=5
replace into u values (1,'2000-05-01','2000-06-01',1)
insert ignore into u values (1,'2000-05-01','2000-06-01',1)
show warnings
update u set e='2001-05-01' where s='2000-01-01' and id=1
delete from u for portion of p from '2000-03-01' to '2000-04-01'
select * from u order by id,s
create or replace table w (id int, s datetime, e datetime, v int, period for p(s,e), primary key(id, p without overlaps))
show create table w
create or replace table w2 (id int, s datetime, e date, period for p(s,e))
create or replace table w2 (id int, s int, e int, period for p(s,e))
create or replace table w2 (id int, s date, e date, period for p(s,x))
create or replace table w2 (id int, s date, e date, period for p(s,s))
create or replace table w2 (id int, s date, e date, period for p(s,e), period for q(s,e))
create or replace table w2 (id int, s date, e date, period for id(s,e))
create or replace table w2 (id int, s date, e date, constraint p check(id>0), period for p(s,e))
show create table w2
create or replace table w3 (id int, s date, e date, unique(id, p without overlaps))
create or replace table w3 (id int, s date, e date, period for p(s,e), unique(p without overlaps))
create or replace table w4 (id int, s date, e date, period for p(s,e), unique(id, s, p without overlaps))
create or replace table w4 (id int, s date, e date, period for p(s,e), unique(p without overlaps, id))
create or replace table w5 (id int, s date as ('2000-01-01'), e date, period for p(s,e))
alter table t drop period for p
show create table t
alter table t add period for p(s,e)
show create table t
alter table t add period for p(s,e)
alter table t add period if not exists for p(s,e)
alter table t drop period for zz
alter table t drop period if exists for zz
alter table t drop column s
alter table t rename column s to ss
alter table t modify s datetime
alter table t drop constraint p
alter table u drop period for p
alter table t add unique k(id, p without overlaps)
select * from t order by 1,2
create temporary table tt (id int, s date, e date, period for p(s,e))
show create table tt
create or replace table lk like u
show create table lk
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table t (id int, s date, e date, v int, constraint p check(id>0), period for p(s,e), unique k(id, p without overlaps))
show create table t
select table_name, period, start_column_name, end_column_name from information_schema.periods where table_schema=database() order by table_name
select table_name, constraint_name, period_name from information_schema.key_period_usage where table_schema=database() order by table_name
select column_name,is_nullable,extra,is_generated from information_schema.columns where table_schema='devx' and table_name='t'
create or replace table w (id int, s datetime, e datetime, v int, period for p(s,e), primary key(id, p without overlaps))
show create table w
create or replace table w2 (id int, s datetime, e date, period for p(s,e))
create or replace table w3 (id int, s date, e date, unique(id, p without overlaps))
alter table t drop period for p
alter table t drop index k, drop period for p
show create table t
insert into t values (5,'2020-01-01','2019-01-01',1)
alter table t add period for p(s,e)
create or replace table lk like w
show create table lk
create or replace table vv (id int primary key, s date, e date, v int, period for p(s,e)) with system versioning
insert into vv values (1,'2000-01-01','2001-01-01',1)
delete from vv for portion of p from '2000-03-01' to '2000-04-01'
update vv for portion of p from '2000-01-01' to '2000-02-01' set v=5
select *, row_end>now() from vv for system_time all
create or replace table ai (id int auto_increment, s date, e date, v int, period for p(s,e), key(id))
insert into ai(s,e,v) values ('2000-01-01','2001-01-01',1)
delete from ai for portion of p from '2000-03-01' to '2000-04-01'
select * from ai
create or replace table sq (id int primary key, x int) with system versioning
insert into sq values (1,1)
update sq set x=2
update sq set x=3
delete from sq
select x from sq for system_time all
delete history from sq before system_time now()-interval 1 day
select row_count()
delete history from sq
select row_count()
select x from sq for system_time all
create or replace table ex (id int primary key, x int, s timestamp(6) generated always as row start, e timestamp(6) generated always as row end, period for system_time(s,e), unique(x)) with system versioning
show create table ex
show index from ex
insert into ex(id,x) values (1,1)
update ex set x=2
select id,x,s<now(6),e from ex
desc ex
desc sq
create temporary table tt (id int) with system versioning
create or replace table im as select * from ex for system_time all
create or replace table f(id int primary key, foreign key (id) references sq(id))
alter table sq add column z int
set system_versioning_alter_history=keep
alter table sq add column z int
alter table sq drop system versioning
show create table sq
prepare q from 'select * from ex for system_time as of ?'
set @a=now(6)
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
create or replace table ai (id int auto_increment, s date, e date, v int, period for p(s,e), key(id))
insert into ai(s,e,v) values ('2000-01-01','2001-01-01',1)
select last_insert_id(777)
update ai for portion of p from '2000-01-01' to '2001-01-01' set v=1
select row_count(), last_insert_id()
update ai for portion of p from '2000-02-01' to '2000-03-01' set v=1
select row_count(), last_insert_id()
select * from ai
update ai for portion of p from '2000-02-01' to '2000-03-01' as x set x.v=2 where x.v=1 order by id limit 1
select * from ai
update ai for portion of p from (select '2000-02-01') to '2000-03-01' set v=1
update ai for portion of p from s to '2000-03-01' set v=1
update ai for portion of p from now() to now()+interval 1 day set v=1
update ai for portion of p from rand() to 5 set v=1
select * from ai
create or replace view va as select * from ai
update va for portion of p from '2000-02-02' to '2000-02-04' set v=1
delete from va for portion of p from '2000-02-02' to '2000-02-04'
update ai for portion of p from '2000-02-02' to '2000-02-04', va set ai.v=1
prepare q from 'update ai for portion of p from ? to ? set v=? where v=?'
prepare q from 'delete from ai for portion of p from ? to ? where v=?'
select * from ai order by s,id
update ai for portion of p from '2000-02-02' to '2000-02-04' set e='2020-01-01'
update ai for portion of zz from '2000-02-02' to '2000-02-04' set v=1
delete from ai for portion of zz from '2000-02-02' to '2000-02-04'
create or replace table np(a int)
delete from np for portion of zz from '2000-02-02' to '2000-02-04'
create or replace table lg(k int auto_increment primary key, t text)
create trigger b1 before insert on ai for each row insert into lg(t) values (concat('bi ',new.id,' ',new.s,' ',new.e,' ',new.v))
create trigger b2 after insert on ai for each row insert into lg(t) values (concat('ai ',new.id,' ',new.s,' ',new.e,' ',new.v))
create trigger b3 before update on ai for each row insert into lg(t) values (concat('bu ',new.id,' ',new.s,' ',new.e,' ',new.v,' ',old.s,' ',old.e))
create trigger b4 after update on ai for each row insert into lg(t) values (concat('au ',new.id,' ',new.s,' ',new.e,' ',new.v))
create trigger b5 before delete on ai for each row insert into lg(t) values (concat('bd ',old.id,' ',old.s,' ',old.e,' ',old.v))
create trigger b6 after delete on ai for each row insert into lg(t) values (concat('ad ',old.id,' ',old.s,' ',old.e,' ',old.v))
truncate table ai
insert into ai values (1,'2000-01-01','2001-01-01',1)
update ai for portion of p from '2000-02-01' to '2000-03-01' set v=7
delete from lg
delete from ai for portion of p from '2000-02-05' to '2000-02-06'
create or replace table ts (id int, s timestamp(3), e timestamp(3), period for p(s,e), unique(id, p without overlaps))
insert into ts values (1,'2020-01-01','2021-01-01')
update ts for portion of p from '2020-03-01' to '2020-04-01' set id=2
select * from ts order by s
insert into ts values (1,'2020-01-31','2020-02-01')
insert into ts values (2,'2020-01-31','2020-02-01'),(null,'2020-01-31','2020-02-01'),(null,'2020-01-31','2020-02-01'),(1,'2020-03-01','2020-04-01')
insert into ts values (2,'2020-04-01','2020-04-02')
insert ignore into ts values (2,'2020-03-15','2020-04-02'),(2,'2019-01-01','2019-01-02'),(2,'2019-01-01 12:00:00','2019-01-04')
select * from ts order by id,s
update ts set s='2020-03-31' where s='2020-04-01' and id=2
update ignore ts set s='2020-03-31' where s='2020-04-01' and id=2
update ts set s=s-interval 1 day, e=e-interval 1 day where id=1 order by s
select * from ts order by id,s
replace into ts values (1,'2020-01-31','2020-02-01')
insert into ts values (1,'2020-01-31','2020-02-01') on duplicate key update id=3
create or replace table pk (id int, s date, e date, v int, period for p(s,e), primary key(id, p without overlaps))
insert into pk values (1,'2020-01-01','2020-02-01',1),(1,'2020-02-01','2020-03-01',2)
insert into pk values (1,'2020-01-10','2020-02-01',1)
update pk for portion of p from '2020-01-15' to '2020-02-15' set v=v+10
delete from pk for portion of p from '2020-01-20' to '2020-01-25'
select * from pk order by s
insert into pk select id+1,s,e,v from pk
insert into pk select id+1,s,e,v from pk
create or replace table bad(id int, s date, e date, period for p(s,e))
insert into bad values (1,'2020-01-01','2020-02-01'),(1,'2020-01-15','2020-02-15'),(null,'2020-01-15','2020-02-15'),(null,'2020-01-15','2020-02-15')
alter table bad add unique ku(id, p without overlaps)
create unique index ku on bad(id, p without overlaps)
update bad set s='2020-02-01' where s='2020-01-15'
alter table bad add unique ku(id, p without overlaps)
show create table bad
insert into bad values (1,'2020-01-15','2020-02-15')
set timestamp=default
set system_versioning_asof=default
set time_zone='+00:00'
set system_versioning_insert_history=0
set sql_mode=default
set system_versioning_alter_history=error
CREATE TABLE p (id INT, x INT, f DATE, t DATE, PERIOD FOR app (f, t), PRIMARY KEY (id, app WITHOUT OVERLAPS))
ALTER TABLE p DROP PRIMARY KEY, DROP PERIOD FOR app
show create table p
CREATE or replace TABLE p (id INT, x INT, f DATE, t DATE, PERIOD FOR app (f, t), unique u (id, app WITHOUT OVERLAPS))
ALTER TABLE p DROP key u, DROP PERIOD FOR app
show create table p
