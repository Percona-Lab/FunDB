set names utf8mb4 collate utf8mb4_0900_ai_ci
create table t1 (a int, b varchar(10))
insert into t1 values (1,'a'),(2,'b'),(null,'c')
create table t2 select ifnull(a,0) x, a+0 y, b, concat(b,1) z, 1=1 t, length(b) l, count(*) n, if(a,a,5) i, case when a then a else 0 end c from t1 group by a,b
show create table t2
create table t3 select curtime()-curtime() a, now()+0 b, now(6)+0 c, 1+1 d, 1.5*2 e, a div 2 f, a % 2 g, -a h, abs(a) i, round(a) j, floor(1.5) k, sign(a) m, ascii(b) n, bit_count(a) o, a&1 p, not a q, a is null r from t1
create table t4 select sum(a) a, avg(a) b, min(b) c, group_concat(b) d, max(a) e, std(a) f, bit_or(a) g, count(distinct a) h from t1
show create table t4
create table t5 (intg int)
insert into t5 values (null),(1)
create table t6 select intg, (select max(intg) from t5) s, (select 1) o from t5
show create table t7
show create table t8
create table t9 select cast(a as char) a, cast(a as char(5)) b, cast(a as decimal(8,3)) c, cast(a as signed) d, cast(a as unsigned) e, cast('2020-01-01' as date) f, cast(a as json) g, convert(b, binary) h, cast(b as binary(4)) i, date_add('2020-01-01', interval 1 day) j, date_add(date'2020-01-01', interval 1 hour) k, str_to_date('2020','%Y') l, date_format(now(),'%Y-%m') m, sec_to_time(5) n, timediff(now(),now()) o, addtime('1:1:1','2:2:2') p, from_unixtime(1) q, last_day(now()) r, makedate(2020,1) s, maketime(1,1,1) t, greatest(1,2) u, greatest('a',b) v, least(1,2.5) w, nullif(1,2) x, nullif(b,'a') y, coalesce(a,b) z from t1
show create table t9
create table t10 select pi() a, sqrt(4) b, pow(2,2) c, exp(1) d, truncate(1.234,2) e, ceil(1.5) f, mod(5.5,2) g, rand() h, 5/2 i, a/3 j, 1.5+a k, 'a' l, '1'+1 m, null n, true o, x'41' p, b'1' q, date'2020-01-01' r, 0xff+0 s, 1e5 t, 12345678901 u, -1 v, 0.5 w, json_extract('[1]','$[0]') x, json_length('[1]') y, version() z from t1 limit 1
select 1.0/3, ifnull(null,1.50), unix_timestamp('2020-01-01 00:00:00.5'), unix_timestamp('2020-01-01')
set time_zone='-05:00'
create table ts (a timestamp)
insert into ts values (19691231190001),('2038-01-18 22:14:07')
select * from ts
insert into ts values ('1969-12-31 19:00:00')
insert into ts values ('2038-01-18 22:14:08')
drop table if exists t1, t10, t2, t3, t4, t5, t6, t7, t8, t9, ts
set sql_mode=default
create table t1 (a int, b varchar(600), c varchar(300), v varbinary(600))
insert into t1 values (1,'a','b','c')
create table t2 select concat(b,'x') a, concat(c,'x') b, concat(c,c) c, upper(b) d, b e, concat(v,'x') f, repeat('a',500) g, repeat('a',513) h, repeat('a',20000) i, concat(b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b,b) j, repeat(b,a) k, year(now()) l, extract(year from now()) m, extract(day from now()) n, extract(day_hour from now()) o, substr(b,5,2) p, substring(b,a) q, lpad(b,a,'x') r, coalesce(b,'x') s, ifnull(b,'') t, case when a then b end u, max(b) v from t1 group by b,a,c,v
create table t3 select a, b from t1 union select b, c from t1
show create table t3
create table t4 select distinct b, concat(b,'') c from t1
show create table t4
select year('0000-01-01'), year(now())-year(now()), concat(year('0000-01-01'))
create table t5 select b from (select concat(b,'') b from t1) x
show create table t5
drop table if exists t1, t2, t3, t4, t5
set sql_mode=default
select 999999999999999999999999999999999999999999999999999999999999999999999999999999999
select 123456789012345678901234567890123456789012345678901234567890123456789 % 10, 1e65+0.0
create table t1 (d decimal(65,0))
insert into t1 values (999999999999999999999999999999999999999999999999999999999999999999999999)
select cast('999999999999999999999999999999999999999999999999999999999999999999999999' as decimal(65)), cast('999999999999999999999999999999999999999999999999999999999999999999999999' as decimal(65))=1
set @a=999999999999999999999999999999999999999999999999999999999999999999999999999999999
select @a, @a=99999999999999999999999999999999999999999999999999999999999999999
select @a+@a
select log(3,9), log10(18), pi(), pi()+0, exp(750)
select cot(0)
select degrees(1e307)
select ln(0), log2(-1)
show warnings
create table t2 (f float(7,2), g double(8,3), h float)
insert into t2 values (45.63,1.5,1.1),(147.58,2,2.2)
select sum(f), avg(f), min(f), f+1, sum(g), avg(g), max(g), g*2, f+g, sum(h), ifnull(f,1), coalesce(g,1), concat(f), round(f,1), abs(f), -f, h+0 from t2 group by f,g,h
select sum(f),avg(f),sum(g),avg(g),sum(h) from t2
select round(4, cast(-2 as unsigned)), round(4, 18446744073709551614), round(4, -2), round(1.5, -9223372036854775808), round(1.5, 9223372036854775808), truncate(.1, null), round(1.234, null)
create table t3 (f1 decimal(3,1))
insert into t3 values (0),(1)
select round(f1,f1), truncate(f1,1-f1), round(123.456e0,f1) from t3
select cast(time'-10:10:59.5' as signed), time'10:10:59.5'+0, cast(timestamp'2020-01-01 23:59:59.5' as signed)
create table t4 (i int, b bigint)
insert into t4 values (time'01:59:59.5', timestamp'2020-01-01 23:59:59.5')
select * from t4
select date_add(time'00:00:00.0', interval 10.1 second), time'10:00:00' + interval 1.1 second, date_add('2020-01-01', interval 1.1 second), timestamp'2020-01-01 00:00:00'+interval 1.25 second
set names utf8mb4 collate utf8mb4_general_ci
set div_precision_increment=6
select 1/3, 5.55/2, avg(1), avg(1.5), 1e0/3
select avg(f), f/3 from t2 group by f
set div_precision_increment=0
set div_precision_increment=4
select log(1,9), log(2,8), log(10,1000), log2(8), log10(1000), ln(2), log(0.1)
drop table if exists t1, t2, t3, t4
set sql_mode=default
create table t(id int, a varbinary(32), b varbinary(32), c varchar(10), d int)
insert into t values (1,x'59',x'6a','3',5),(2,x'5939a998',x'6ac35d2a','12',9),(3,x'5939',null,'7',1),(4,'','','',0)
select id, hex(a&b),hex(a|b),hex(a^b),hex(~a),hex(a<<3),hex(b>>3),hex(a<<9),hex(b>>12),hex(a<<100),bit_count(a) from t
select hex(a & x'0f') from t where id=1
select hex(a & 15), hex(a & d), a | null, null ^ a, hex(a << null), c & d, ~c from t
select hex(a & b) from t where id=3
select hex(_binary'ab' & 'cd'), hex(_binary'ab' & _binary'cd'), hex(x'41' | x'42'), hex(x'41' | _binary'b'), ~x'41', x'41' << 1, hex(binary 'ab' << 4)
select hex(a & x'0f0f') from t where id=1
select hex(a ^ b'1') from t where id=1
select 'b%a' like '%%a' escape '%', '%a' like '%%a' escape '%', 'b_a' like '__a' escape '_', '_a' like '__a' escape '_', 'xa' like '_a%' escape '%', 'a%' like 'a%' escape '%', 'a\\' like '_\\' escape '_', 'a\\b' like 'a\\b' escape '%', '%%' like '%%%%' escape '%'
create table m (a time(2), b datetime(3), c timestamp, d date, e time)
insert into m values ('10:10:10.999','2001-01-01 10:10:10.999999','2001-01-01 23:59:59.9999','2001-01-01 23:59:59.99','-10:10:59.9999'),(101010.999,20010101101010.9999,20010101101010.9999,20010101101010.9999,time'10:10:10.999999')
select * from m
insert into m(a,e) values (timestamp'2001-01-01 10:10:10.999999',timestamp'2001-01-01 10:10:10.999999')
insert into m(b,c) select b,b from m
update m set e=a
select * from m
select cast('10:10:10.999999' as time(2)), cast(20010101101010.9999 as datetime), maketime(1,2,3.9999999), timestamp'2001-01-01 10:10:10.9999999', cast(time'10:10:10.999' as time), sec_to_time(3.9999999)
set sql_mode=default
create table t5 (d date)
insert into t5 values ('2001-01-01'),('2001-01-02'),('0001-01-01')
select d=20010101, d=20010101000000 from t5
set @iv=20010101
prepare s from 'select d=? a from t5'
execute s using @iv
set @i2=20010102
execute s using @i2
set @tn=20010101000000
execute s using @tn
set @dv=20010101.0
execute s using @dv
create table tt(f1 time)
insert into tt values('23:38:57')
select timestamp(f1,'1') > 0 from tt
select time('10000090000:10:10'), time('-10000090000:10:10'), time('839:00:00'), least(time'00:00:00.1', time'00:00:00.12') a, greatest(time'00:00:00.1', time'00:00:00.12') , least(timestamp'2001-01-01 00:00:00.1', timestamp'2002-01-01 00:00:00')
select unix_timestamp('a'), unix_timestamp('2001-01-01'), unix_timestamp('2001-01-01 00:00:00.5'), timestampadd(year,1.2e308,'1995-01-05 06:32:20.859724'), timestampadd(minute,1e19,'1995-01-05')
create table g(a int, a1 varchar(10))
insert into g values (0,'a'),(0,'b'),(1,'c')
select group_concat(a1 order by (a)), group_concat(a1 order by a), group_concat(a1 order by a desc), group_concat(a1 order by (a in (1,2,3))) from g
drop table if exists g, m, t, t5, tt, u
set sql_mode=default
drop table if exists t1,r
create table t1(t tinyint, s smallint, i int, b bigint, u int unsigned)
insert into t1 values(1,2,3,4,5)
create table r as select coalesce(t,1) a1, coalesce(i,0) a2, ifnull(i,1) a3, if(i>1,i,0) a4, case when i then i else 0 end a5, greatest(i,1) a6, coalesce(i,s) a7, coalesce(t,s) a8, if(1,t,s) a9, coalesce(i,100000000000) a11, if(t,1,2) a12, coalesce(1,2) a13, nullif(i,1) a14, ifnull(1,i) a15, coalesce(u,1) a16, coalesce(i,length('a')) a17, if(t,t,1) a18, case t when 1 then t else 1000 end a19, greatest(t,1) a20, coalesce(i+1,1) a21, coalesce((select max(i) from t1),0) a22, if(t,'a',i) a23 from t1
drop table if exists r, t1
set sql_mode=default
drop table if exists b,x1,x2,x3,x4,x5
drop view if exists w1
create table b(t tinyint, s smallint not null, m mediumint, i int, l bigint, u int unsigned, d decimal(10,3), c char(5) not null, dt datetime)
insert into b values (1,2,3,4,5,6,7.5,'x','2004-01-01')
create table x1 as select 1 a, -5 b, 12345678901 c, 'x' d, 1.5 e, 1e3 f, now() g, curdate() h, true i, null j, 1=1 k, concat('a',1) l
create table x2 as select t+1, s+1, m*2, i+1, l+1, u+1, d+1, d*2, d/3, t/3, i/i, -i, -t, s, c, concat(c,i), i=1, u-1 , i%3, i div 2, abs(i), d*d from b
show create table x2
set sql_mode='NO_ZERO_DATE'
create table x3 as select ifnull(t,1), ifnull(s,i), coalesce(i,l), if(1,t,s), case when 1 then 1 else 2 end, greatest(t,s), least(1,2), count(*), sum(i), avg(i), sum(d), avg(d), max(c), min(i), sum(1.5e0), length(c), year(dt), round(d,1), floor(d), ceil(1.5), mod(i,2), nullif(i,1), ifnull(d,1) from b
create table x4 as select 1 union select 200000000000
show create table x4
create table x5 as select 1 a union select 'abc' union select 1.5
set sql_mode=default
create view w1 as select 1 a,'x' b,1.5 c, count(*) d from b
desc w1
create table n2(i int, d date)
insert into n2 values (1,'2004-01-01'),(2,'2004-01-02')
select * from n2 where i='1x'
show warnings
select * from n2 where i='x'
show warnings
select i+'1x' from n2
show warnings
select 'a'+1, 'b'='b', '5 '=5
show warnings
update n2 set i=5 where i='x'
update n2 set i='5'+'x'
select sum('a') from n2
show warnings
select * from n2 where d='2004-01-01x'
show warnings
select * from n2 where d in ('2004-01-01','19772-07-29')
select * from n2 where d > 5
select * from n2 where d between '2004-01-01' and 'x'
select * from n2 where i in ('1','2x')
show warnings
select if('a',1,2), not 'a', 'a' and 1
show warnings
drop table n2
drop view if exists w1
drop table if exists b, n2, x1, x2, x3, x4, x5
set sql_mode=default
select cast(1 as char(2) binary) select cast(1 as char(2)) select cast(1 as binary(2)) select cast(1 as char(2) character set binary) select cast(1 as char(2) character set utf8mb4 binary)
set sql_mode=default
