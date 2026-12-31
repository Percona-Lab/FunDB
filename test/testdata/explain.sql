create table t (id int primary key, a int, key a (a))
insert into t values (1,1),(2,2),(3,3)
select @@explain_format, @@explain_json_format_version
explain format=traditional select * from t where id=1
explain format=foo select 1
explain format='JSON' into @p select 1
select json_valid(@p)
explain analyze format=traditional select 1
explain format=tree analyze select 1
explain into @p select 1
explain format=tree into @p select 1
explain format=json into @p select * from t where a=1
select json_valid(@p), json_extract(@p, '$.query_plan.table_name'), json_extract(@p, '$.query_type')
explain format=json into @p update t set a=5 where id=1
select json_valid(@p)
explain analyze format=json into @p select * from t where a>1
select json_extract(@p, '$.query_plan.actual_loops'), json_extract(@p, '$.query_plan.actual_rows')
explain analyze format=json into @p delete t from t join t u on t.id=u.a
select json_extract(@p, '$.query_type')
select * from t
explain analyze into @p select 1
explain into @p analyze select 1
explain for connection 99999999
explain analyze for connection 99999999
explain format=json into @p for connection 99999999
explain for connection x
explain for schema nowhere select 1
explain format=json into @p for schema nowhere select 1
explain analyze create table x (a int)
explain extended select 1
explain partitions select 1
explain select * from missing
explain analyze select * from missing
explain select missing from t
explain analyze format=json into @p select @x := 7
select @x
explain format=traditional select 5 into @y
select @y
set explain_json_format_version=3
select @@explain_json_format_version
set explain_json_format_version=1
explain analyze format=json select 1
explain format=json into @p select * from t where a=1
select json_extract(@p, '$.query_block.select_id'), json_extract(@p, '$.query_block.table.table_name'), json_extract(@p, '$.query_block.table.key'), json_extract(@p, '$.query_block.table.access_type')
explain format=json into @p select * from t x, t y where x.a=y.id+1
select json_length(@p, '$.query_block.nested_loop')
explain format=json into @p select a, count(*) from t group by a order by 2
select json_extract(@p, '$.query_block.ordering_operation.using_filesort'), json_type(json_extract(@p, '$.query_block.ordering_operation.grouping_operation.table'))
explain format=json into @p select 1
select json_extract(@p, '$.query_block.message')
explain format=json into @p select 1 union select 2
select json_length(@p, '$.query_block.union_result.query_specifications'), json_extract(@p, '$.query_block.union_result.query_specifications[1].query_block.select_id')
explain format=json into @p select id, (select max(a) from t y where y.id<t.id) from t
select json_extract(@p, '$.query_block.select_list_subqueries[0].dependent'), json_extract(@p, '$.query_block.select_list_subqueries[0].query_block.select_id')
set explain_format=foo
set explain_format=null
set explain_format=9
set explain_format=3
select @@explain_format
set explain_format='traditional_strict'
select @@explain_format
explain select * from t where id=1
set explain_format=default
select @@explain_format
prepare s from 'explain format=json into @p select * from t where id=?'
set @i=2
execute s using @i
select json_valid(@p)
prepare s from 'explain analyze format=json into @p select * from t where id<=?'
execute s using @i
select json_extract(@p, '$.query_plan.actual_rows')
prepare s from 'explain for connection 1'
