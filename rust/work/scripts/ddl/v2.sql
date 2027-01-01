drop database if exists ddlv; create database ddlv; use ddlv;
create table t (a int primary key, b varchar(20), c decimal(10,2), d datetime, f double, e int not null, inv int invisible);create table u (a int, x int, b varchar(10));create table w (a int, g int);
create view v0 as select * from (select a, b from t) x;
show create view v0\G
create view v1 as select x.a from (select * from t) x;
show create view v1\G
create view v2 as select x.p, x.q from (select a, b from t) x(p,q);
show create view v2\G
create view v3 as select * from (select 1 as a union select 2) x;
show create view v3\G
create view v4 as with c as (select a from t) select * from c;
show create view v4\G
create view v5 as with c(z) as (select a from t) select z from c;
show create view v5\G
create view v6 as with c as (select a from t), d as (select a from c) select * from d, c;
show create view v6\G
create view v7 as with recursive c as (select 1 as n union all select n+1 from c where n < 5) select * from c;
show create view v7\G
create view v8 as with recursive c(n) as (select 1 union all select n+1 from c where n < 5) select n from c x;
show create view v8\G
create view v9 as select a from t union select a from u;
show create view v9\G
create view v10 as select a from t union all select x from u;
show create view v10\G
create view v11 as select a from t union select a from u order by a limit 3;
show create view v11\G
create view v12 as select a from t union select a from u order by 1 desc;
show create view v12\G
create view v13 as (select a from t limit 1) union (select a from u order by a limit 2);
show create view v13\G
create view v14 as (select a from t) union (select a from u);
show create view v14\G
create view v15 as select a from t union select a from u union all select a from w;
show create view v15\G
create view v16 as select a from t except select a from u;
show create view v16\G
create view v17 as select a from t intersect select a from u;
show create view v17\G
create view v18 as select a from t union (select a from u intersect select a from w);
show create view v18\G
create view v19 as select a, row_number() over (order by a) rn from t;
show create view v19\G
create view v20 as select a, row_number() over (partition by b order by a desc) rn from t;
show create view v20\G
create view v21 as select a, rank() over w1 from t window w1 as (order by a);
show create view v21\G
create view v22 as select a, rank() over (w1 order by a) from t window w1 as (partition by b);
show create view v22\G
create view v23 as select sum(a) over () from t;
show create view v23\G
create view v24 as select sum(a) over (order by a rows between unbounded preceding and current row) from t;
show create view v24\G
create view v25 as select sum(a) over (order by a rows between 1 preceding and 2 following) s from t;
show create view v25\G
create view v26 as select sum(a) over (order by a rows 1 preceding) s from t;
show create view v26\G
create view v27 as select sum(a) over (order by a range between interval 1 day preceding and current row) s from t;
show create view v27\G
create view v28 as select sum(a) over (order by d range between interval 1 day preceding and current row) s from t;
show create view v28\G
create view v29 as select lag(a) over (order by a), lag(a,2) over (order by a), lead(a,1,0) over (order by a), first_value(a) over (order by a), last_value(a) over (order by a), nth_value(a,2) over (order by a), ntile(3) over (order by a), cume_dist() over (order by a), percent_rank() over (order by a), dense_rank() over (order by a) from t;
show create view v29\G
create view v30 as select count(*) over (partition by b) n from t;
show create view v30\G
create view v31 as select case when a=1 then 'x' else 'y' end, case a when 1 then 2 end from t;
show create view v31\G
create view v32 as select if(a>1,'a','b'), ifnull(a,0), nullif(a,1), coalesce(a,b) from t;
show create view v32\G
create view v33 as select concat(b,'x'), concat_ws(',',a,b), upper(b), lower(b), ucase(b), left(b,2), right(b,2), substring(b,1,2), substring(b from 2), substr(b,1), mid(b,1,2), trim(b), trim(both 'x' from b), trim(leading from b), ltrim(b), length(b), char_length(b), character_length(b), octet_length(b), replace(b,'a','b'), reverse(b), repeat(b,2), lpad(b,5,'x'), instr(b,'a'), locate('a',b), position('a' in b) from t;
show create view v33\G
create view v34 as select now(), current_timestamp, current_timestamp(), now(3), current_date, curdate(), curtime(), current_time(2), sysdate(), utc_timestamp(), utc_date(), utc_time(), localtime, localtimestamp(2);
show create view v34\G
create view v35 as select year(d), month(d), day(d), dayofmonth(d), hour(d), minute(d), second(d), date(d), time(d), dayofweek(d), dayname(d), quarter(d), week(d), week(d,1), last_day(d), to_days(d), unix_timestamp(d), from_unixtime(a), date_format(d,'%Y'), extract(year from d), timestamp(d), weekofyear(d) from t;
show create view v35\G
create view v36 as select d + interval 1 day, date_add(d, interval 2 month), date_sub(d, interval a hour), adddate(d, 1), d - interval 1 year, timestampdiff(day, d, now()), timestampadd(hour,1,d), datediff(d, now()), interval 1 day + d from t;
show create view v36\G
create view v37 as select cast(a as char), cast(a as char(10)), cast(b as signed), cast(b as unsigned), cast(a as decimal(10,2)), cast(b as date), cast(b as datetime), cast(b as datetime(3)), cast(b as json), cast(a as double), cast(a as float), cast(b as binary), binary b, convert(b, char), convert(b using latin1), cast(b as char character set latin1), cast(a as year), cast(a as decimal) from t;
show create view v37\G
create view v38 as select b collate utf8mb4_bin, _latin1'x', _utf8mb4'y' collate utf8mb4_bin, n'z' from t;
show create view v38\G
create view v39 as select user(), current_user(), current_user, database(), schema(), version(), connection_id(), last_insert_id(), found_rows(), row_count(), session_user();
show create view v39\G
create view v40 as select abs(a), ceil(a), ceiling(a), floor(a), round(a), round(a,2), truncate(a,1), mod(a,2), pow(a,2), power(a,2), sqrt(a), rand(), rand(1), sign(a), pi(), greatest(a,1), least(a,1), log(a), log(2,a), log10(a), exp(a), crc32(b), md5(b), sha1(b), sha(b), sha2(b,256), hex(b), unhex(b), bin(a), oct(a), conv(a,10,2), ascii(b), char(65), char(65 using utf8mb4), ord(b), format(a,2), space(3), strcmp(a,b), soundex(b), field(a,1,2), elt(1,'a','b'), find_in_set('a',b), interval(a,1,2), atan(a), atan2(a,1), atan(a,1) from t;
show create view v40\G
create view v41 as select b->'$.a', b->>'$.a', json_extract(b,'$.a'), json_object('a',a), json_array(a,b), json_unquote(b), 1 member of (b), json_value(b,'$.a') from t;
show create view v41\G
create view v42 as select isnull(a), a is null, a <=> 1, a <> 1, a != 1 from t;
show create view v42\G
create view v43 as select uuid(), uuid_to_bin(uuid()), inet_aton('1.2.3.4'), sleep(0), benchmark(1,1), any_value(a), values(a) from t;
show create view v43\G
create view v44 as select default(a), default(t.b) from t;
show create view v44\G
create view v45 as select grouping(b) from t group by b with rollup;
show create view v45\G
create view v46 as select a from t use index (primary);
show create view v46\G
create view v47 as select a from t force index (primary) where a=1;
show create view v47\G
create view v48 as select a from t ignore index for join (primary);
show create view v48\G
create view v49 as select /*+ max_execution_time(100) */ a from t;
show create view v49\G
create view v50 as select sql_no_cache a from t;
show create view v50\G
create view v51 as select sql_calc_found_rows a from t;
show create view v51\G
create view v52 as select sql_big_result a from t;
show create view v52\G
create view v53 as select all a from t;
show create view v53\G
create view v54 as select mysql.user.host from mysql.user;
show create view v54\G
create view v55 as select ddlv.t.a from ddlv.t;
show create view v55\G
create view v56 as select z.a from ddlv.t z;
show create view v56\G
create view v57 as select a from dual;
show create view v57\G
create view v58 as select 1 from dual where 1;
show create view v58\G
create view v59 as select 1 from dual where 1=1 order by 1;
show create view v59\G
create view v60 as select a from t order by 1;
show create view v60\G
create view v61 as select a+1 from t order by 1;
show create view v61\G
create view v62 as select a+1 as q from t order by q;
show create view v62\G
create view v63 as select a+1 from t order by a+1;
show create view v63\G
create view v64 as select b, a+1 from t group by a+1, b;
show create view v64\G
create view v65 as select b, sum(a) s from t group by 1 order by s;
show create view v65\G
create view v66 as select t.a, u.a from t, u;
show create view v66\G
create view v67 as select a+1, a+1 from t;
show create view v67\G
create view v68 as select a, a from t;
show create view v68\G
create view v69 as select 'it''s', "dq", 'back\\slash', 'nl\n', '', ' ';
show create view v69\G
create view v70 as select `a` `back``tick` from t;
show create view v70\G
create view v71 as select a, exists(select 1 from u) from t;
show create view v71\G
create view v72 as select (select 1), (select a from t limit 1);
show create view v72\G
create view v73 as select (select 1 union select 2);
show create view v73\G
create view v74 as select * from t, lateral (select x from u where u.a=t.a) l;
show create view v74\G
create view v75 as select * from json_table('[1]', '$[*]' columns (id for ordinality, v int path '$')) j;
show create view v75\G
create view v76 as values row(1,2), row(3,4);
show create view v76\G
create view v77 as table t;
show create view v77\G
create view v78 as select * from (values row(1,2)) v(a,b);
show create view v78\G
create view v79 as (select a from t);
show create view v79\G
create view v80 as (select a from t) order by a limit 2;
show create view v80\G
create view v81 as select a from t where a=1 and (b=2 or c=3) and true;
show create view v81\G
create view v82 as select a from t where 1;
show create view v82\G
create view v83 as select a from t where a+1;
show create view v83\G
create view v84 as select a from t where match(b) against ('x');
show create view v84\G
create view v85 as select 1 as `a b`, a from t;
show create view v85\G
create view v86 as select a from t group by a having a > 1;
show create view v86\G
create view v87 as select a from t where b = "x" and a = 1.0 and a = 0x10 and a = -5 and a = +5;
show create view v87\G
create view v88 as select 1 = 1 = 1, 1 < 2, (1,2) = (1,2);
show create view v88\G
create view v89 as select char(65,66), 10000000000, 18446744073709551615, 1.50, .5, 1e-3, 1.5e10;
show create view v89\G
drop database ddlv;
