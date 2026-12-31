-- Definitions of events; when they are executed is in events_test.go
create table t (a int, b varchar(20))
select @@event_scheduler
create event e1 on schedule at '2036-01-01 10:00:00' do insert into t values (1, 'e1')
show warnings
select event_name, definer, time_zone, event_body, event_definition, event_type, execute_at, interval_value, interval_field, sql_mode, starts, ends, status, on_completion, last_executed, event_comment, database_collation from information_schema.events where event_schema = database()
create event e1 on schedule every 1 hour starts '2036-01-01' do select 1
create event if not exists e1 on schedule every 1 hour starts '2036-01-01' do select 1
show warnings
create event E1 on schedule every 1 hour starts '2036-01-01' do select 1
create event e2 on schedule at '2001-01-01' do select 1
show warnings
select count(*) from information_schema.events where event_schema = database()
create event e2 on schedule at '2001-01-01' on completion preserve do select 1
show warnings
create event e3 on schedule every 1 day ends '2001-01-01' do select 1
create event e3 on schedule every 1 day starts '2030-01-01' ends '2029-01-01' do select 1
create event e3 on schedule every 1 day starts '2001-01-01' ends '2001-01-03' do select 1
show warnings
create event e3 on schedule every 1 day starts '2001-01-01' ends '2001-01-03' on completion preserve do select 1
show warnings
create event ex on schedule every 0 day do select 1
create event ex on schedule every -1 day do select 1
create event ex on schedule every null day do select 1
create event ex on schedule every 1000000001 year do select 1
create event ex on schedule every 1 microsecond do select 1
create event ex on schedule every '1 2:3:4.5' day_microsecond do select 1
create event ex on schedule every '-1:30' hour_minute do select 1
create event ex on schedule at null do select 1
create event ex on schedule at 'abc' do select 1
create event ex on schedule at '2040-02-30' do select 1
create event ex on schedule at 0 do select 1
create event ex on schedule every 1 day starts 'abc' do select 1
create event ex on schedule every 1 day starts '2036-01-01' ends 'abc' do select 1
create event ex on schedule every 1 day starts '2036-01-01' ends null do select 1
create event ex on schedule every 1 day
create event ex do select 1
create event ex on schedule every 1 day comment 'x' disable do select 1
create event ex on schedule every 1 day do
create event ex on schedule every 1 day do select from
create event ex on schedule every 1 fortnight do select 1
create event ex on schedule every 1 day at '2036-01-01' do select 1
create event `` on schedule every 1 day do select 1
create event `ex ` on schedule every 1 day do select 1
create event nodb.ex on schedule every 1 day do select 1
create event ex on schedule every 1 day do create event ey on schedule every 1 day do select 1
create event ex on schedule every 1 day do alter event e1 do select 1
create event ex on schedule every 1 day do begin create event ey on schedule every 1 day do select 1; end
create procedure px() create event ey on schedule every 1 day do select 1
create procedure px() alter event e1 disable
call px()
select status from information_schema.events where event_schema = database() and event_name = 'e1'
drop procedure px
create procedure px() drop event if exists nix
call px()
show warnings
drop procedure px
create function fx() returns int begin drop event e1; return 1; end
create trigger gx before insert on t for each row drop event e1
create event i01 on schedule every 1.7 second starts '2036-01-01' do select 1
create event i02 on schedule every 1.7 minute starts '2036-01-01' do select 1
create event i03 on schedule every '2.7' minute starts '2036-01-01' do select 1
create event i04 on schedule every '1:30' hour_minute starts '2036-01-01' do select 1
create event i05 on schedule every '1:90' hour_minute starts '2036-01-01' do select 1
create event i06 on schedule every '1 2:3:4' day_second starts '2036-01-01' do select 1
create event i07 on schedule every '25' day_hour starts '2036-01-01' do select 1
create event i08 on schedule every '15' year_month starts '2036-01-01' do select 1
create event i09 on schedule every '15-3' year_month starts '2036-01-01' do select 1
create event i10 on schedule every '1 30' day_minute starts '2036-01-01' do select 1
create event i11 on schedule every '90:90' minute_second starts '2036-01-01' do select 1
create event i12 on schedule every '1:2:3' hour_second starts '2036-01-01' do select 1
create event i13 on schedule every 1 + 2 year starts '2036-01-01' do select 1
create event i14 on schedule every 1 quarter starts '2036-01-01' do select 1
create event i15 on schedule every 2 week starts '2036-01-01' + interval 1 day ends '2037-01-01' do select 1
create event i16 on schedule every 1000000000 second starts '2036-01-01' do select 1
create event i17 on schedule every 1 sql_tsi_day starts '2036-01-01' do select 1
create event i18 on schedule every (select 1) day starts '2036-01-01' do select 1
create event i19 on schedule at '2036-01-01 10:11:12.9' do select 1
create event i20 on schedule at 20360101101112 do select 1
create event i21 on schedule at timestamp '2036-01-01 10:11:12' + interval 1 day do select 1
select event_name, event_type, execute_at, interval_value, interval_field, starts, ends from information_schema.events where event_schema = database() and event_name like 'i%' order by event_name
show create event i06
show create event i15
show create event i21
create event c1 on schedule every 5 minute starts '2036-01-01 10:00:00' ends '2037-01-01' on completion preserve enable comment 'it''s "c"' do begin declare x int; set x = 1; insert into t values (x, 'c1'); end
show create event c1
create event c2 on schedule every 5 minute starts '2036-01-01' on completion not preserve disable do set @a = 1
show create event c2
create event c3 on schedule every 5 minute starts '2036-01-01' disable on slave do select 1
show warnings
create event `c 4``x` on schedule every 5 minute starts '2036-01-01' disable on slave do select 1
show create event `c 4``x`
set terminology_use_previous = before_8_2_0
show create event `c 4``x`
set terminology_use_previous = foo
set terminology_use_previous = default
create definer=nobody@localhost event c5 on schedule every 1 year starts '2036-01-01' do select 1
show warnings
select definer from information_schema.events where event_schema = database() and event_name = 'c5'
create definer=current_user event c6 on schedule every 1 year starts '2036-01-01' do select 1
set time_zone = '+05:00', sql_mode = 'ansi_quotes'
create event "z1" on schedule every 1 day starts '2036-01-01 03:00:00' do select "a" from "t"
create event z2 on schedule at '2036-01-01 03:00:00' do select 1
set time_zone = default, sql_mode = default
select event_name, time_zone, sql_mode, starts, execute_at, event_definition from information_schema.events where event_schema = database() and event_name like 'z%' order by 1
show create event z1
show create event z2
alter event z1 comment 'new'
show create event z1
alter event z1 on schedule every 2 day starts '2036-01-01 03:00:00'
show create event z1
alter event z1 do select 'x'
show create event z1
alter event c1 disable
alter event c1 on schedule every 1 day starts '2036-01-01'
show create event c1
alter event c1 on completion not preserve enable
alter event c1 rename to c1b
show create event c1
show create event C1B
alter event c1b rename to c2
alter event c1b rename to c1b
alter event c1b rename to nodb.c1
alter event c1b
alter event nix disable
alter event c1b on schedule at '2001-01-01'
show create event c1b
alter event c1b on completion preserve
alter event c1b on schedule at '2001-01-01'
show warnings
show create event c1b
alter event c1b on schedule every 1 day ends '2001-01-01'
alter event c1b on schedule every 1 day starts '2036-01-01' ends '2036-02-01' on completion not preserve rename to c1 enable comment 'all' do delete from t
show create event c1
alter definer=nobody@localhost event c1 comment 'a'
show warnings
select definer from information_schema.events where event_schema = database() and event_name = 'c1'
alter event c1 comment 'b'
select definer from information_schema.events where event_schema = database() and event_name = 'c1'
alter event nix rename to e1
create event ex on schedule at '9999-01-01' do select 1
create event ex on schedule at '3001-01-20' do select 1
create event ex on schedule every 1 day starts '2036-01-01' ends '9999-01-01' do select 1
create event ex on schedule every (select count(*) from t) day do select 1
create function f5() returns int no sql return 5
create event ex on schedule every f5() day do select 1
create event ex on schedule at now() + interval nofun() day do select 1
create function f6() returns int begin show create event e1; return 1; end
prepare s1 from 'create event pe on schedule at \'2036-01-01\' do begin select 1; end'
execute s1
execute s1
prepare s2 from 'alter event pe disable'
execute s2
prepare s3 from 'drop event pe'
execute s3
execute s3
lock tables t write
create event ex on schedule at '2036-01-01' do select 1
alter event e1 disable
drop event e1
unlock tables
begin work
insert into t values (99, 'x')
rollback work
begin work
savepoint a
insert into t values (99, 'x')
rollback work to savepoint a
commit work
select count(*) from t
drop event nix
drop event if exists nix
show warnings
drop event c1, c2
drop event c1
drop event C2
show create event c1
show create event nodb.x
show events from nodb
show events like 'nix'
show events where name = 'nix'
select count(*) from t
create table fundb_e2 (a int)
create event keep on schedule at '2036-01-01' do drop event keep
drop event keep
set global event_scheduler = foo
set global event_scheduler = 2
set global event_scheduler = null
set event_scheduler = on
set session event_scheduler = on
