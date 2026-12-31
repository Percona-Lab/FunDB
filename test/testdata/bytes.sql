-- A binary string made from text has room for characters of four bytes.
CREATE TABLE t (c CHAR(1), v VARCHAR(10), i INT);
INSERT INTO t VALUES (_utf8mb4 X'F09F8DBA', 'abcdefghij', -12);
CREATE TABLE b AS SELECT CAST(c AS BINARY) c, CAST((SELECT c FROM t) AS BINARY) s, BINARY v v, CAST(i AS BINARY) i FROM t;
SELECT column_name, column_type FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = 'b' ORDER BY ordinal_position;
SELECT HEX(c), HEX(s), HEX(v), HEX(i) FROM b;
