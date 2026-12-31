create table t(a int primary key, b int unique)
create function f(x int) returns int deterministic return x + 1
create view v as select a, f(b) c from t
create view w as with t as (select 1 a) select v.a from v join t using (a)
create view x as select a from t union select (select max(b) from t)
select view_name, table_name from information_schema.view_table_usage where view_schema = database() order by 1, 2
select table_name, specific_name from information_schema.view_routine_usage where table_schema = database() order by 1, 2
select table_name, engine_attribute, secondary_engine_attribute from information_schema.tables_extensions where table_schema = database() order by 1
select table_name, column_name, engine_attribute from information_schema.columns_extensions where table_schema = database() order by 1, 2
select constraint_name, table_name, engine_attribute from information_schema.table_constraints_extensions where constraint_schema = database() order by 1, 2
select options from information_schema.schemata_extensions where schema_name in (database(), 'information_schema')
select * from information_schema.keywords where word in ('select', 'files', 'library', 'master_bind', 'nextval') order by word
select count(*) from information_schema.innodb_ft_default_stopword
select value from information_schema.innodb_ft_default_stopword order by value limit 3
drop role if exists info_a, info_b
create role info_a, info_b
grant select, insert, update on t to info_a with grant option
grant select(a), update(a, b) on t to info_b
grant execute, alter routine on function f to info_b
grant info_b to info_a
grant info_a to current_user() with admin option
set role info_a
select * from information_schema.enabled_roles order by 1
select role_name from information_schema.enabled_roles order by 1
select grantee, role_name, is_grantable, is_default from information_schema.applicable_roles where role_name like 'info%' and grantee not like 'root@%' order by 1, 2
select grantee, role_name, is_grantable from information_schema.administrable_role_authorizations where role_name like 'info%' and grantee not like 'root@%' order by 1, 2
select grantee, table_name, privilege_type, is_grantable from information_schema.role_table_grants order by 1, 2
select grantee, column_name, privilege_type, is_grantable from information_schema.role_column_grants order by 1, 2
select grantee, routine_name, privilege_type, is_grantable from information_schema.role_routine_grants order by 1, 2
set role none
select * from information_schema.enabled_roles
drop role info_a, info_b
select table_type, engine, table_comment from information_schema.tables where table_schema = 'information_schema' and table_name = 'KEYWORDS'
show full tables from information_schema like 'KEYW%'
show tables from information_schema where Tables_in_information_schema = 'KEYWORDS'
select count(*) from information_schema.optimizer_trace
select count(*) from information_schema.innodb_trx where trx_id = 1
select count(*) from information_schema.json_duality_views
select count(*) from information_schema.innodb_sys_tables where name = 'x'
select count(*) from information_schema.user_statistics
select variable_name, session_value, global_value, default_value, variable_scope, variable_type, enum_value_list, read_only from information_schema.system_variables where variable_name in ('autocommit', 'port', 'max_connections') and global_value is not null and variable_name <> 'port' order by 1
select count(*) > 100 from information_schema.sql_functions
