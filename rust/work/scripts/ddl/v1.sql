drop database if exists ddlv; create database ddlv; use ddlv;
create table t (a int primary key, b varchar(20), c decimal(10,2), d datetime, f double, e int not null, inv int invisible);create table u (a int, x int, b varchar(10));create table w (a int, g int);
create view v0 as select * from t;
show create view v0\G
create view v1 as select a, b from t;
show create view v1\G
create view v2 as select a as x, b y from t where a > 1 and b = 'abc';
show create view v2\G
create view v3 as select t.* , u.x from t, u where t.a=u.a;
show create view v3\G
create view v4 as select t.a from t join u on t.a=u.a;
show create view v4\G
create view v5 as select t.a from t inner join u on t.a=u.a and t.b=u.b join w on w.a=t.a;
show create view v5\G
create view v6 as select t.a from t left join u on t.a=u.a;
show create view v6\G
create view v7 as select t.a from t right join u on t.a=u.a;
show create view v7\G
create view v8 as select t.a from t left join (u join w on u.a=w.a) on t.a=u.a;
show create view v8\G
create view v9 as select t.a from t right join (u join w on u.a=w.a) on t.a=u.a left join w z on z.a=t.a;
show create view v9\G
create view v10 as select t.a, u.x from t join u using (a);
show create view v10\G
create view v11 as select * from t join u using (a);
show create view v11\G
create view v12 as select * from t left join u using (a);
show create view v12\G
create view v13 as select * from u right join w using (a);
show create view v13\G
create view v14 as select * from t natural join u;
show create view v14\G
create view v15 as select * from u natural join w;
show create view v15\G
create view v16 as select * from u natural left join w;
show create view v16\G
create view v17 as select t.a from t cross join u;
show create view v17\G
create view v18 as select t.a from t straight_join u;
show create view v18\G
create view v19 as select t.a from t straight_join u on t.a=u.a;
show create view v19\G
create view v20 as select straight_join t.a from t, u;
show create view v20\G
create view v21 as select distinct a from t;
show create view v21\G
create view v22 as select count(*) from t;
show create view v22\G
create view v23 as select count(*), count(a), count(distinct a), count(1), sum(a), avg(a), min(b), max(b) from t;
show create view v23\G
create view v24 as select std(a), stddev(a), stddev_pop(a), stddev_samp(a), variance(a), var_samp(a), bit_and(a), bit_or(a), bit_xor(a) from t;
show create view v24\G
create view v25 as select group_concat(a) from t;
show create view v25\G
create view v26 as select group_concat(distinct a order by b desc separator '-') g from t;
show create view v26\G
create view v27 as select group_concat(a, b order by 1) g from t;
show create view v27\G
create view v28 as select json_arrayagg(a), json_objectagg(a, b) from t;
show create view v28\G
create view v29 as select b, count(*) c from t group by b;
show create view v29\G
create view v30 as select b, count(*) c from t group by b having c > 1 order by c desc;
show create view v30\G
create view v31 as select b, count(*) c from t group by b having count(*) > 1 order by count(*) desc, b limit 10;
show create view v31\G
create view v32 as select b, count(*) c from t group by b with rollup;
show create view v32\G
create view v33 as select b x, count(*) c from t group by x order by 2;
show create view v33\G
create view v34 as select b x, a+1 y from t order by y, x, a;
show create view v34\G
create view v35 as select a from t limit 5;
show create view v35\G
create view v36 as select a from t limit 5,10;
show create view v36\G
create view v37 as select a from t limit 10 offset 5;
show create view v37\G
create view v38 as select a from t order by b is null, b;
show create view v38\G
create view v39 as select a from t for update;
show create view v39\G
create view v40 as select a from t lock in share mode;
show create view v40\G
create view v41 as select a from t for share;
show create view v41\G
create view v42 as select a from t for update skip locked;
show create view v42\G
create view v43 as select 1;
show create view v43\G
create view v44 as select 1, 2;
show create view v44\G
create view v45 as select 1, 1;
show create view v45\G
create view v46 as select 'a', 'b' c, null, true, false, 1.5, 1e5, -1, x'41', b'101', date'2020-01-01', timestamp'2020-01-01 00:00:00';
show create view v46\G
create view v47 as select a+b, a-1, a*2, a/2, a div 2, a % 2, a mod 2, -a, ~a, !a, not a from t;
show create view v47\G
create view v48 as select a|1, a&1, a^1, a<<1, a>>1 from t;
show create view v48\G
create view v49 as select (a+1)*2, a+(1*2), ((a)) from t;
show create view v49\G
create view v50 as select a from t where a=1 or b='x' and c=2;
show create view v50\G
create view v51 as select a from t where a=1 or a=2 or a=3;
show create view v51\G
create view v52 as select a from t where (a=1 and b=1) and c=1;
show create view v52\G
create view v53 as select a from t where not (a=1);
show create view v53\G
create view v54 as select a from t where not (a=1 and b=2);
show create view v54\G
create view v55 as select a from t where not (a=1 or b=2);
show create view v55\G
create view v56 as select a from t where not a;
show create view v56\G
create view v57 as select a from t where a;
show create view v57\G
create view v58 as select a from t where a and b;
show create view v58\G
create view v59 as select a from t where a or b;
show create view v59\G
create view v60 as select a from t where a xor b;
show create view v60\G
create view v61 as select a from t where not (a is null);
show create view v61\G
create view v62 as select a from t where a is not null and a is true and a is not false and a is unknown;
show create view v62\G
create view v63 as select a from t where b like 'a%' and b not like 'b%' and b like 'c' escape '|';
show create view v63\G
create view v64 as select a from t where b regexp 'a' and b not regexp 'b' and b rlike 'c';
show create view v64\G
create view v65 as select a from t where a between 1 and 2 and a not between 3 and 4;
show create view v65\G
create view v66 as select a from t where a in (1,2) and a not in (3,4) and a in (5);
show create view v66\G
create view v67 as select a from t where a in (select a from u);
show create view v67\G
create view v68 as select a from t where a not in (select a from u);
show create view v68\G
create view v69 as select a from t where exists (select * from u where u.a=t.a);
show create view v69\G
create view v70 as select a from t where not exists (select 1 from u where u.a=t.a);
show create view v70\G
create view v71 as select a from t where a = (select max(a) from u);
show create view v71\G
create view v72 as select a from t where a > all (select a from u);
show create view v72\G
create view v73 as select a from t where a > any (select a from u);
show create view v73\G
create view v74 as select a from t where a = some (select a from u);
show create view v74\G
create view v75 as select a from t where (a,b) in (select a,b from u);
show create view v75\G
create view v76 as select a from t where (a,b) = (1,'x');
show create view v76\G
create view v77 as select a from t where (a,b) in ((1,'x'),(2,'y'));
show create view v77\G
create view v78 as select a, (select max(x) from u where u.a=t.a) m from t;
show create view v78\G
create view v79 as select a, (select max(x) from u where u.a=t.a) from t;
show create view v79\G
drop database ddlv;
