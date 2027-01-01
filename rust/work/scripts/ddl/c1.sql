create table t (ai int not null auto_increment primary key, b int);
create table u as select * from t; show create table u;
select ((b+1)), ((b)), ((1)), (b+1), +(1), ((('a'))) from t;
insert into t values (1,1);
select ((b+1)), ((b)), ((1)), (b+1), +(1), ((('a'))) from t;
