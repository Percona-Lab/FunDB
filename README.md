# FunDB

FunDB is an experimental MySQL-compatible database built on the
[FoundationDB](https://github.com/apple/foundationdb) engine. Clients connect
with the MySQL protocol; rows, indexes and transactions live in FoundationDB.
FunDB servers keep no data of their own, so you can run several against one cluster.

FoundationDB is used as is: it is a submodule pinned to a commit of its `main`
branch (9.0.0, `f47553d`), built from unmodified source.

> **Status: early version, not for production.** Its goal so far is to run
> sysbench's OLTP tests, TPC-C, WordPress and much of MySQL's own test suite. The code, tests and measurements were
> produced with an AI assistant and have not been reviewed in detail by a person,
> so they may contain mistakes. Please report what you find.

## What works

* The sysbench 1.0 OLTP tests: `prepare` with secondary indexes,
  `oltp_point_select`, `oltp_read_only`, `oltp_read_write`, `oltp_write_only`,
  `oltp_update_index`, `oltp_update_non_index`, `oltp_insert`, `cleanup`
* TPC-C without stored procedures, [in three implementations](#tpc-c), including
  their consistency checks
* [WordPress 7.2](#wordpress): installation, admin pages, block editor, search
  and media
* [Compatibility modes](docs/compatibility.md): MySQL 9.7 (the default), MySQL 8.0 or MariaDB 13.1, for the whole instance or one tenant
* [Most of the test suites](#the-test-suites-of-mysql-and-mariadb) of these three, in the areas FunDB covers
* Queries: joins, subqueries, `LATERAL` and other derived tables, `WITH` including
  `RECURSIVE`, window functions, `GROUP BY ... WITH ROLLUP`, `UNION`, `INTERSECT`,
  `EXCEPT`, with MySQL's rules for `ONLY_FULL_GROUP_BY`; most of MySQL's built-in
  functions; `EXPLAIN` as table, tree and JSON, and [`EXPLAIN ANALYZE`](docs/operations.md#plans)
* Changes: `INSERT` with `IGNORE`, `ON DUPLICATE KEY UPDATE` and `SELECT`,
  `REPLACE`, `UPDATE` and `DELETE` on one or several tables or through views
* Stored procedures and functions, triggers, views, prepared statements, user
  variables
* [Events](docs/operations.md#events): each execution happens once, on one of the servers, and goes on when servers fail
* [Accounts, roles and privileges](#accounts) down to single columns and routines
* `JSON_TABLE` and the other JSON functions
* Tables: primary, unique, secondary, prefix, descending and functional indexes,
  foreign keys with their actions, `CHECK` constraints, generated and invisible
  columns, default expressions, temporary tables, `AUTO_INCREMENT`;
  `CREATE TABLE ... LIKE` and `... SELECT`, `ALTER TABLE`, and index creation while
  the table is being written
* [Partitions](docs/operations.md#partitions) by `RANGE`, `LIST`, `HASH` and `KEY`, also `COLUMNS`, `LINEAR` and subpartitions, with all of MySQL's `ALTER TABLE ... PARTITION`
  statements. Dropping, emptying or exchanging one takes milliseconds whatever its size
* Transactions with row locks at all four isolation levels, [tested for what each has to prevent](docs/architecture.md#what-can-happen-at-each-level) across servers, savepoints, `SELECT ...
  FOR UPDATE [NOWAIT | SKIP LOCKED]`, deadlock detection, `LOCK TABLES` and
  `GET_LOCK()`
* [Replication](docs/replication.md) from MySQL and MariaDB to FunDB, and from FunDB to MySQL, by GTID or position. If a
  FunDB server dies, another one goes on, without losing or repeating a change
* [Additions from MariaDB](docs/mariadb.md) that MySQL lacks: `INSERT`, `UPDATE` and `DELETE` with `RETURNING`,
  sequences, tables like `seq_1_to_100`, `CREATE OR REPLACE` and `IF EXISTS` nearly everywhere, `EXECUTE IMMEDIATE`,
  `BEGIN NOT ATOMIC`, tables that [remember what they were](docs/mariadb.md#tables-that-remember) with queries of any moment in the past, periods,
  `UUID` and `INET6` columns, `UUID_v7()` and more. They do not change what MySQL statements do.
  In the mode of MariaDB there is also [`sql_mode=ORACLE`](docs/mariadb.md#sql_modeoracle) with packages
* All data types. Text is Unicode (utf8mb4) and sorted and compared
  exactly as MySQL's `utf8mb4_0900_ai_ci`, `utf8mb4_0900_as_cs`,
  `utf8mb4_0900_bin` or `utf8mb4_bin` do.
* [Full-text search](docs/architecture.md#full-text-search): `FULLTEXT` indexes and `MATCH ... AGAINST` in natural language and
  boolean mode, with the ranks of InnoDB, and the `ngram` parser for Chinese, Japanese and Korean
* [Vector search](docs/architecture.md#vector-search): `VECTOR` columns and indexes, and the 10 nearest of a million rows in milliseconds, with the functions of
  MySQL, HeatWave and Percona Server, and MariaDB. An index is up to date with each transaction and grows without blocking
* [Spatial data](docs/spatial.md): all geometry types, `SPATIAL` indexes, 6,380 reference systems, and the functions of MySQL or of MariaDB, whichever
  the instance follows. Places in an area or near a point come from the index
* [`LOAD DATA`](docs/operations.md#load-data), `LOCAL` too, in one transaction as in MySQL, or with `COMMIT EVERY` in many, for files of any size
* [Exports](docs/operations.md#exporting-data) of tables and query results with `SELECT ... INTO OUTFILE`, to files or directly to S3 storage: text as in MySQL, CSV, compressed or not, Parquet and DuckDB
* [Long transactions](docs/operations.md#long-transactions), if you turn them on: reports, dumps and transactions that take longer than FoundationDB's 5 seconds
* [Large transactions](docs/operations.md#large-transactions), if you turn them on: more changes than FoundationDB's 10 MB, which still appear all at once or not at all
* [XA transactions](docs/operations.md#xa-transactions) over several databases, as in MySQL: what is prepared survives the death of clients and servers, and can be committed from any server
* [JavaScript](docs/operations.md#javascript) in stored functions and procedures, as in Percona Server 9.7 (`LANGUAGE JS`) and MySQL Enterprise (`LANGUAGE JAVASCRIPT`), with SQL in procedures, and libraries. Functions run on all cores
* [Compressed columns](docs/operations.md#compressed-columns) as in Percona Server and MariaDB, with dictionaries, by zlib, LZ4 or zstd
* [Memory limits](docs/operations.md#memory): a server sets its own from the memory of the machine or container. When it runs short, single statements wait or fail, and the server goes on. Results of any size are sent while they are read
* [Monitoring](docs/operations.md#monitoring): metrics for Prometheus, statistics per statement, table and index in
  `performance_schema`, a log of slow statements, who waits for whose lock, [the delay of replicas](docs/operations.md#metrics-of-replication), `SHOW STATUS`; and [alarms](docs/operations.md#alarms) and a
  [Grafana dashboard](docs/operations.md#dashboard-for-grafana) for FunDB and the FoundationDB cluster below it
* [Packages and a container image](docs/operations.md#installing), settings that [fit small servers](docs/operations.md#small-servers), and a [Unix socket](docs/operations.md#unix-socket) for clients on the same machine
* [AI agents](docs/agents.md): a built-in MCP server for users, administrators and tenants, and skills to install, in Claude Code with
  `/plugin install fundb --marketplace Percona-Lab/FunDB`
* `sql_mode`, warnings and MySQL's error codes and messages, session time zones,
  `SHOW` and the main `information_schema` tables

Not supported: other character sets, `HANDLER`,
`FULL OUTER JOIN` (which MySQL does not have either).
Unsupported statements return an error rather than a wrong result; the few that
are accepted without full effect are listed here.

Differences that applications notice:

* `latin1` and `ascii` databases, tables and columns are created as `utf8mb4`, with a
  warning. They hold any character, sort like `utf8mb4_0900_ai_ci` (or `utf8mb4_bin`), and `é` takes 2 bytes.
* Other Unicode collations that ignore case and accents, such as
  `utf8mb4_unicode_520_ci` and `utf8mb3_general_ci`, are accepted and treated as
  `utf8mb4_0900_ai_ci`. Unlike them, it counts spaces at the end of a text.
* `MATCH` sees what its own transaction has written, and finds [some rows](docs/architecture.md#differences-from-innodb) that InnoDB
  misses. Words have 3 to 84 characters and stopwords are InnoDB's; neither can be changed.
* `EXPLAIN` shows FunDB's own plan in MySQL's formats, with costs in microseconds.
  "Using parallel workers" in the table format means that the query uses all cores. Index hints such as `FORCE INDEX`, and
  `ALGORITHM` and `LOCK` in DDL statements, have no effect. `CHECK TABLE` does not read the table.
* `ALTER TABLE` takes effect at once if the stored rows still fit. Otherwise it
  copies them while the table stays in use.
* A transaction can last 5 seconds and write 10 MB at most, which are
  FoundationDB's limits. A single long query is bound by the 5 seconds too, unless you turn on
  [long transactions](docs/operations.md#long-transactions), which make writes more expensive.
  With them, [large transactions](docs/operations.md#large-transactions) can change more than 10 MB.
* `SET fundb_bulk_load = ON` lets a session load more than that in one
  transaction: FunDB then commits it in parts, so `ROLLBACK` undoes only the
  last part.
* Transactions that change the same rows wait for each other, also across FunDB servers that
  [share row locks](docs/operations.md#row-locks). With `fundb_lock_mode = OPTIMISTIC` they never wait. In all modes some
  conflicts show up as error 1213 at `COMMIT`; applications should run the transaction again, as they would after a
  MySQL deadlock. `LOCK TABLES` works within one server, `GET_LOCK()` across servers.
* One cluster can serve many [tenants](docs/operations.md#tenants), each with its own databases and limits, and either a port
  and accounts of its own or a single user at the shared port.
* [Branches](docs/operations.md#snapshots-and-branches): copies of a database for development and tests that are there at once, whatever the size, and store only what is different; one that turns out to be worth keeping can become independent
* A server [holds 100,000 connections](bench/scaling/README.md#many-connections) that send a query every few seconds.

The [documentation](docs/README.md) tells [how it all works](docs/architecture.md), [how to run it](docs/operations.md)
and [how to change it](docs/development.md).

## Install

Packages for Debian, Ubuntu and RHEL-like systems and a container image have FunDB together with the FoundationDB it needs, so there is nothing to
compile. A server with 1 GB of memory is enough to start; [Installing](docs/operations.md#installing) has the details,
[Small servers](docs/operations.md#small-servers) what to expect.

```bash
apt install ./fundb_*_amd64.deb ./fundb-foundationdb_*_amd64.deb
fundb-setup single      # FoundationDB and FunDB with all data on this machine
```

If the [releases](https://github.com/Percona-Lab/FunDB/releases) have none yet, `packaging/build.sh` makes them after `make fdb`.

## Build and run

You need Linux x86-64, Docker, a C compiler and Go 1.27. Building FoundationDB
took about 13 minutes on 16 cores and needs about 2 GB of memory per parallel
job; set `JOBS` to limit them.

```bash
git clone https://github.com/Percona-Lab/FunDB && cd FunDB
make fdb       # FoundationDB, in its official build image
make build     # bin/fundb
make test      # starts a temporary FoundationDB cluster by itself
               # MYSQL_DSN='user:password@tcp(host:3306)/' also compares query
               # results with that MySQL server, in a temporary database

scripts/cluster.sh start /tmp/fundb-data     # a local FoundationDB cluster
bin/fundb -cluster-file /tmp/fundb-data/fdb.cluster
mysql -h127.0.0.1 -uroot
```

The first server that uses a cluster creates the account `root`@`%`, with the
password in the environment variable `FUNDB_PASSWORD` or without one. FunDB listens on
127.0.0.1:3306, and on other addresses only if that account has a password.
`bin/fundb -h` lists all options.

## Accounts

Accounts work as in MySQL and are shared by all FunDB servers of a cluster:

```sql
CREATE USER app@'10.0.%' IDENTIFIED BY '...';
GRANT SELECT, INSERT, UPDATE (note) ON shop.orders TO app@'10.0.%';
CREATE ROLE reports;  GRANT SELECT ON shop.* TO reports;  GRANT reports TO app@'10.0.%';
```

* Privileges on everything, databases (also with patterns), tables, columns and
  routines; dynamic privileges; roles with default roles; `SQL SECURITY DEFINER`
  and `INVOKER` for views, routines and triggers; `SHOW GRANTS`, the tables in
  `mysql` that list accounts, and the views of `information_schema`, which show each
  user only what they may see.
* Logins with `caching_sha2_password` (the default) or `mysql_native_password`, on
  connections with or without TLS. Password hashes from MySQL can be used as they are, with
  `CREATE USER ... IDENTIFIED WITH ... AS`.
* Locked accounts, expired passwords, `RETAIN CURRENT PASSWORD` and `REQUIRE SSL`.
* A change counts from the next statement on every server, also for sessions that are
  open. `FLUSH PRIVILEGES` has nothing to do.

An account can have a quota, so that a batch job leaves something to others:
`ALTER USER batch REQUEST_UNITS 500 WITH MAX_USER_CONNECTIONS 20`, see
[quotas for accounts](docs/operations.md#quotas-for-accounts).

Forgotten the password? Start a server with `-reset-password` and the new one in
`FUNDB_PASSWORD`.

Not supported: proxy users, `REQUIRE X509` and other checks of certificates, limits per
hour, locking after failed logins, password history, and accounts at host names other
than `localhost`, because FunDB does not look up names. `CREATE VIEW` needs `SELECT` on the
columns, where MySQL is content with any privilege on them. `ANALYZE TABLE` needs
`SELECT` and `INSERT` on the whole table.

## sysbench

```bash
bench/sysbench.sh prepare                         # 4 tables of 1M rows
bench/sysbench.sh run oltp_point_select 64 60     # threads, seconds
bench/sysbench.sh cleanup
```

Results of `oltp_point_select` on 2026-12-28, 30 seconds per line, no errors:

| Client threads | QPS, default settings | p99 ms | QPS, 6 FoundationDB client threads | p99 ms |
|---:|---:|---:|---:|---:|
| 1 | 1,758 | 0.80 | 1,576 | 0.87 |
| 16 | 13,992 | 4.41 | 18,768 | 2.14 |
| 64 | 23,798 | 5.77 | 39,270 | 4.74 |
| 256 | 29,590 | 10.46 | 64,105 | 9.06 |

In a [comparison with Percona Server 9.7](bench/README.md) on one machine and a
table of 1M rows, FunDB reached about a third of its throughput in
`oltp_read_write` and between 1/18 and 1/5 in `oltp_point_select`.

Read the table as a first baseline, not as FoundationDB's limits. One virtual
machine (16 dedicated AMD EPYC Milan vCPUs, 64 GB) ran sysbench 1.0.20, FunDB
and FoundationDB together. The cluster had 9 processes (1 log, 4 storage,
4 stateless), one copy of the data and the `ssd-2` engine;
`scripts/cluster.sh` sets up the same with `ssd-redwood-1`, which was
[faster in most tests](bench/README.md#foundationdb-storage-engines). The data (4 tables of 1M rows, uniform access)
fits in memory. The right-hand columns add only
`-fdb-client-threads 6 -fdb-client-library build/fdb/dist/lib/libfdb_c.so`.

## TPC-C

[bench/tpcc.sh](bench/tpcc.sh) runs [sysbench-tpcc](https://github.com/Percona-Lab/sysbench-tpcc):

```bash
export SYSBENCH_TPCC=/path/to/sysbench-tpcc SCALE=10   # warehouses
bench/tpcc.sh prepare
bench/tpcc.sh run 16 60        # threads, seconds
bench/tpcc.sh check            # TPC-C's consistency conditions
```

It also runs go-tpc and [tpcc-mysql](https://github.com/Percona-Lab/tpcc-mysql).
tpcc-mysql needs a fix of its own: it writes 25 bytes into a client buffer of 24
(set `MAX_ITEM_LEN` in `tpc.h` to 25).

In a [comparison](bench/README.md#tpc-c) with 10 warehouses on one machine, FunDB
completed about a third as many transactions per second as Percona Server 9.7.

[On a cluster of 4 data nodes](bench/cluster/README.md) with 200 warehouses it was about
as fast as Vitess (15 to 18% faster with 16 client threads, 6 to 10% slower with 256) and
faster than TiDB (by 21 to 48%) and OceanBase (by 7 to 50%). One Percona Server with as
many vCPUs as the 4 nodes together was faster than all four. FunDB, TiDB and OceanBase
answered all 34 analytical queries over several shards correctly; Vitess did not.

## Analytical queries

FunDB runs a large query on all cores of its server and reads from all storage servers at
once. This is how more queries finish within FoundationDB's 5 seconds. With queries like
those of TPC-H and the Star Schema Benchmark, on one machine with 16 cores and 6 million
rows in the largest table:

| | FunDB, sum of all queries | MySQL 8.4 | Slowest on FunDB |
|---|---:|---:|---:|
| TPC-H-like, 22 queries | 23.0 s | 27.1 s | 4.0 s |
| Star Schema Benchmark, 13 queries | 10.1 s | 44.0 s | 1.3 s |

All answers were the same as MySQL's. MySQL uses one core per query, so this compares how long
a user waits, not efficiency. [Details](bench/README.md#analytical-queries), single
queries and how to run them.

The 103 queries of TPC-DS, counting variants, were tried on a small data set:
99 give MySQL's answer, 2 finish only on FunDB within 10 seconds, and 2 use `FULL OUTER JOIN`.

[test/regression](test/regression/README.md) runs all of this, WordPress' tests, sysbench,
TPC-C and the test suites of MySQL and MariaDB with one command and shows what got better or worse.

## WordPress

Use FunDB as the database server in `wp-config.php`; nothing else changes:

```php
define( 'DB_HOST', '127.0.0.1:3306' );
define( 'DB_CHARSET', 'utf8mb4' );
define( 'DB_COLLATE', '' );
```

The installer, the admin pages, posts with revisions, media uploads, comments,
search and feeds work. WordPress' own PHPUnit tests, about 30,000, ran against
FunDB and MySQL 8.4 for comparison. The groups `ajax`, `ms-files`, `ms-required`
and `external-http` were left out, and so were tests that end PHP. All but 34
had the same outcome on both; several hundred fail on both in this test setup.

The 34 fail only on FunDB. They test character sets and collations that FunDB
does not have (33) and spatial columns (1). (The whole run was on 2026-12-28. The groups for
the database, queries, terms, comments, users and options ran again on 2026-12-29.) Plugins may use SQL
that FunDB lacks; it then returns an error that names what is missing.

On a small machine with about 50 posts, pages took 1.3 to 2.5 times as long as with
MySQL: 118 ms instead of 93 ms for the front page, 140 ms instead of 80 ms for the
list of posts in the admin area.

To back up a site or move it, dump it with these options of MySQL's `mysqldump`,
because FunDB has no histograms and locks tables in one server only:

```bash
mysqldump --skip-lock-tables --skip-add-locks --no-tablespaces --column-statistics=0 \
  -h127.0.0.1 -uroot -p wordpress > wordpress.sql
```

Each table is read separately, so nothing should change the site meanwhile, unless
[long transactions](docs/operations.md#logical-dumps) are on and you add `--single-transaction`.
Dumps of FunDB name `ENGINE=FoundationDB`; replace that with `InnoDB` to load one
into MySQL. For a dump taken from MySQL and meant for FunDB, `--skip-add-locks` is
the option that matters. With a password, MySQL's command-line clients also need
`--get-server-public-key`, or TLS.

## The test suites of MySQL and MariaDB

[test/mtr](test/mtr/README.md) runs the statements of the regression tests of MySQL 9.7.4, MySQL 8.0.46
and MariaDB 13.1.2 on FunDB, in the [mode](docs/compatibility.md) for each, and on the real server side by
side. It compares every result, error and column name.

On 2026-12-31, with 30 seconds per test:

| Suite and mode | Tests that ran | Without any difference | Statements with the same outcome, average per test | Of all statements |
|---|---:|---:|---:|---:|
| MySQL 9.7.4 in `mysql9.7` | 941 | 426 | 92.0% | 99.3% |
| MySQL 8.0.46 in `mysql8.0` | 854 | 392 | 92.3% | 99.3% |
| MariaDB 13.1.2 in `mariadb` | 1,057 | 417 | 85.9% | 95.8% |

Tests of areas FunDB does not aim at are left out: other character sets,
replication, administration and storage engines. [Its README](test/mtr/README.md) tells exactly what is skipped, how
to run it and what still differs.

## License

Apache License 2.0, the same as FoundationDB.

Spatial functions use [simplefeatures](https://github.com/peterstace/simplefeatures) and [geodesic](https://github.com/tidwall/geodesic) (both MIT); parts follow Boost.Geometry (Boost Software License). The table
of reference systems contains data of the EPSG Dataset, owned by IOGP, of PROJ (MIT) and of Esri (Apache 2.0): [NOTICE](internal/geo/srs/NOTICE).
`internal/js/js.wasm` is [QuickJS-ng](https://github.com/quickjs-ng/quickjs), compiled. It has the [MIT license](internal/js/wasm/LICENSE.quickjs).
