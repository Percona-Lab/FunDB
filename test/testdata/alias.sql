create table t(a int primary key, b int, c int)
insert into t values (1, 1, 1), (2, 2, 2)
insert into t values (1, 5, 6) as n(x, y, z) on duplicate key update b = y + 1, c = n.z
insert into t(b, a) values (5, 2) as n(x, y) on duplicate key update b = x + 1, c = n.y * 10
insert into t(b, a) values (5, 2), (7, 3) as n(b, m) on duplicate key update c = t.b + n.b
insert into t(b, a) values (5, 2) as n(b, m) on duplicate key update c = b
insert into t(b, a) values (5, 2) as n(x, x) on duplicate key update c = 1
insert into t(b, a) values (5, 2) as n(x) on duplicate key update c = 1
insert into t(b, a) values (5, 2) as n(x, y) on duplicate key update c = n.a
insert into t(b, a) values (5, 2) as n(x, y) on duplicate key update c = values(b)
show warnings
insert into t values (1, 5, 6) as n(x, y, z) on duplicate key update b = (select max(y) + sum(q.a) from t q)
insert into t set b = 8, a = 2 as n(x, y) on duplicate key update b = x, c = y
insert into t values (3, 1, 1) as n(x, y, z)
insert into t values (4, 1, 1) as n(x, y, z) on duplicate key update b = 9
insert into t values (1, 5, 6), (2, 6, 7) on duplicate key update b = values(b) + values(c)
show warnings
select * from t order by a
