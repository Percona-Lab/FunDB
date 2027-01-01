create table x1 (a varchar(9) collate utf8mb4_0900_ai_ci, b varchar(9) charset utf8mb4, c varchar(9), e enum('a') charset utf8mb4, f text collate utf8mb4_bin, g varchar(5) charset utf8mb4 collate utf8mb4_0900_ai_ci);
show create table x1;
create table x2 (a varchar(9) collate utf8mb4_bin, b varchar(9) charset utf8mb4, c varchar(9)) collate utf8mb4_bin; show create table x2;
create table x3 (a varchar(9)) collate utf8mb4_bin; alter table x3 collate utf8mb4_general_ci; show create table x3; create table x4 like x2; show create table x4; create table x5 select * from x2; show create table x5;
create table d (d double, s varchar(9)); insert into d values ('ab','q'); insert into d values (concat('a','b'),'q'); insert into d(s) values ('1q'); insert into d(d) select s from d; insert into d(d) select concat(s,'w') from d; update d set d=s; update d set d=concat(s,'1');
