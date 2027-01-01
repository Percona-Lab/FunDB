# What driver and framework test suites still find in FunDB (2027-01-01)

State: branch wip-drivers. Each suite ran against MySQL 9.7.4 and FunDB with the same script; only what passes on MySQL and fails on FunDB is listed.
Run: `~/fundb-drivers/bin/one.sh SUITE [fundb|mysql]` on a server with docker, FunDB on 3306, MySQL on 3307; suites/*.dockerfile and *.sh. They work with any server.

## Large: decide before the port
1. **Character sets other than utf8mb4** for connections and columns (latin1, ascii, cp1251, koi8r, gbk, utf8mb3 reported as utf8mb4), also if only the
   handshake names them. Today wrong bytes or "Incorrect string value". Found by go-sql-driver, PyMySQL, node-mysql2, Doctrine.
2. **Collations of languages** (utf8mb4_swedish_ci, utf8mb4_esperanto_ci …). Django does not even start its suite without them.
3. **SELECT ... FOR SHARE and reads under SERIALIZABLE take no row locks.** Conflicts show at COMMIT (1213) instead of waiting. Sequelize, Knex.
4. **Types of prepared parameters** as MySQL derives them (table in findings.md). Only LIMIT is done. JSON parameters (type 245): the Go protocol library refuses them (go-mysql#1324); a new one must accept them.
5. **Only changed definitions should be read after a schema change** (with 5,000 tables 30 ms per DDL instead of 10).
6. **Schema changes of unrelated tables exclude each other, optimistically.** Each conflicts with every other that commits while it runs. With 5,000 tables (30 to 70 ms each) and 4 clients:
   p95 681 ms, max 14 s, and some fail with 1213 (MySQL: max 156 ms, no errors). Measured with ~/fundb-drivers/bin/ddl2.py. Better: wait in line, per server and between servers, and conflict only on what a change really uses.

## Small
- TLS without a configured certificate: MySQL makes one itself.
- performance_schema.session_connect_attrs is empty; Com_stmt_* counters.
- SET GLOBAL max_allowed_packet; several result sets with column inspection; INT(11) display width; length of DECIMAL UNSIGNED.
- DROP INDEX needed by a foreign key is refused or not in other cases than MySQL when another index replaces it.
- In MySQL mode RETURNING is accepted, and 1093 (table changed and read in a subquery) is not raised.
- Foreign keys with ENGINE=MyISAM: 1822. Engine names are not kept. Descending indexes in SHOW INDEX (Sequelize).
- An error in the order of rows without ORDER BY is not a bug (Diesel, 1 test).

### From Rails (9,281 of MySQL's 9,321 pass)
- SET SESSION wait_timeout = 1: the connection stays open (9 tests; also PyMySQL's test_connection_gone_away, Doctrine's ConnectionLost). Check how late it is closed.
- HAVING that names an alias which is an aggregate: "Reference 'salary' not supported (reference to group function)" (test_find_scoped_grouped_having).
- Table options are not kept and not shown: ENGINE=MyISAM, ROW_FORMAT, CHARSET=latin1, COLLATE in SHOW CREATE TABLE as MySQL writes them, /*!50100 PARTITION BY */ form (8 tests).
- Statements with very many ids in IN (...) exceed 10 MB (2 tests): is that reads in the conflict range, or the values?
- Three connections that run find_or_create_by at the same time in transactions: a statement does not come back in time (5 tests). Look at lock waits.
- Character sets ucs2, cp932. Default now() is shown as current_timestamp().

## Fixed in Go, with tests that the port must pass
test/frameworks_test.go and the "unique key, …" scenarios of test/lock_test.go: waiting for unique keys, KILL during LOAD DATA LOCAL, COM_SET_OPTION,
greeting flags, LIMIT parameters, DATE parameters, ENUM defaults, order of foreign keys, FOR UPDATE in read-only transactions, indexes on empty tables.

## Not run yet
Connector/J, MariaDB Connector/J, Hibernate, MySqlConnector, EF Core, TypeORM, Prisma, mysql2 (Ruby), peewee, ent, sea-orm, sqlx.

## Found while writing the Rust protocol (2027-01-01), in the Go version
No compression, no query attributes; JSON parameters and DECIMAL parameters with an exponent refused; large TIME parameters overflow; cursor end flag one fetch early;
ZEROFILL decimals/floats not padded in binary rows; 1243 says stmt_execute instead of mysqld_stmt_execute. All done in rust/crates/wire.

### From Django (18,206 pass, 18,240 on MySQL; one worker; results in ~/fundb-drivers/out/django.bad.json)
- CAST(DATE_FORMAT(x, ...) AS TIME) or what Trunc of a TIME sends gives NULL (8 tests test_trunc_*_func).
- CHAR(n USING utf16) (4 tests), utf8mb4 collations that are not there (test_ci_cs_db_collation).
- A foreign key's index stays as a second index after the column changed to OneToOne / kept index (2 tests).
- TRUNCATE or the reset of AUTO_INCREMENT: test_autoincrement_reset2 gets 3 instead of 1.
- update_or_create in a transaction waits too long for a row (test_creation_in_transaction).
- multiple_database.tests.QueryTestCase: 14 tests fail after one error inside a transaction; find the first error.

## Defect in Go found by the port of transactions (2027-01-01), not fixed in 27.1.1
AllocateIDs wraps around at the end of BIGINT UNSIGNED: after id 18446744073709551614 the first INSERT fails with 1467 as it should, the next ones get ids 0, 1, 2, 3. Rust fails every time.
START TRANSACTION asks for the read version at once and keeps it if the first statement comes within the time that a version takes (Txn.Arrive / versionTime). On a loaded server that time is long, and a commit
of another session that ended before the first SELECT is not seen (MySQL takes the snapshot at the first read). Seen in the Rust port of the same rule; being fixed there. Go 27.1.1 has it.

