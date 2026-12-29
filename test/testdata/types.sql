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
show create table t10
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
select upper(binary 'a'), lower(cast('A' as binary)), hex(left(x'c3a9',1)), hex(right(x'c3a9',1)), hex(substring(x'c3a9c3a9',2,2)), hex(reverse(x'c3a9')), hex(lpad(x'c3a9',3,'a')), hex(rpad(x'c3a9',3,'a')), char_length(x'c3a9')
select hex(insert(x'c3a9',1,1,'z')), locate(x'a9',x'c3a9'), instr(x'c3a9',x'a9'), hex(replace(x'c3a9',x'a9','b')), hex(substring_index(x'c3a9a9',x'a9',1)), hex(repeat(x'c3',2)), hex(trim(x'20c320')), hex(quote(x'c3a9'))
create table b(v varbinary(10), c char(5))
insert into b values (x'c3a9c3a9','é')
select hex(left(v,1)), hex(substring(v,2)), char_length(v), char_length(c), hex(left(concat(v,c),3)), hex(upper(v)), v=c, v like 'é%', hex(mid(v,2,1)) from b
select ascii(right(v,1)), ord(right(v,1)), ord(c), hex(c), hex(v) from b
select hex(max(v)), hex(group_concat(v)) from b
create view w1 as select * from (select 1,2) dt(foo,bar) join (select m from (select k+2 as l from (select 1) as dt(k)) as dt2(m)) as x(n)
select * from w1
show create view w1
create view w2 as select d.q from (values row(1),row(2)) d(q) where q in (select x from (select 1) t(x))
select * from w2
select collation(left(x'41',1)), collation(upper(binary 'a')), locate('B','abc'), locate(x'42','abc'), locate(binary 'B','abc'), instr('abc',x'42'), locate(x'62',binary 'abc',1), left('é',1), lpad('é',3,x'41'), reverse(null), left(x'41',null)
select lower(cast("A" as binary)), lower(binary "A"), lower(convert("A",binary)),lower(v) from (select x'41' v) t
create table bb as select left(v,2) a, substring(v,1,3) b, lpad(v,12,'x') c, reverse(v) d, upper(v) e from b
show create table bb
drop view if exists w1, w2
drop table if exists b, bb
set sql_mode=default
select aes_encrypt('my_text','k','','invalid')
select aes_encrypt('my_text','k','','pbkdf2_hmac','salt','100')
select aes_encrypt('my_text','k','','pbkdf2_hmac','salt','65536')
select aes_encrypt('my_text','k','','pbkdf2_hmac','salt','aa')
select aes_encrypt('my_text','k',null,repeat('1',300))
select aes_encrypt('my_text','k',null,'pbkdf2_hmac',repeat('1',300))
select hex(aes_encrypt('my_text','k',''))
show warnings
select hex(aes_encrypt('my_text','k',null))
show warnings
select hex(aes_encrypt('my_text','k','','pbkdf2_hmac'))
show warnings
select hex(aes_encrypt('my_text','k','','pbkdf2_hmac','salt'))
select hex(aes_encrypt('my_text','k','','pbkdf2_hmac',null))
select hex(aes_encrypt('my_text','k','','pbkdf2_hmac','salt',10001))
select hex(aes_encrypt('my_text','k','','pbkdf2_hmac','salt',null))
select hex(aes_encrypt('my_text','k','','hkdf'))
select hex(aes_encrypt('my_text','k','','hkdf','salt'))
select hex(aes_encrypt('my_text','k','','hkdf','salt','info'))
select hex(aes_encrypt('my_text','k','',null))
select aes_decrypt(aes_encrypt('my_text','k','','hkdf','salt','info'),'k','','hkdf','salt','info')
select aes_decrypt(aes_encrypt('my_text','k','','hkdf','salt','info'),'k','','hkdf','salt','inf')
set @t='The quick brown fox jumps over the lazy dog', @k='0123456789abcdefghijklmnopqrstuvwxyz', @iv='ABCDEFGHIJKLMNOPQRS'
set block_encryption_mode='aes-192-ecb'
select hex(aes_encrypt(@t,@k)), aes_decrypt(aes_encrypt(@t,@k),@k)
set block_encryption_mode='aes-256-ecb'
select hex(aes_encrypt(@t,@k)), aes_decrypt(aes_encrypt(@t,@k),@k)
set block_encryption_mode='aes-128-cbc'
select hex(aes_encrypt(@t,@k,@iv)), aes_decrypt(aes_encrypt(@t,@k,@iv),@k,@iv)
set block_encryption_mode='aes-256-cbc'
select hex(aes_encrypt(@t,@k,@iv)), aes_decrypt(aes_encrypt(@t,@k,@iv),@k,@iv)
select aes_encrypt(@t,@k)
select aes_encrypt(@t,@k,'short')
select aes_encrypt(@t,@k,null)
select aes_decrypt('abc',@k,@iv)
select hex(aes_encrypt(null,@k,@iv))
select aes_decrypt(aes_encrypt(@t,@k,@iv),'other',@iv)
set block_encryption_mode='aes-128-ofb'
select hex(aes_encrypt(@t,@k,@iv)), aes_decrypt(aes_encrypt(@t,@k,@iv),@k,@iv)
set block_encryption_mode='aes-192-cfb1'
select hex(aes_encrypt(@t,@k,@iv)), aes_decrypt(aes_encrypt(@t,@k,@iv),@k,@iv)
set block_encryption_mode='aes-256-cfb8'
select hex(aes_encrypt(@t,@k,@iv)), aes_decrypt(aes_encrypt(@t,@k,@iv),@k,@iv)
set block_encryption_mode='AES-256-CFB128'
select hex(aes_encrypt(@t,@k,@iv)), aes_decrypt(aes_encrypt(@t,@k,@iv),@k,@iv)
select @@block_encryption_mode, @@global.block_encryption_mode
select hex(aes_encrypt('',@k,@iv)), hex(aes_encrypt(@t,@k,@iv,'hkdf'))
set block_encryption_mode='aes-512-cbc'
set block_encryption_mode=2
select @@block_encryption_mode
set block_encryption_mode=default
select @@block_encryption_mode
prepare s from 'select hex(aes_encrypt(?,?,?))'
execute s using @t,@k,@iv
set block_encryption_mode='aes-128-cbc'
execute s using @t,@k,@iv
set sql_mode=default
create table y(f year, key(f))
insert into y values (2020),(0),(1999),(1970),(2069)
select f from y where f=20
select f from y where f=0
select f from y where f=99
select f from y where f=70
select f from y where f=69
select f from y where f>70
select f from y where f in (20,99)
select f from y where f between 20 and 99
select f from y where f=1
select f from y where 20=f
prepare s from 'select f from y where f=?'
set @a=20
execute s using @a
drop table if exists y
set sql_mode=default
create table t1(a int primary key, e time, e3 time(3))
insert into t1 values (1,'900:00:00',null)
insert into t1 values (1,'839:00:00',null)
insert into t1 values (1,9000000,null)
insert into t1 values (1,'2020-01-01 900:00:00',null)
insert into t1 values (1,'10:70:00',null)
insert into t1 values(1,'-900:00:00',0)
insert into t1 values (1,107000,null)
insert into t1 values (1,'x',null)
insert into t1 values (1,'35 10:00:00',null)
insert ignore into t1 values (3,'900:00:00',null),(4,9000000,null),(5,'10:70:00',2)
show warnings
set sql_mode=''
insert into t1 values (6,'900:00:00',null),(7,9000000,null)
show warnings
drop table if exists t1
set sql_mode=default
select 'ar_AE', format(1234567890.5,1,'ar_AE')
select 'ar_BH', format(1234567890.5,1,'ar_BH')
select 'ar_DZ', format(1234567890.5,1,'ar_DZ')
select 'ar_EG', format(1234567890.5,1,'ar_EG')
select 'ar_IN', format(1234567890.5,1,'ar_IN')
select 'ar_IQ', format(1234567890.5,1,'ar_IQ')
select 'ar_JO', format(1234567890.5,1,'ar_JO')
select 'ar_KW', format(1234567890.5,1,'ar_KW')
select 'ar_LB', format(1234567890.5,1,'ar_LB')
select 'ar_LY', format(1234567890.5,1,'ar_LY')
select 'ar_MA', format(1234567890.5,1,'ar_MA')
select 'ar_OM', format(1234567890.5,1,'ar_OM')
select 'ar_QA', format(1234567890.5,1,'ar_QA')
select 'ar_SA', format(1234567890.5,1,'ar_SA')
select 'ar_SD', format(1234567890.5,1,'ar_SD')
select 'ar_SY', format(1234567890.5,1,'ar_SY')
select 'ar_TN', format(1234567890.5,1,'ar_TN')
select 'ar_YE', format(1234567890.5,1,'ar_YE')
select 'be_BY', format(1234567890.5,1,'be_BY')
select 'bg_BG', format(1234567890.5,1,'bg_BG')
select 'ca_ES', format(1234567890.5,1,'ca_ES')
select 'cs_CZ', format(1234567890.5,1,'cs_CZ')
select 'da_DK', format(1234567890.5,1,'da_DK')
select 'de_AT', format(1234567890.5,1,'de_AT')
select 'de_BE', format(1234567890.5,1,'de_BE')
select 'de_CH', format(1234567890.5,1,'de_CH')
select 'de_DE', format(1234567890.5,1,'de_DE')
select 'de_LU', format(1234567890.5,1,'de_LU')
select 'el_GR', format(1234567890.5,1,'el_GR')
select 'en_AU', format(1234567890.5,1,'en_AU')
select 'en_CA', format(1234567890.5,1,'en_CA')
select 'en_GB', format(1234567890.5,1,'en_GB')
select 'en_IN', format(1234567890.5,1,'en_IN')
select 'en_NZ', format(1234567890.5,1,'en_NZ')
select 'en_PH', format(1234567890.5,1,'en_PH')
select 'en_US', format(1234567890.5,1,'en_US')
select 'en_ZA', format(1234567890.5,1,'en_ZA')
select 'en_ZW', format(1234567890.5,1,'en_ZW')
select 'es_AR', format(1234567890.5,1,'es_AR')
select 'es_BO', format(1234567890.5,1,'es_BO')
select 'es_CL', format(1234567890.5,1,'es_CL')
select 'es_CO', format(1234567890.5,1,'es_CO')
select 'es_CR', format(1234567890.5,1,'es_CR')
select 'es_DO', format(1234567890.5,1,'es_DO')
select 'es_EC', format(1234567890.5,1,'es_EC')
select 'es_ES', format(1234567890.5,1,'es_ES')
select 'es_GT', format(1234567890.5,1,'es_GT')
select 'es_HN', format(1234567890.5,1,'es_HN')
select 'es_MX', format(1234567890.5,1,'es_MX')
select 'es_NI', format(1234567890.5,1,'es_NI')
select 'es_PA', format(1234567890.5,1,'es_PA')
select 'es_PE', format(1234567890.5,1,'es_PE')
select 'es_PR', format(1234567890.5,1,'es_PR')
select 'es_PY', format(1234567890.5,1,'es_PY')
select 'es_SV', format(1234567890.5,1,'es_SV')
select 'es_US', format(1234567890.5,1,'es_US')
select 'es_UY', format(1234567890.5,1,'es_UY')
select 'es_VE', format(1234567890.5,1,'es_VE')
select 'et_EE', format(1234567890.5,1,'et_EE')
select 'eu_ES', format(1234567890.5,1,'eu_ES')
select 'fi_FI', format(1234567890.5,1,'fi_FI')
select 'fo_FO', format(1234567890.5,1,'fo_FO')
select 'fr_BE', format(1234567890.5,1,'fr_BE')
select 'fr_CA', format(1234567890.5,1,'fr_CA')
select 'fr_CH', format(1234567890.5,1,'fr_CH')
select 'fr_FR', format(1234567890.5,1,'fr_FR')
select 'fr_LU', format(1234567890.5,1,'fr_LU')
select 'gl_ES', format(1234567890.5,1,'gl_ES')
select 'gu_IN', format(1234567890.5,1,'gu_IN')
select 'he_IL', format(1234567890.5,1,'he_IL')
select 'hi_IN', format(1234567890.5,1,'hi_IN')
select 'hr_HR', format(1234567890.5,1,'hr_HR')
select 'hu_HU', format(1234567890.5,1,'hu_HU')
select 'id_ID', format(1234567890.5,1,'id_ID')
select 'is_IS', format(1234567890.5,1,'is_IS')
select 'it_CH', format(1234567890.5,1,'it_CH')
select 'it_IT', format(1234567890.5,1,'it_IT')
select 'ja_JP', format(1234567890.5,1,'ja_JP')
select 'ko_KR', format(1234567890.5,1,'ko_KR')
select 'lt_LT', format(1234567890.5,1,'lt_LT')
select 'lv_LV', format(1234567890.5,1,'lv_LV')
select 'mk_MK', format(1234567890.5,1,'mk_MK')
select 'mn_MN', format(1234567890.5,1,'mn_MN')
select 'ms_MY', format(1234567890.5,1,'ms_MY')
select 'nb_NO', format(1234567890.5,1,'nb_NO')
select 'nl_BE', format(1234567890.5,1,'nl_BE')
select 'nl_NL', format(1234567890.5,1,'nl_NL')
select 'no_NO', format(1234567890.5,1,'no_NO')
select 'pl_PL', format(1234567890.5,1,'pl_PL')
select 'pt_BR', format(1234567890.5,1,'pt_BR')
select 'pt_PT', format(1234567890.5,1,'pt_PT')
select 'rm_CH', format(1234567890.5,1,'rm_CH')
select 'ro_RO', format(1234567890.5,1,'ro_RO')
select 'ru_RU', format(1234567890.5,1,'ru_RU')
select 'ru_UA', format(1234567890.5,1,'ru_UA')
select 'sk_SK', format(1234567890.5,1,'sk_SK')
select 'sl_SI', format(1234567890.5,1,'sl_SI')
select 'sq_AL', format(1234567890.5,1,'sq_AL')
select 'sr_RS', format(1234567890.5,1,'sr_RS')
select 'sv_FI', format(1234567890.5,1,'sv_FI')
select 'sv_SE', format(1234567890.5,1,'sv_SE')
select 'ta_IN', format(1234567890.5,1,'ta_IN')
select 'te_IN', format(1234567890.5,1,'te_IN')
select 'th_TH', format(1234567890.5,1,'th_TH')
select 'tr_TR', format(1234567890.5,1,'tr_TR')
select 'uk_UA', format(1234567890.5,1,'uk_UA')
select 'ur_PK', format(1234567890.5,1,'ur_PK')
select 'vi_VN', format(1234567890.5,1,'vi_VN')
select 'zh_CN', format(1234567890.5,1,'zh_CN')
select 'zh_HK', format(1234567890.5,1,'zh_HK')
select 'zh_TW', format(1234567890.5,1,'zh_TW')
show warnings
select format(12345.5,1,'xx_YY')
show warnings
select format(12345.5,1,null)
show warnings
select format(1234.5,1,'DE_de'), format(1234.5,1,'0')
show warnings
select format(1234,0,'be_BY'), format(-1234567.5,2,'hi_IN')
set sql_mode=default
create table t1(a int primary key, b varchar(10), c datetime(3), d decimal(10,2), e time, f year, g enum('a','b'), h set('x','y'), j json, k timestamp null, l bit(5), m float, n double, o tinyint(1), u bigint unsigned, bb blob)
insert into t1 values (1,'abc','2020-01-02 03:04:05.678',1.25,'10:11:12',2020,'b','x,y','{"a":1}','2020-01-01 00:00:00',b'101',1.5,2.5,1,18446744073709551615,x'00ff'),(2,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null)
select a+0,b+0,c+0,d+0,e+0,f+0,g+0,h+0,k+0,l+0,m+0,n+0,o+0,u+0 from t1
select max(b),max(c),max(d),max(e),max(f),max(g),max(h),max(k),max(l)+0,max(m),max(n),max(o),max(u),hex(max(bb)) from t1
select min(g),min(h),sum(g),sum(h),sum(c),sum(e),sum(f),sum(l),avg(e),avg(c),sum(b),sum(k) from t1
select c>'2020-01-02', c='2020-01-02 03:04:05.678', c=20200102030405.678, e>'10:11', e=101112, f=20, f='2020', g='b', g=2, h='x,y', h=3, k<now(), d='1.25', u>1, u=-1, l=5, bb=x'00ff', j=json_object('a',1) from t1 where a=1
select ifnull(c,1), coalesce(e,'x'), if(a=1,c,e), case a when 1 then d else m end, nullif(d,1.25), greatest(c,k), least(e,'09:00:00'), ifnull(g,'z'), ifnull(j,'null') from t1
select date(c),time(c),hour(e),minute(e),second(c),microsecond(c),year(k),month(c),day(c),dayname(c),monthname(c),quarter(c),week(c),weekday(c),dayofweek(c),dayofyear(c),unix_timestamp(k),date_format(c,'%H:%i:%s.%f %p %r %T %j %U %u %V %v %X %x %a %b %c %D %e %y %%') from t1 where a=1
select c+interval 1 day, c-interval 1 month, e+interval 1 hour, date_add(c, interval '1:30' minute_second), adddate(c,3), addtime(c,'1:1:1'), subtime(e,'20:00:00'), timediff(c,k), datediff(c,k), timestampadd(week,1,c), makedate(2020,60), time_format(e,'%k %l'), time_to_sec(e), from_unixtime(1577836800.5), from_unixtime(1577836800,'%Y') from t1 where a=1
select * from t1 where b like 'A%'
select * from t1 where b like binary 'A%'
select count(*) from t1 where b collate utf8mb4_bin = 'ABC'
select count(*) from t1 where b = 'ABC'
update t1 set b='toolongtoolong' where a=1
update t1 set d=123456789.123 where a=1
update t1 set d='1.239' where a=1
update t1 set f=1800
update t1 set g='q'
update t1 set o=300
update t1 set u=-1
update t1 set j='{x'
update t1 set e='900:00:00'
update t1 set l=64
insert ignore into t1(a,b,d,f,g,o,u,e) values (3,'toolongtoolong',123456789.123,1800,'q',300,-1,'900:00:00')
show warnings
select a,b,d,f,g,o,u,e from t1 where a=3
create table t2 as select a,b,c,d,e,f,g,h,j,k,l,m,n,o,u,bb, a+1 a1, d*2 d2, concat(b,'x') b2, now(3) n3, c+interval 1 day c2, if(a,b,c) i2, sum(d) sd, avg(a) aa, count(*) cc, max(g) mg, 1 one, 1.5 op, 'x' ox, null nn, m*2 m2, u+1 u1, date(c) dc, time(c) tc, cast(a as char) ca, cast(a as unsigned) cu from t1 group by a limit 0
show columns from t1
show full columns from t2 like '%2'
describe t1 b
select column_name,column_type,data_type,character_maximum_length,numeric_precision,numeric_scale,datetime_precision,is_nullable,column_key,extra from information_schema.columns where table_schema='p' and table_name='t1' order by ordinal_position
drop table if exists t1, t2
set sql_mode=default
create table t(d date, dt datetime(2), t time(1), i int, s varchar(30), y year, dc decimal(10,3), f double)
insert into t values('2020-01-02','2021-02-03 04:05:06.78','10:11:12.3',20200105,'2020-06-07',2020,1.5,2.5),(null,'2001-01-01','01:00:00',5,'abc',1999,7,0.1)
select least(d,i), greatest(d,i) from t
select least(d,s), greatest(d,s) from t where i>5
select least(d,dt), greatest(d,dt) from t
select least(t,'11:00'), greatest(t,'11:00') from t
select least(d,t) is null, greatest(dt,t) is null from t
select least(dt,20200101), greatest(dt,20200101) from t
select least(y,2010), greatest(y,'2010') from t
select least(cast('2020-01-01' as date), '20191231'), greatest(cast('2020-01-01' as date),'2020-01-01 10:00:00')
select greatest(cast('2020-01-01' as datetime), cast('2020-01-01 10:10:10' as datetime(3)))
select least(cast('10:00:00' as time), cast('09:00:00' as time)), least(cast('10:00:00' as time),'9:00:00')
select greatest(d,'2020-01-03') > '2020-01-02 10:00' from t
select least('2020-1-1', cast('2020-01-02' as date)), least(date'2020-01-02','2020-1-3')
select date_add(greatest(d,'2020-01-03'), interval 1 day) from t
select least(date'2020-01-02','abc')
select concat(greatest(d,'2020-01-03')), length(greatest(d,20200103)), greatest(d,'2020-01-03')='20200103' from t
select greatest(d,'2020-01-03 10:00:00') from t
select greatest(null,d,'x') from t
drop table if exists t, u
set sql_mode=default
create table a1 (a time(6))
insert into a1 values ('838:59:59.0000009')
insert into a1 values ('838:59:59.0000001'),('-838:59:59.0000004')
select * from a1
drop table a1
create table a1 (a timestamp(3) default current_timestamp)
create table a1 (a timestamp(3) default current_timestamp(6))
create table a1 (a datetime(3) default current_timestamp(0))
create table a1 (a timestamp(6) default current_timestamp(6) on update current_timestamp)
create table a1 (a timestamp(6) on update current_timestamp)
create table a1 (a timestamp default current_timestamp(0) on update current_timestamp(0))
show create table a1
drop table a1
create table a1 (a time(7))
create table a1 (a int default current_timestamp)
create table a1 (a int on update current_timestamp)
create table a1 (t3 time(3), dt2 datetime(2), d date, dt4 datetime(4))
insert into a1 values('10:10:10.123','2001-01-01 10:20:30.12','2002-03-04','2003-01-01 00:00:00.1234')
select if(1,d,dt2), if(1,dt2,d), concat(if(1,d,dt2)), case when 1 then d else dt4 end, coalesce(dt2,dt4), ifnull(d,dt4), concat(ifnull(dt2,d)) from a1
select if(1,t3,'x'), coalesce(t3,'x'), concat(if(1,dt4,'x')) from a1
select date(if(1, t3, dt2)) = curdate(), length(if(1,t3,dt2)), time(if(1,t3,dt2)), length(concat(coalesce(t3,dt2))) from a1
select cast(cast('10:10:20' as time)+interval 30 hour as datetime) > now(), cast('10:10:20' as time)+interval 30 hour
select cast(greatest(cast('2001-01-01 00:00:00.1' as datetime(6)),'2001-01-02 00:00:00.1') as signed), cast(least(dt2,'2001-01-02 00:00:00.1') as decimal(30,6)) from a1
create table a2 as select if(1,t3,dt2) a, coalesce(d,dt2) b, ifnull(t3,d) c, if(1,dt2,dt4) e, dt2+0 f, t3+0 g, t3*1.5 h, time(dt4) i, date(dt4) j, timestamp(dt4) k, addtime(dt2,'1:1:1') l, addtime(t3,'1:1:1') m, sec_to_time(1.25) n, now(3) o, curtime(2) p, max(dt4) q from a1 group by t3,d,dt2,dt4
show create table a2
select * from a1 where dt2=20010101102030.12
select * from a1 where dt2 between 20010101 and 20020101
select * from a1 where t3 in (101010.123,1)
drop table if exists a1, a2
set sql_mode=default
create table t1 (t1 timestamp, t2 timestamp null default null)
set timestamp=1000000000
insert into t1 values('2003-01-01 00:00:00',null),(20030101000000,now())
insert into t1 set t1=unix_timestamp('2003-01-01')
select * from t1
set @d=20001111
set @d=20001111101112
select year(@d), month(@d), hour(@d), minute(@d), second(@d), date(@d), timestamp(@d)
set @d='2000-11-11'
select year(@d), month(@d), day(@d)
set time_zone='+05:00'
create table t2 (d date, dt datetime, ts timestamp null)
insert into t2 values(cast('10:11:12' as time),cast('10:11:12' as time),cast('10:11:12' as time))
update t2 set dt=cast('50:00:00' as time)
select * from t2
select cast(cast('10:11:12' as time) as datetime), timestamp(cast('10:11:12' as time)), date(cast('10:11:12' as time)), cast('10:11:12' as time)=now()
create table t3 (a timestamp, b timestamp(6) not null default '2000-01-01', c datetime)
create table t4 as select a,b,if(1,a,b) d, coalesce(a,b) e, ifnull(b,a) f, max(a) g, min(b) h, if(1,a,c) i, (select max(b) from t3) j, case when 1 then a end k, greatest(a,a) l, cast(a as datetime) m, if(1,a,null) n from t3 group by a,b,c
show create table t4
create table t5 as select a from t3 union select b from t3
show create table t5
create table t6 as select a from t3 union select c from t3
show create table t6
create table t7 (a datetime(3) default (now()), b timestamp default (now(3)), c datetime(6) default(current_timestamp(6)))
create table t8 (a datetime(3) default now())
drop table if exists t1, t2, t3, t4, t5, t6, t7, t8
set sql_mode=default
set time_zone='+05:00'
create table t1 (a int, t1 timestamp not null default '2003-01-01 00:00:00', t2 timestamp null default '2004-01-01 00:00:00')
insert into t1(a) values (1)
insert into t1 values(2,default,default)
select * from t1
show create table t1
set time_zone='+07:00'
insert into t1(a) values(3)
select * from t1
show create table t1
drop table if exists t1
set sql_mode=default
