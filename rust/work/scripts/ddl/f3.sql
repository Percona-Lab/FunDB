drop database if exists ddlv; create database ddlv; use ddlv;
create table p(id int primary key); create table c(id int primary key, p int, foreign key(p) references p(id));
create table p2(id int primary key); create table c2(id int primary key, p int, foreign key(p) references p2(id) on delete cascade on update cascade);
insert into p values(1); insert into c values(1,1); insert into p2 values(1),(2); insert into c2 values(1,1),(2,2);
create user ddlu@'%' identified by 'x1Y_2z3abcD'; grant select,delete,update,insert,create,drop on ddlv.p to ddlu@'%'; grant select,delete,update on ddlv.p2 to ddlu@'%'; grant create,select on ddlv.q to ddlu@'%'; grant create,select on ddlv.q2 to ddlu@'%'; grant references on ddlv.p2 to ddlu@'%';
create user ddlc@'%' identified by 'x1Y_2z3abcD'; grant insert on ddlv.c to ddlc@'%';
create user ddld@'%' identified by 'x1Y_2z3abcD'; grant delete,select on ddlv.p to ddld@'%'; grant insert on ddlv.c to ddld@'%';
