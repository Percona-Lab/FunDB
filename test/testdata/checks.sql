set names utf8mb4 collate utf8mb4_0900_ai_ci
CREATE TABLE t1(CHECK((f1 + f2) > 10), f1 int CHECK (f1 < 10), f2 int, constraint x check (f1+sqrt(f2) > 6174 or f1 is null and f2 between 1 and 2), check (f2<>5))
show create table t1
select constraint_name, check_clause from information_schema.check_constraints where constraint_schema='p' order by 1
create table t2(f1 int check(f1))
create table t2(f1 int check(f1+10))
create table t2(f1 int check(f2<10))
create table t2(f1 int, check(f2<10))
create table t2(a int, constraint x check(a>1))
create table t2(f1 int, check(true))
create table t2x(f1 int, check(f1 in (1,2)), check (not f1), check(json_valid(f1)), check(f1 xor 1), check (f1&1))
show create table t2x
create table t3 (g int, h int as (g+1*2), i int as (if(g>1 and h<2,g,-h)), k int default (1+2*3), l varchar(20) as (concat(g,'a',h)) stored, m int as (case when g=1 then 2 else g*3 end), n int as (g is null), o int as (g not in (1,2)), p int as (g like 'a%'), q int as (not g), r json, s int as (r->'$.a'), t int as (abs(g)-1))
show create table t3
alter table t1 rename column f1 to f10
alter table t1 drop column f2
alter table t2 rename column f1 to f9
insert into t2() values (1)
insert into t2() values ()
select * from t2
create table y (y year, d date, dt datetime)
insert into y values (1998,'1970-01-01','1970-11-11 22:22:22'),(1970,'1970-01-01','1971-11-11 22:22:22'),(2000,'2001-01-01','2001-01-01')
select y, y>d, y<d, y<=>d, y>dt, y=dt, d=010101, d=20010101, dt=20010101000000.0, d<19990101, dt>19990101, d=010101000000 from y
create table f (f float(54))
create table f (f decimal(0,10))
create table f (f float(0,2))
create table f (f double(4,0))
show create table f
create table c (c char(6))
insert into c values (2e5),(2e6),(2e-4),(2e-5),(1.23456789),(-1.5e-9)
select * from c
select -100000000000000000000000000000000000000000000000000000000000000000 < 5
create table s (a int, b double(8,2))
insert into s values (4, 96.07), (4, 6404.65), (4, -6500.72), (2, 100.00)
select sum(b) s from s group by a having s<>0
select sum(b) s from s group by a
drop table if exists c, f, s, t1, t2, t2x, t3, y
set sql_mode=default
create table t1(a int, check(a>0), constraint ck check(a<100))
create table t2(a int, constraint t3_chk_1 check(a>0))
rename table t1 to t3
rename table t1 to t4
show create table t4
show tables
alter table t4 rename to t5, add check(a<>5)
show create table t5
create table t6(a int, constraint CK check(a>1))
create table aaaaaaaaaabbbbbbbbbbccccccccccddddddddddeeeeeeeeeeffffffffff1(a int)
alter table aaaaaaaaaabbbbbbbbbbccccccccccddddddddddeeeeeeeeeeffffffffff1 add check(a>1)
create table s1(a int, check(a>1))
rename table s1 to aaaaaaaaaabbbbbbbbbbccccccccccddddddddddeeeeeeeeeeffffffffff2
create table n1(a int, constraint n1_chk_x check(a>1), constraint N1_CHK_7 check(a>2))
rename table n1 to n2
show create table n2
create temporary table q1(a int, check(a>1), constraint ck check(a>4))
alter table q1 rename to q2
show create table q2
create table p2.z(a int, constraint ck check(a>1))
alter table t5 add constraint n2_chk_x check(a>3)
drop table if exists aaaaaaaaaabbbbbbbbbbccccccccccddddddddddeeeeeeeeeeffffffffff1, n1, p2, q1, s1, t1, t2, t6
set sql_mode=default
create table a1 (f1 varchar(10), key ((repeat(f1,1000))))
create table a2 (f1 json, key ((f1->'$.a')))
create table a3 (f1 int, key ((f1+1)))
insert into a3 values(1),(3),(5)
select * from a3 where f1+1=4
create table a4 (f1 int, f2 int, key ix((f1/f2)), key iy((f1), (f2+1)))
create table a5 (f1 int, unique key ((f1 % 10)))
insert into a5 values(1),(11)
insert into a5 values(1),(12)
show create table a5
create table a6 (f1 text, key ((f1)))
create table a7 (f1 text, key ((cast(f1 as char(10)))))
create table a8 (f1 text, key ((cast(f1 as char(1000)))))
create table a10 (f1 int, key ((f1+1)(3)))
create table a13 (f1 int, key ix ((f1+1)))
alter table a13 drop column f1
alter table a13 rename column f1 to f2
alter table a13 drop index ix, drop column f1, add f3 int
show create table a13
create table a14 (a int default 3, b int default (a), c int as (default(a)), d int default (default(a)))
insert into a14(a) values (8)
select * from a14
create table a15 (a int default (1), b int default (default(a)))
create table a16 (a int not null, b int default (default(a)))
drop table if exists a1, a10, a11, a12, a13, a14, a15, a16, a2, a3, a4, a5, a6, a7, a8, a9
set sql_mode=default
create function func() returns int deterministic return 1
create table t1 (f1 int check (f1 + now() > 1))
create table t2 (f1 int check (f1 + current_timestamp > 1))
create table t3 (f1 int check (f1 + curdate() > 1))
create table t4 (f1 int check (f1 + current_time > 1))
create table t5 (f1 int check (f1 + localtime > 1))
create table t6 (f1 int check (f1 + sysdate() > 1))
create table t7 (f1 int check (f1 + unix_timestamp() > 1))
create table t8 (f1 int check (f1 + unix_timestamp(f1) > 1))
create table t9 (f1 int check (f1 + utc_date() > 1))
create table t10 (f1 int check (f1 + utc_time() > 1))
create table t11 (f1 int check (f1 + utc_timestamp() > 1))
create table t13 (f1 int check (f1 + current_user() > 1))
create table t14 (f1 int check (f1 + current_user > 1))
create table t15 (f1 int check (f1 + session_user() > 1))
create table t16 (f1 int check (f1 + user() > 1))
create table t17 (f1 int check (f1 + version() > 1))
create table t18 (f1 int check (f1 + found_rows() > 1))
create table t19 (f1 int check (f1 + row_count() > 1))
create table t20 (f1 int check (f1 + last_insert_id() > 1))
create table t21 (f1 int check (f1 + last_insert_id(3) > 1))
create table t23 (f1 int check (f1 + rand(1) > 1))
create table t27 (f1 int check (f1 + get_lock('a',1) > 1))
create table t28 (f1 int check (f1 + is_free_lock('a') > 1))
create table t30 (f1 int check (f1 + release_lock('a') > 1))
create table t31 (f1 int check (f1 + release_all_locks() > 1))
create table t33 (f1 int check (f1 + load_file('a') > 1))
create table t34 (f1 int check (f1 + random_bytes(3) > 1))
create table t35 (f1 int check (f1 + benchmark(1,2) > 1))
create table t36 (f1 int check (f1 + func() > 1))
create table t37 (f1 int check (f1 + nofunc() > 1))
create table t38 (f1 int check (f1 + (select 1) > 1))
create table t39 (f1 int check (f1 + @v > 1))
create table t41 (f1 int check (f1 + (@v:=1) > 1))
create table t42 (f1 int check (f1 + sum(f1) > 1))
create table t43 (f1 int check (f1 + f9 > 1))
create table t44 (f1 int check (f1 + values(f1) > 1))
create table t45 (f1 int check (f1 + current_role() > 1))
create table t46 (f1 int check (f1 + master_pos_wait('a',1) > 1))
create table t48 (f1 int check (f1 + name_const('a',1) > 1))
create table t49 (f1 int check (f1 + count(*) > 1))
create table t50 (f1 int check (f1 + row_number()over() > 1))
create table t51 (f1 int, f2 varchar(99) as (now()))
create table t52 (f1 int, f2 varchar(99) as (current_timestamp))
create table t53 (f1 int, f2 varchar(99) as (curdate()))
create table t54 (f1 int, f2 varchar(99) as (current_time))
create table t55 (f1 int, f2 varchar(99) as (localtime))
create table t56 (f1 int, f2 varchar(99) as (sysdate()))
create table t57 (f1 int, f2 varchar(99) as (unix_timestamp()))
create table t58 (f1 int, f2 varchar(99) as (unix_timestamp(f1)))
create table t59 (f1 int, f2 varchar(99) as (utc_date()))
create table t60 (f1 int, f2 varchar(99) as (utc_time()))
create table t61 (f1 int, f2 varchar(99) as (utc_timestamp()))
create table t63 (f1 int, f2 varchar(99) as (current_user()))
create table t64 (f1 int, f2 varchar(99) as (current_user))
create table t65 (f1 int, f2 varchar(99) as (session_user()))
create table t66 (f1 int, f2 varchar(99) as (user()))
create table t67 (f1 int, f2 varchar(99) as (version()))
create table t68 (f1 int, f2 varchar(99) as (found_rows()))
create table t69 (f1 int, f2 varchar(99) as (row_count()))
create table t70 (f1 int, f2 varchar(99) as (last_insert_id()))
create table t71 (f1 int, f2 varchar(99) as (last_insert_id(3)))
create table t73 (f1 int, f2 varchar(99) as (rand(1)))
create table t77 (f1 int, f2 varchar(99) as (get_lock('a',1)))
create table t78 (f1 int, f2 varchar(99) as (is_free_lock('a')))
create table t80 (f1 int, f2 varchar(99) as (release_lock('a')))
create table t81 (f1 int, f2 varchar(99) as (release_all_locks()))
create table t83 (f1 int, f2 varchar(99) as (load_file('a')))
create table t84 (f1 int, f2 varchar(99) as (random_bytes(3)))
create table t85 (f1 int, f2 varchar(99) as (benchmark(1,2)))
create table t86 (f1 int, f2 varchar(99) as (func()))
create table t87 (f1 int, f2 varchar(99) as (nofunc()))
create table t88 (f1 int, f2 varchar(99) as ((select 1)))
create table t89 (f1 int, f2 varchar(99) as (@v))
create table t91 (f1 int, f2 varchar(99) as ((@v:=1)))
create table t92 (f1 int, f2 varchar(99) as (sum(f1)))
create table t93 (f1 int, f2 varchar(99) as (f9))
create table t94 (f1 int, f2 varchar(99) as (values(f1)))
create table t95 (f1 int, f2 varchar(99) as (current_role()))
create table t96 (f1 int, f2 varchar(99) as (master_pos_wait('a',1)))
create table t97 (f1 int, f2 varchar(99) as (statement_digest('a')))
create table t98 (f1 int, f2 varchar(99) as (name_const('a',1)))
create table t99 (f1 int, f2 varchar(99) as (count(*)))
create table t100 (f1 int, f2 varchar(99) as (row_number()over()))
create table t101 (f1 int, f2 varchar(99) default (now()))
create table t102 (f1 int, f2 varchar(99) default (current_timestamp))
create table t103 (f1 int, f2 varchar(99) default (curdate()))
create table t104 (f1 int, f2 varchar(99) default (current_time))
create table t105 (f1 int, f2 varchar(99) default (localtime))
create table t106 (f1 int, f2 varchar(99) default (sysdate()))
create table t107 (f1 int, f2 varchar(99) default (unix_timestamp()))
create table t108 (f1 int, f2 varchar(99) default (unix_timestamp(f1)))
create table t109 (f1 int, f2 varchar(99) default (utc_date()))
create table t110 (f1 int, f2 varchar(99) default (utc_time()))
create table t111 (f1 int, f2 varchar(99) default (utc_timestamp()))
create table t113 (f1 int, f2 varchar(99) default (current_user()))
create table t114 (f1 int, f2 varchar(99) default (current_user))
create table t115 (f1 int, f2 varchar(99) default (session_user()))
create table t116 (f1 int, f2 varchar(99) default (user()))
create table t117 (f1 int, f2 varchar(99) default (version()))
create table t118 (f1 int, f2 varchar(99) default (found_rows()))
create table t119 (f1 int, f2 varchar(99) default (row_count()))
create table t120 (f1 int, f2 varchar(99) default (last_insert_id()))
create table t121 (f1 int, f2 varchar(99) default (last_insert_id(3)))
create table t123 (f1 int, f2 varchar(99) default (rand(1)))
create table t127 (f1 int, f2 varchar(99) default (get_lock('a',1)))
create table t128 (f1 int, f2 varchar(99) default (is_free_lock('a')))
create table t130 (f1 int, f2 varchar(99) default (release_lock('a')))
create table t131 (f1 int, f2 varchar(99) default (release_all_locks()))
create table t133 (f1 int, f2 varchar(99) default (load_file('a')))
create table t134 (f1 int, f2 varchar(99) default (random_bytes(3)))
create table t135 (f1 int, f2 varchar(99) default (benchmark(1,2)))
create table t136 (f1 int, f2 varchar(99) default (func()))
create table t137 (f1 int, f2 varchar(99) default (nofunc()))
create table t138 (f1 int, f2 varchar(99) default ((select 1)))
create table t139 (f1 int, f2 varchar(99) default (@v))
create table t141 (f1 int, f2 varchar(99) default ((@v:=1)))
create table t142 (f1 int, f2 varchar(99) default (sum(f1)))
create table t143 (f1 int, f2 varchar(99) default (f9))
create table t144 (f1 int, f2 varchar(99) default (values(f1)))
create table t145 (f1 int, f2 varchar(99) default (current_role()))
create table t146 (f1 int, f2 varchar(99) default (master_pos_wait('a',1)))
create table t148 (f1 int, f2 varchar(99) default (name_const('a',1)))
create table t149 (f1 int, f2 varchar(99) default (count(*)))
create table t150 (f1 int, f2 varchar(99) default (row_number()over()))
create table t151 (f1 int, key ((f1+now())))
create table t152 (f1 int, key ((f1+current_timestamp)))
create table t153 (f1 int, key ((f1+curdate())))
create table t154 (f1 int, key ((f1+current_time)))
create table t155 (f1 int, key ((f1+localtime)))
create table t156 (f1 int, key ((f1+sysdate())))
create table t157 (f1 int, key ((f1+unix_timestamp())))
create table t158 (f1 int, key ((f1+unix_timestamp(f1))))
create table t159 (f1 int, key ((f1+utc_date())))
create table t160 (f1 int, key ((f1+utc_time())))
create table t161 (f1 int, key ((f1+utc_timestamp())))
create table t163 (f1 int, key ((f1+current_user())))
create table t164 (f1 int, key ((f1+current_user)))
create table t165 (f1 int, key ((f1+session_user())))
create table t166 (f1 int, key ((f1+user())))
create table t167 (f1 int, key ((f1+version())))
create table t168 (f1 int, key ((f1+found_rows())))
create table t169 (f1 int, key ((f1+row_count())))
create table t170 (f1 int, key ((f1+last_insert_id())))
create table t171 (f1 int, key ((f1+last_insert_id(3))))
create table t173 (f1 int, key ((f1+rand(1))))
create table t177 (f1 int, key ((f1+get_lock('a',1))))
create table t178 (f1 int, key ((f1+is_free_lock('a'))))
create table t180 (f1 int, key ((f1+release_lock('a'))))
create table t181 (f1 int, key ((f1+release_all_locks())))
create table t183 (f1 int, key ((f1+load_file('a'))))
create table t184 (f1 int, key ((f1+random_bytes(3))))
create table t185 (f1 int, key ((f1+benchmark(1,2))))
create table t186 (f1 int, key ((f1+func())))
create table t187 (f1 int, key ((f1+nofunc())))
create table t188 (f1 int, key ((f1+(select 1))))
create table t189 (f1 int, key ((f1+@v)))
create table t191 (f1 int, key ((f1+(@v:=1))))
create table t192 (f1 int, key ((f1+sum(f1))))
create table t193 (f1 int, key ((f1+f9)))
create table t194 (f1 int, key ((f1+values(f1))))
create table t195 (f1 int, key ((f1+current_role())))
create table t196 (f1 int, key ((f1+master_pos_wait('a',1))))
create table t197 (f1 int, key ((f1+statement_digest('a'))))
create table t198 (f1 int, key ((f1+name_const('a',1))))
create table t199 (f1 int, key ((f1+count(*))))
create table t200 (f1 int, key ((f1+row_number()over())))
create table u1 (f1 int, f2 int as (f3+1), f3 int as (1))
create table u2 (f1 int, f2 int as (f2+1))
create table u4 (f1 int, f2 int default (f2))
create table u5 (f1 int, key ((f1)))
create table u6 (f1 int auto_increment primary key, key ((f1+1)))
create table u7 (f1 int, key ((1)))
create table u8 (f1 int, primary key ((f1+1)))
create table t2x (a int primary key)
create table v1 (b int, c int check(c<10), foreign key(b) references t2x(a) on delete set null, check (b is not null))
create table v2 (b int, c int check(c<10), foreign key(b) references t2x(a) on update cascade, check (b is not null))
create table v3 (b int, foreign key(b) references t2x(a) on delete cascade, check (b is not null))
create table v4 (b int)
alter table v4 add constraint check (b is not null), add foreign key (b) references t2x(a) on delete set null
alter table v4 add constraint check (b is not null)
alter table v4 add foreign key (b) references t2x(a) on delete set null
create table w1 (f1 int check (f1 = default(f1)))
insert into w1 values(10)
insert into w1 values(null)
create table w2 (f1 int default 5 check (f1 = default(f1)))
insert into w2 values(10)
insert into w2 values(5)
alter table w2 add f2 int, add check(f2>now())
alter table w2 add f3 int auto_increment primary key, add check(f3>1)
drop table if exists t1, t10, t100, t101, t102, t103, t104, t105, t106, t107, t108, t109, t11, t110, t111, t112, t113, t114, t115, t116, t117, t118, t119, t12, t120, t121, t122, t123, t124, t125, t126, t127, t128, t129, t13, t130, t131, t132, t133, t134, t135, t136, t137, t138, t139, t14, t140, t141, t142, t143, t144, t145, t146, t147, t148, t149, t15, t150, t151, t152, t153, t154, t155, t156, t157, t158, t159, t16, t160, t161, t162, t163, t164, t165, t166, t167, t168, t169, t17, t170, t171, t172, t173, t174, t175, t176, t177, t178, t179, t18, t180, t181, t182, t183, t184, t185, t186, t187, t188, t189, t19, t190, t191, t192, t193, t194, t195, t196, t197, t198, t199, t2, t20, t200, t21, t22, t23, t24, t25, t26, t27, t28, t29, t2x, t3, t30, t31, t32, t33, t34, t35, t36, t37, t38, t39, t4, t40, t41, t42, t43, t44, t45, t46, t47, t48, t49, t5, t50, t51, t52, t53, t54, t55, t56, t57, t58, t59, t6, t60, t61, t62, t63, t64, t65, t66, t67, t68, t69, t7, t70, t71, t72, t73, t74, t75, t76, t77, t78, t79, t8, t80, t81, t82, t83, t84, t85, t86, t87, t88, t89, t9, t90, t91, t92, t93, t94, t95, t96, t97, t98, t99, u1, u2, u3, u4, u5, u6, u7, u8, v1, v2, v3, v4, w1, w2
drop function if exists func
set sql_mode=default
create table t1(a int primary key, v int as (a+1) virtual unique, s int as (a+2) stored unique)
create table t2(a int, foreign key(a) references t1(v))
create table t2(a int, foreign key(a) references t1(s))
create table t3(a int, b int as (a+1) virtual, foreign key(b) references t1(a))
create table t3(a int, b int as (a+1) stored, foreign key(b) references t1(a) on update cascade)
create table t3(a int, b int as (a+1) stored, foreign key(b) references t1(a) on delete set null)
create table t3(a int, b int as (a+1) stored, foreign key(b) references t1(a) on update set null)
create table t3(a int, b int as (a+1) stored, foreign key(b) references t1(a) on delete cascade)
drop table if exists t3
create table t3(a int, b int as (a+1) stored, foreign key(a) references t1(a) on delete cascade)
drop table if exists t3
create table t3(a int, b int as (a+1) stored, foreign key(a) references t1(a) on update cascade)
create table t3(a int, b int as (a+1) stored, foreign key(a) references t1(a) on delete set null)
create table t3(a int, b int as (a+1) virtual, foreign key(a) references t1(a) on update cascade)
alter table t3 add column c int as (a+1) stored
create table t4(a int, b int as (a+1) stored)
alter table t4 add foreign key(a) references t1(a) on update set null
create table t5 (a int, foreign key (a) references t1(a))
rename table t5 to t123456789012345678901234567890123456789012345678901234567
rename table t5 to t12345678901234567890123456789012345678901234567890123456
create table t6(a int primary key, b int, foreign key(b) references name5678901234567890123456789012345678901234567890123456789012345.t2(a))
create table t6(a int primary key, b int, foreign key(b) references name5678901234567890123456789012345678901234567890123456789012345(a))
create table t6(a int primary key, b int, foreign key(b) references t2(name5678901234567890123456789012345678901234567890123456789012345))
create table t7(a int, foreign key(a) references t1(a))
alter table t7 change a a2 int
show create table t7
create table name5678901234567890123456789012345678901234567890123456789012345(a int)
alter table t7 rename to name5678901234567890123456789012345678901234567890123456789012345
create table t8(name5678901234567890123456789012345678901234567890123456789012345 int)
create table t8(a int, key name5678901234567890123456789012345678901234567890123456789012345(a))
drop table if exists name5678901234567890123456789012345678901234567890123456789012345, t1, t2, t3, t4, t5, t6, t7, t8
set sql_mode=default
create table t2(f1 int primary key)
alter table t1 drop constraint unknown
alter table t1 drop constraint fk
alter table t1 drop constraint u
alter table t1 drop constraint c
alter table t1 drop constraint `primary`, drop constraint u, drop constraint fk, drop constraint c
alter table t1 drop constraint x
alter table t1 add index ii(f2)
alter table t1 drop constraint ii
create table a(id int, c int default null)
create table b(id int, c int)
insert into a values(1,1),(2,2)
insert into b values(1,3),(3,3)
create view v1 as select a.c as c from a,b where a.id=b.id and 1 in (select id from a) with check option
create view v2(a,b) as select b.id, b.c as c from a,b where a.id=b.id and 1 in (select id from a) with check option
insert into v2(a,b) values(2,2)
create table c1(a int, b int, unique k(a), constraint f foreign key(a) references t2(f1))
alter table c1 drop index k, drop constraint f
show create table c1
create table c2(a int, b int, key k(a), constraint f2 foreign key(a) references t2(f1))
alter table c2 drop index k, drop foreign key f2
show create table c2
drop view if exists v1, v2
drop table if exists a, b, c1, c2, t1, t2
set sql_mode=default
DO '1' regexp repeat('$', 20000000)
select 'x' regexp '^x'
set sql_mode=default