## Must be in the Rust release (user's decision 2027-01-01: no Go release for these, noted for Rust)
- MySQL Connector/J connects: @@performance_schema and the other system variables of MySQL answer (467 of 656 give 1193 in 27.1.1). Permanent test with Connector/J over the network.
- `mysqldump --all-databases` writes a complete dump: SHOW DATABASES lists `mysql`. Permanent test that the dump is not empty and loads again.
- The first SELECT after START TRANSACTION sees everything committed before it, also on a loaded server.

## From the survey of developer tools (2027-01-01); details, and what works: ~/fundb-tools/findings.md
Stop a tool: FLUSH TABLES [t] WITH READ LOCK; the variables innodb_stats_persistent, max_user_connections, innodb_adaptive_hash_index, report_host; RENAME and other DDL must wait for LOCK TABLES before checking names (gh-ost);
performance_schema.setup_instruments, metadata_locks, threads and SUM_TIMER_FETCH in table_io_waits_*; INFORMATION_SCHEMA.STATISTICS.TABLE_SCHEMA as a column name; table option ENCRYPTION='N'; TLS with an own certificate by default.
Smaller: remember the collation asked for (Terraform); print_identified_with_as_hex; default 0 of view columns; schema names in VIEWS; AUTO_INCREMENT=n; SHOW BINLOG EVENTS; SHOW ENGINE ... STATUS; more status counters.
Go fixes for Connector/J and --all-databases, with network tests, not pushed: ~/fundb-tools/go-fixes-not-pushed.patch
Requirements of PostgreSQL tools, for ~/fundb-ops/postgresql-design.md: the PostgreSQL part of findings.md, ~/fundb-tools/pg/wants.md, and all their statements in ~/fundb-tools/results/pg/out.

## Still to do for the wire crate (2027-01-01)
- Implement Handler::execute_many in the server (bulk execution of MariaDB clients), then set Config.extended. Own TLS certificate at the first start; the proof in the login OK then makes MariaDB 11.4+ clients accept it (native password).
- Extended metadata (JSON, UUID, INET names of types), progress reports; mysqlbinlog --stop-never and real replicas; MariaDB's C and Python connectors with bulk.
- Give memory back in crates/server: after 100,000 connections left, 107 KB were live but glibc kept 64-144 MB (no leak; reused, no growth over rounds). malloc_trim(0) once, in spawn_blocking, cfg(target_env = "gnu"): 144 -> 10 MB in 17 ms, not visible
  in latency. Rule: when much less is in use than at the last peak and it has stopped falling; better by bytes in use (memory accounts) than by connections only, so that large results and loads count too. Measure other allocators on the whole server first.

## Transactions, for the compatibility page of the Rust version (2027-01-01)
- REPEATABLE READ: a transaction that begins with a change or FOR UPDATE shows later plain reads as of that first statement; MySQL takes the snapshot at the first plain read (decided: stays, a fix costs 3.5x for short transactions of one session).
- No gap locks: an INSERT into a range that another transaction relies on does not wait; the other one fails at COMMIT if it has changed something.
- Go 27.1.1: FOR UPDATE of a range after the first statement misses rows added meanwhile. Fixed in Rust.
- Rust store, MariaDB's snapshot isolation (`pinned`): a plain read, then FOR UPDATE of a row that another transaction only locked with FOR UPDATE, gives 1020 although the row is unchanged (write conflict of `guard`). Compare with MariaDB 12.3 (ma123), then fix.
- User documentation of the Rust version: a row used as a mutex works within servers that share locks; otherwise, and in optimistic mode, FOR SHARE that commits first does not protect (crate docs of store, 'Waiting for a lock').

## MySQL defect seen by the gate (2027-01-01, MySQL 9.7.4; search for duplicates before filing)
Join of a `utf8mb4_0900_ai_ci` column (NO PAD) with a `utf8mb4_bin` column (PAD SPACE): `a JOIN b ON a.v=b.vv` returns 59 rows through the index on a.v ("Index range scan ... re-planned for each iteration") and 77 with IGNORE INDEX (v). Lost rows: a.v = 'a ' against b.vv = 'a'. FunDB returns 77. In the differential test: MySQL should be asked with IGNORE INDEX, or these joins be listed as known.
Also there: `SELECT DISTINCT v` under a case-insensitive collation may show 'a' or 'A'; not a difference.

## Gaps of the Rust version in system variables (2027-01-01)
- SET PERSIST_ONLY gives 1235. SET PERSIST works, and RESET PERSIST.
Second MySQL defect from the gate (2027-01-01, 9.7.4; duplicates not searched): a hash join loses rows of a LEFT JOIN on long decimals; with NO_BNL the answer is FunDB's (seed 71, reported by the optimizer agent, not checked by me yet).
Difference to decide: `-1 IN (..., 18446744073709551615)` with a column in the list: MySQL true, FunDB (Go and Rust) false.
Go 27.1.1 (noted only): `ROUND(bu, -1)` of BIGINT UNSIGNED 18446744073709551615 sends 18446744073709551620, which is outside the type; Go clients fail to read the row. Rust is right (seed 74).

## Table changes of the Rust version: limits for now (2027-01-01)
- While a unique index is being built, a long transaction (older than 5 seconds, `fundb_long_transactions`) that writes the table fails with 1213: the history has no entries of an index that is not complete. To try again helps. MySQL has it wait at COMMIT or lets it go on.
- LOCK TABLES does not wait for transactions under way that have used the table: they fail with 1213. MySQL waits for them.
