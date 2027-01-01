create table t3 (g int, h int as (g+1*2), i int as (if(g>1 and h<2,g,-h)), k int default (1+2*3), l varchar(20) as (concat(g,'a',h)) stored, m int as (case when g=1 then 2 else g*3 end), n int as (g is null), o int as (g not in (1,2)));
create table t(a int); insert into t values (1),(2);
select count(*) from t a, t b;
create table t6 select a, (select max(a) from t) s, (select 1) o from t;
show create table t6;
select count(*) from t a left join t b on a.a=b.a;
select count(*) from t a, (select 1) b, t c;
