create table o(o_id int,o_d_id int,o_entry_d datetime,c int, s varchar(9), primary key(o_d_id,o_id))
create table ol(ol_o_id int,ol_d_id int,n int,ol_delivery_d datetime,s varchar(9),d date,primary key(ol_d_id,ol_o_id,n))
set cte_max_recursion_depth=100000
insert into o with recursive n as (select 0 i union all select i+1 from n where i<3999) select i div 10,i%10,if(i%97=0,null,'2026-01-01'+interval i%50 hour),5+i%10,char(97+i%26) from n
insert into ol select o_id,o_d_id,x,if((o_id+x)%7=0,null,'2026-01-01'+interval (o_id*x)%60 hour),char(65+(o_id*x)%26),'2026-01-01'+interval x%3 day from o, (values row(1),row(2),row(3),row(4),row(5)) v(x) where o_id%11<>0
select c,count(*) from o where exists(select * from ol where o_id=ol_o_id and o_d_id=ol_d_id and ol_delivery_d>=o_entry_d) group by c order by c
select c,count(*) from o where exists(select * from ol where o_id=ol_o_id and o_d_id=ol_d_id and o_entry_d>ol_delivery_d) group by c order by c
select c,count(*) from o where not exists(select * from ol where o_id=ol_o_id and o_d_id=ol_d_id and ol_delivery_d<o_entry_d) group by c order by c
select count(*) from o where exists(select 1 from ol where o_id=ol_o_id and (ol_delivery_d)<=o_entry_d and n>2)
select count(*) from o where exists(select 1 from ol where o_id=ol_o_id and o_d_id=ol_d_id and ol.s>o.s)
select count(*) from o where exists(select 1 from ol where o_id=ol_o_id and o_d_id=ol_d_id and ol.s<o.s collate utf8mb4_0900_bin)
select count(*) from o where exists(select 1 from ol where o_id=ol_o_id and o_d_id=ol_d_id and ol.d>=o_entry_d)
select count(*) from o where exists(select 1 from ol where o_id=ol_o_id and o_d_id=ol_d_id and ol.s>c)
select count(*) from o where exists(select 1 from ol where o_id=ol_o_id and o_d_id=ol_d_id and n>c-6)
select count(*) from o where exists(select 1 from ol where o_id=ol_o_id and o_d_id=ol_d_id and n>c-6.5 and n<c+0)
select count(*) from o where o_id in (select ol_o_id from ol where o_d_id=ol_d_id and ol_delivery_d>o_entry_d)
select count(*) from o where o_id not in (select ol_o_id from ol where o_d_id=ol_d_id and ol_delivery_d>o_entry_d)
select count(*),count(exists(select 1 from ol where o_id=ol_o_id and ol_delivery_d>o_entry_d)) ,sum(exists(select 1 from ol where o_id=ol_o_id and ol_delivery_d>o_entry_d)) from o
select count(*) from o where exists(select 1 from ol join o o2 on o2.o_id=ol_o_id and o2.o_d_id=ol_d_id where o.o_id=ol_o_id and ol_delivery_d>o.o_entry_d+interval 1 day)
