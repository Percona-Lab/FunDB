use ddlv;
delete from p; update p set id=5; truncate p; drop table p;
delete from p2 where id=1; update p2 set id=7 where id=2;
create table q(id int primary key, p int, foreign key(p) references p(id));
create table q(id int primary key, p int, foreign key(p) references nope(id));
create table q(id int primary key, p int, foreign key(p) references p2(id));
create table q2(id int primary key, p int, foreign key(p) references c2(id));
show create table q;
