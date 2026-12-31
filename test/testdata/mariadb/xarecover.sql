create table t (a int)
xa start 'a','b',7
insert into t values (1)
xa end 'a','b',7
xa prepare 'a','b',7
xa recover
xa recover format='SQL'
xa recover format='raw'
xa recover format = 'foo'
xa recover format=SQL
xa recover format
xa rollback 'a','b',7
xa start x'00ff27','it''s',1
insert into t values (1)
xa end x'00ff27','it''s',1
xa prepare x'00ff27','it''s',1
xa recover format='sql'
xa rollback X'00ff27',X'69742773'
xa start 'a'
insert into t values (1)
xa end 'a'
xa prepare 'a'
xa recover format='SQL'
xa commit 'a'
xa recover format='SQL'
select * from t
xa start 'tr1#$','b'
insert into t values (2)
xa end 'tr1#$','b'
xa prepare 'tr1#$','b'
xa recover format='SQL'
xa rollback 'tr1#$','b'
xa start 'a -_9','b',3
insert into t values (2)
xa end 'a -_9','b',3
xa prepare 'a -_9','b',3
xa recover format='SQL'
xa rollback 'a -_9','b',3
drop table t
