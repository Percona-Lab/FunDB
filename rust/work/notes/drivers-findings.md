# FunDB with the test suites of drivers and frameworks (2027-01-01)
Server: Linode a test server (temporary, delete when done), FunDB 3306, MySQL 9.7.4 3307. bin/one.sh SUITE there; bin/cmp.py SUITE v

- gorm: same as MySQL (14,643)
- go-sql-driver: no connection character sets other than utf8mb4 (collation binary, latin1, cp1257: SET NAMES / handshake collation), ascii; TLS off without a certificate (MySQL makes one itself); performance_schema.session_connect_attrs empty; DECIMAL UNSIGNED column length one too long; > 10 MB row/statement needs fundb_large_transactions; panic in TestColumnsWithAlias (look)
- pymysql: latin1; test_connection_gone_away (wait_timeout?)
- node-mysql2: KILL does not end a connection that waits for the client's file (LOAD DATA LOCAL): hangs
- node-mysql2 (26 tests): connection character sets (latin1, cp1251, koi8r, gbk, hp8; also when only the handshake names them: then "Incorrect string value" or wrong bytes); metadata of prepared parameters (type 0 instead of the real one, `LIMIT ?` with a number typed as double refused: "Incorrect arguments to LIMIT"; "Incorrect arguments to mysqld_stmt_execute"); SET GLOBAL max_allowed_packet; to look at: multiple result sets, invalid dates in binary results, column inspect, NO_BACKSLASH_ESCAPES status flag, statement cache limit (Com_stmt counters?), server close
- SQLAlchemy 2.1.10 (22,758 pass on MySQL, 145 of them not on FunDB; 109 are one commit that failed with 1213 and its leftover rows):
  - COMMIT got 1213 with no other writer of those tables (test_mapper test_add_column_prop_adaption[False]): find out what it conflicts with
  - reflection of foreign keys: get_multi_foreign_keys differs (17; order or a missing one?)
  - 1822 for a foreign key to a column without index with ENGINE=MyISAM: MySQL takes MyISAM and ignores the key
  - RETURNING not refused in MySQL mode (3); UPDATE with the target table in a subquery allowed where MySQL has 1093 (3) (fine, or only in MySQL mode?)
  - utf8mb3 table charset reported as utf8mb4; comment with 4-byte characters via a utf8mb3 connection; table options; ENUM NOT NULL default (1364 instead of the first value without strict?); FOR UPDATE test_for_update_read; CURRENT_TIMESTAMP default reflection; warning when a view cannot be described
- Laravel: hangs near 30% because migrations ask information_schema.tables for sizes before each test: sizes of ALL tables of the server are estimated before the filter on table_schema (1,319 tables: 1.2 s, MySQL 18 ms); without sizes 36 ms vs 13
- Sequelize: COMMIT fails with 1213 beside DDL of other tables/connections? (also seen with SQLAlchemy): look
- Django: does not start: "doesn't yet support the character set or collation of column 'lower_name'" (generated column); FunDB has 6 utf8mb4 collations only
- FIXED on wip-drivers: waiting for unique keys (1062 instead of 1213 at COMMIT), KILL during LOAD DATA LOCAL, COM_SET_OPTION (Rails, Diesel), status flags in the greeting, type of LIMIT parameters, information_schema sizes
- For the port: MySQL's types of prepared parameters (bin/prep.py 3307 prints them): column = ? takes the class of the column (integers LONGLONG, flag unsigned as the column; DECIMAL NEWDECIMAL(65,30); DATETIME; DOUBLE; JSON; text VAR_STRING 255, flags 0, decimals 31; VARBINARY VAR_STRING 63); ?+1 and substr(s,?) LONGLONG, abs(?) DOUBLE, date_add(?, interval ? day) DATE and LONGLONG. We only do LIMIT, others VAR_STRING
- JSON parameters (type 245) are refused by go-mysql's server with 1210: node-mysql2 sends arrays and objects so
- Migrations look slow on the driver server (Laravel 5 times MySQL's time, Doctrine 9 times), but commits there take about 5 times as long as on the test server while three suites run (the disk itself is fast, 0.6 ms per sync; cause not looked at): same statements on the test server CREATE TABLE 6 ms (MySQL 3.7), ADD INDEX on an empty table 16-20 ms, now 9-11 in one transaction (MySQL 3.4), ADD COLUMN 5.5 (9.2).
- go-mysql issue for JSON parameters: go-mysql-org/go-mysql#1324
- MySQL 9.7.4 bug seen: CAST(? AS CHAR) with a binary DATETIME parameter gives 31 digits after the seconds, half a second as .0000000000000000000000000500000; FunDB is right
