create table q1(a varchar(20) character set utf8mb4 collate utf8mb4_uca1400_ai_ci);
create function sv(a varchar(10), b set('a','b')) returns varchar(20) character set utf8mb4 collate utf8mb4_uca1400_ai_ci return concat(a,b);
select sv('a','b');
create function sw(a varchar(10), b set('a','b')) returns varchar(20) return concat(a,b);
select sw('a','b');
