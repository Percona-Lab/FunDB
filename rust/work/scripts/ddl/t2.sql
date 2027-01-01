create table e (a varchar(9), b varchar(99) as (concat(a,'x''y\\z')), c varchar(9) default ('a''b\n'), check(a<>'q''r'), key((concat(a,'k'))));
select generation_expression, column_default from information_schema.columns where table_schema='ddl' and table_name='e';
select check_clause from information_schema.check_constraints where constraint_schema='ddl'; show index from e; show columns from e;
show create table e;
create table op1 (a int) compression='none'; create table op2(a int) compression='zlib'; create table op3 (a int) row_format=fixed; create table op4(a int) key_block_size=8 row_format=dynamic; show create table op4; create table op5(a int) compression='foo'; create table op6(a int) compression='lz4' row_format=compressed; create table op7 (a int) compression=''; show create table op7; create table op8 (a int) key_block_size=8 compression='zlib'; create table op9 (a int) key_block_size=3; show warnings; create table op10 (a int) row_format=redundant key_block_size=4;show warnings;
show tables;
