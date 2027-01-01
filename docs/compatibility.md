# Compatibility modes

MySQL 9.7, MySQL 8.0 and MariaDB differ in what they report, allow and return. A FunDB instance follows one of them:

| Mode | Follows | Reports as its version |
|---|---|---|
| `mysql9.7`, the default | MySQL 9.7.4 | `9.7.4-FunDB-27.1.1` |
| `mysql8.0` | MySQL 8.0.46 | `8.0.46-FunDB-27.1.1` |
| `mariadb` | MariaDB 13.1.2 | `13.1.2-MariaDB-FunDB-27.1.1` |

The last three numbers are the [version of FunDB](operations.md#upgrades): year, month, and the number of the release in that month.

```sql
SET GLOBAL fundb_compatibility = 'mariadb';                         -- this instance
CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY '...' COMPATIBILITY 'mysql8.0';
ALTER TENANT shop COMPATIBILITY 'mariadb';
SELECT @@fundb_compatibility, VERSION();
```

`fundb -compatibility mariadb` does the same as `SET GLOBAL` when a server starts.

* The mode belongs to the instance, not to a server or a connection. It is stored, and other servers follow within 3 seconds.
* Each [tenant](operations.md#tenants) has its own. A new one gets that of the operator's instance unless `COMPATIBILITY` says otherwise.
* Connections keep the mode in which they began.

**Choose the mode before you create tables.** The data stay the same when you change it, but some things are fixed when a table is
created: its default collation, whether `JSON` is a type of its own, and the names of constraints. Values of stored generated columns
and of functional indexes are computed in the mode of the session that writes the row. An expression that has another result in the
new mode, such as a quotient or a JSON text, then has old and new results side by side.

## What the mode changes

### MySQL 8.0

The differences from 9.7 are small. In `mysql8.0`:

* Foreign keys get error messages and generated names as 8.0 has them, and may refer to a key that is not unique.
* Text that is no number is a truncated value for a `FLOAT` or `DOUBLE` column, not an incorrect one.
* Dates are compared with malformed text in the way of 8.0: other warnings, and fewer errors.
* Quotients of decimal numbers have 8.0's number of digits.
* With `sql_generate_invisible_primary_key`, a table gets the invisible key also if it has a unique key without `NULL`.
* `@@default_authentication_plugin` exists.

### MariaDB

| | `mariadb` | MySQL modes |
|---|---|---|
| Default `sql_mode` | without `ONLY_FULL_GROUP_BY`, `NO_ZERO_DATE` and `NO_ZERO_IN_DATE` | with them |
| Default collation | `utf8mb4_uca1400_ai_ci`, which ignores spaces at the end | `utf8mb4_0900_ai_ci`, which counts them |
| New accounts log in with | `mysql_native_password` | `caching_sha2_password` |
| [JSON](#json) | text with `CHECK (json_valid(...))`, returned as it was written | a type of its own; keys sorted, spaces normalized |
| `SHOW CREATE TABLE`, `information_schema` | in MariaDB's form: `int(11)`, `current_timestamp()`, fewer parentheses, `CONSTRAINT_1`, foreign keys named `1`, `2` | in MySQL's |
| Fractions of a second that do not fit | cut off, unless `sql_mode` has `TIME_ROUND_FRACTIONAL` | rounded, unless it has `TIME_TRUNCATE_FRACTIONAL` |
| `&`, `\|`, `^`, `~`, `<<`, `>>` on binary strings | on numbers | on the bytes |
| A `CHECK` that fails | error 4025 | error 3819 |
| Changing a row that others have changed since the transaction began to read | error 1020, `innodb_snapshot_isolation = ON` | works on the latest row; the variable is there, but `OFF`. See [isolation](architecture.md#what-can-happen-at-each-level) |
| [Spatial data](spatial.md#what-the-mode-changes) | on a plane, `REF_SYSTEM_ID`, `POINT(x y)` | on the ellipsoid if the reference system has one, `SRID`, latitude first |
| Error numbers | MariaDB's, where they differ: 1901, 1969, 1005 ... | MySQL's |
| `WITH RECURSIVE` with too many rounds | a warning and the rows so far, `max_recursive_iterations` | error 3636, `cte_max_recursion_depth` |
| `TIMESTAMP` columns | up to 2106 | up to 2038 |
| Statements for accounts | also `IDENTIFIED VIA`, `IDENTIFIED BY PASSWORD`, `SET PASSWORD = PASSWORD('...')`, `GRANT ... IDENTIFIED BY` that creates the user; `SHOW GRANTS` and privilege names in MariaDB's form | MySQL's |
| `xa_detach_on_prepare` | not there | `ON` |
| `EXPLAIN` | a table with MariaDB's columns; MariaDB's `FORMAT=JSON`; `SHOW EXPLAIN FOR`; `EXPLAIN PARTITIONS` | MySQL's: a tree in `mysql9.7`, whose variable `explain_format` is `TREE`, and a table in `mysql8.0`; two versions of `FORMAT=JSON`; the table always has the column `partitions` |
| `event_scheduler` | `OFF` until you turn it on; intervals keep their old `ENDS` in `ALTER EVENT ... EVERY` | `ON`; `EVERY` without `ENDS` removes it |
| [Partitions](operations.md#partitions) | also `DEFAULT` partitions of `LIST` and `CONVERT PARTITION`; the word `PARTITION` can be left out; generated names and error numbers are MariaDB's | those of MySQL |
| Columns of `VALUES (1, 'a')` | named `1`, `a` | `column_0`, `column_1` |
| `information_schema.global_status`, `global_variables` and the like | there | only in `performance_schema` |
| `TEXT` and `BLOB` columns | can have constant defaults | need an expression in parentheses |
| Words such as `rank`, `system`, `lead` | usable as names | reserved |
| Variables such as `query_cache_type`, `check_constraint_checks`, `old_mode` | known | unknown |
| Comments `/*!50701 ... */` to `/*!99999 ... */` | not run, as they are for MySQL | run up to the version of the mode |
| Comments `/*M! ... */` | run up to MariaDB 13.1 | not run |

### JSON

| | `mariadb` | MySQL modes |
|---|---|---|
| A document in a column | text as it was written, also with a key twice | sorted keys, each once with its last value |
| `$.a` where the key is there twice | the first value | the last value |
| Malformed JSON in a function | `NULL` and a warning, 4036 to 4039 | an error, 3141 |
| Numbers | keep their text: `1.10` | are numbers: `1.1` |
| `JSON_TYPE('1.5')` | `DOUBLE` | `DOUBLE`; `DECIMAL` if it comes from a decimal number |
| Functions give | text, which a function that makes JSON takes as a document | values of the type `JSON` |
| The last item of an array | `$[-1]`, `$[last]` | `$[last]` |
| `JSON_VALUE` | the scalar as text | also with `RETURNING`, `ON EMPTY`, `ON ERROR` |
| Text from a document, `JSON_VALUE(j, '$.name') = 'abc'` | compared with the collation of `j`: exactly for a `JSON` column | compared exactly |
| `JSON_SCHEMA_VALID` | keywords of newer drafts, such as `const`, `if`, `prefixItems`, `dependentRequired`; error 4193 for a keyword with a wrong value | draft 4; such a keyword is ignored |
| Equal documents | `JSON_EQUALS`; `=` compares text | `=` |

`IS JSON` of MariaDB 13.1 works in every mode, as do `->`, `->>`, `CAST(... AS JSON)` and `MEMBER OF` of MySQL.

Dates, times and binary data in a document are kept as JSON strings, for which `JSON_TYPE` gives `STRING`.
`JSON_STORAGE_FREE` is always 0, because FunDB writes a changed document anew.

To find rows by a value in a document quickly, put it in a generated column with an index and name that column in the query:

```sql
ALTER TABLE orders ADD city VARCHAR(50) AS (JSON_VALUE(doc, '$.address.city')), ADD INDEX (city);
SELECT * FROM orders WHERE city = 'Berlin';
```

## What is the same in all modes

* **Features that do not get in the way of the other database.** `RETURNING`, sequences and the other [additions from MariaDB](mariadb.md)
  work in the MySQL modes too; `JSON_TABLE`, `LATERAL`, roles as MySQL has them, functional indexes and invisible primary keys work in `mariadb`.
* [Compressed columns](operations.md#compressed-columns) and dictionaries as in Percona Server, with its error codes, and the `COMPRESSED` of MariaDB, both with LZ4 and zstd on top. FunDB asks for the privilege `CREATE` or `DROP` to create or drop a dictionary, and shows dictionaries
  to everybody, as Percona Server does.
* `STORAGE EXTERNAL` and `STORAGE INLINE` for a column tell whether [large values](operations.md#large-values) are stored apart from the row.
* `INCLUDE (columns)` after the columns of an index adds columns to it [that do not order it](operations.md#covering-indexes).
* `MD5()`, `SHA1()` and `SHA()` are built in. MySQL 9.7 has them only after `INSTALL COMPONENT 'file://component_classic_hashing'`; without it they are unknown functions there, so a
  program that uses them on FunDB in `mysql9.7` needs the component to run on MySQL 9.7.
* MariaDB's collations `utf8mb4_uca1400_ai_ci`, `_as_ci` and `_as_cs`, also with `nopad`, so that dumps of MariaDB load in every mode.
* The collation `utf8mb4_uca1400_ai_ci` orders characters by the Unicode version of `utf8mb4_0900_ai_ci`. Characters added to Unicode
  since then can sort otherwise than in MariaDB.
* The [binary log](replication.md#mysql-as-a-replica-of-fundb) is that of MySQL 8.4 whatever the mode, so that a MySQL server can replicate from an
  instance in MariaDB mode. Types, defaults and names of constraints are translated.
* Transactions, locks, limits and speed.
* [Events](operations.md#events) run in the same way. `CREATE OR REPLACE EVENT` works in all modes.
* `SELECT ... INTO OUTFILE` and `INTO DUMPFILE` write the same bytes as MySQL 9.7, with [more formats and S3](operations.md#exporting-data) on top. Where the clause has no place, FunDB always gives an error, while MySQL
  ignores it in `CREATE TABLE ... SELECT` and `INSERT ... SELECT` and accepts it in the last part of a `UNION` in parentheses. With `CHARACTER SET`, bytes of binary columns stay as they are, where MySQL cuts them at the first one that is no
  character. After an error FunDB leaves no file.

## XA transactions

[XA transactions](operations.md#xa-transactions) have the statements, states and errors of MySQL 9.7 in all modes. These things differ, because of the way FunDB keeps them:

* `XA PREPARE` does what `COMMIT` does otherwise: it finds conflicts. So it can fail with 1613 (`XA_RBTIMEOUT`) or 1614 (`XA_RBDEADLOCK`), and the branch is rolled back. In MySQL this happens before.
* A branch that has only read keeps its row locks until it is finished. MySQL lets go of them at `XA PREPARE`.
* With `xa_detach_on_prepare = OFF` other sessions can finish the transaction although its session still has it. MySQL says 1397 to them.
* If two servers have an active transaction with the same XID, the second one to prepare gets 1440 and is rolled back. On the same server `XA START` says so, as in MySQL.
* `FOR SHARE SKIP LOCKED` also skips rows that a prepared transaction has only read under a lock.
* `XA PREPARE` cannot be a prepared statement, as in MySQL (1295).
* In `mariadb` mode a session stays with its transaction after `XA PREPARE`, the format does not count when XIDs are compared, and `SHOW` works after `XA END`, as in MariaDB. Different is that transactions with temporary tables cannot be prepared, that `PREPARE p FROM 'XA ...'` is an error, and that formats go up to 2^64.

## JavaScript

[Routines in JavaScript](operations.md#javascript) are there in all modes, although MySQL 8.0 and MariaDB have none. `LANGUAGE JS` is compared with Percona Server 9.7.4-4, statement by statement. `LANGUAGE JAVASCRIPT` follows MySQL's manual only, because the server
with it is not free: conversions, names and errors have not been compared with a real one. These things differ:

* **Texts of errors from the engine**, for example of a syntax error, are those of QuickJS and not of V8 or GraalVM. Numbers and SQL states are the same. For a thrown value that is not an `Error`, there is no line.
* `CREATE_JS_ROUTINE` is needed for both languages, for functions, procedures and libraries. MySQL has no such privilege.
* SQL in scripts is for procedures only, as in MySQL, but works in `LANGUAGE JS` as well. Percona Server has no SQL in scripts.
* What a script leaves in `globalThis` is there for the next one of the session with the same rights, as in Percona Server. MySQL gives each routine its own, new with every call. Calls within a script can be deeper than MySQL's 1,000.
* Libraries in WebAssembly are an error (1235). The syntax of a library is checked when it is created.
* A `BigInt` has up to 65,536 bits. There is no `Intl`; `toLocaleString()` and its like know no language.
* `JS_GET_MEMORY_USAGE_JSON()` has the same fields, but for the engine used memory and reserved memory are one number.
* Another language in `CREATE FUNCTION` is error 6002, as in Percona Server. MySQL without the component creates the routine with a warning, and fails when it is called.

## What FunDB lacks

An unknown statement is an error in every mode, never a wrong result. Besides what FunDB
[does not support at all](#what-differs-in-all-modes), programs written for MariaDB can meet these:

* some of [`sql_mode=ORACLE`](mariadb.md#sql_modeoracle), and the modes named after other databases
* `DENY`, `BACKUP STAGE`, `SET PATH`, system versioning by the ids of transactions; system versioning and keys `WITHOUT OVERLAPS` of tables with partitions
* `PARTITION BY SYSTEM_TIME`, `PARTITION BY RANGE ... INTERVAL ... AUTO`, `KEY ALGORITHM=` `BASE31`, `CRC32C`, `XXH32` and `XXH3`, `FULLTEXT`, `SPATIAL` and `VECTOR` indexes on tables with partitions
* dynamic columns, `UNIQUE` keys on whole `BLOB` and `TEXT` columns
* `GROUP BY a DESC`
* the ranks of MariaDB's Aria and MyISAM tables: `MATCH` gives those of InnoDB

Accounts have `MAX_USER_CONNECTIONS` and [quotas](operations.md#quotas-for-accounts) of FunDB, but no limits per hour, and no `REQUIRE` beyond `SSL`. `SHOW ANALYZE FOR` does not exist: `SHOW EXPLAIN FOR` shows the plan of a running statement without numbers.

## How it is tested

Each mode is compared with the real server: with FunDB's own scripts, whose expected results
come from MySQL 9.7.4, MySQL 8.0.46 and MariaDB 13.1.2, and with the
[test suites of the three servers](../test/mtr/README.md), statement by statement. What the tests leave out, such as other character sets, is
listed there.

On 2027-01-01, with 30 seconds per test:

| Suite and mode | Tests that ran | Without any difference | Statements with the same outcome, average per test | Of all statements |
|---|---:|---:|---:|---:|
| MySQL 9.7.4 in `mysql9.7` | 945 | 439 | 92.3% | 99.4% |
| MySQL 8.0.46 in `mysql8.0` | 859 | 400 | 92.5% | 99.3% |
| MariaDB 13.1.2 in `mariadb` | 1,057 | 424 | 86.2% | 95.9% |

> The tests, measurements and this text were produced with an AI assistant and only
> spot-checked by a person. They may contain mistakes.

## What differs in all modes

Not supported in any mode: other character sets, `HANDLER`,
`FULL OUTER JOIN` (which MySQL does not have either).
Unsupported statements return an error rather than a wrong result; the few that
are accepted without full effect are listed here.

Differences that applications notice:

* MySQL's driver for Java, Connector/J, cannot connect, as it reads system variables that FunDB lacks. MariaDB Connector/J works, with
  an address that begins with `jdbc:mariadb://`.
* `mysqldump --all-databases` writes an empty dump, so [name the databases](operations.md#logical-dumps).
* `latin1` and `ascii` databases, tables and columns are created as `utf8mb4`, with a
  warning. They hold any character, sort like `utf8mb4_0900_ai_ci` (or `utf8mb4_bin`), and `é` takes 2 bytes.
* Other Unicode collations that ignore case and accents, such as
  `utf8mb4_unicode_520_ci` and `utf8mb3_general_ci`, are accepted and treated as
  `utf8mb4_0900_ai_ci`. Unlike them, it counts spaces at the end of a text.
* `MATCH` sees what its own transaction has written, and finds [some rows](architecture.md#differences-from-innodb) that InnoDB
  misses. Words have 3 to 84 characters and stopwords are InnoDB's; neither can be changed.
* `EXPLAIN` shows FunDB's own plan in MySQL's formats, with costs in microseconds.
  "Using parallel workers" in the table format means that the query uses all cores. Index hints such as `FORCE INDEX`, and
  `ALGORITHM` and `LOCK` in DDL statements, have no effect. `CHECK TABLE` does not read the table.
* `information_schema` has all tables of the mode's server. Those about InnoDB's insides, `PROFILING`, `OPTIMIZER_TRACE` and the statistics of
  MariaDB's `userstat` are empty, and `GRANTOR` in the `ROLE_..._GRANTS` is `NULL`. FunDB's own tables there begin with `FUNDB_`.
* `ALTER TABLE` takes effect at once if the stored rows still fit. Otherwise it
  copies them while the table stays in use.
* A transaction can last 5 seconds and write 10 MB at most, which are
  FoundationDB's limits. A single long query is bound by the 5 seconds too, unless you turn on
  [long transactions](operations.md#long-transactions), which make writes more expensive.
  With them, [large transactions](operations.md#large-transactions) can change more than 10 MB.
* `SET fundb_bulk_load = ON` lets a session load more than that in one
  transaction: FunDB then commits it in parts, so `ROLLBACK` undoes only the
  last part.
* Transactions that change the same rows wait for each other, also across FunDB servers that
  [share row locks](operations.md#row-locks). With `fundb_lock_mode = OPTIMISTIC` they never wait. In all modes some
  conflicts show up as error 1213 at `COMMIT`; applications should run the transaction again, as they would after a
  MySQL deadlock. `LOCK TABLES` works within one server, `GET_LOCK()` across servers.

## WordPress

Use FunDB as the database server in `wp-config.php`; nothing else changes:

```php
define( 'DB_HOST', '127.0.0.1:3306' );
define( 'DB_CHARSET', 'utf8mb4' );
define( 'DB_COLLATE', '' );
```

The installer, the admin pages, posts with revisions, media uploads, comments,
search and feeds work. WordPress' own PHPUnit tests, about 30,000, ran against
FunDB and MySQL for comparison. The groups `ajax`, `ms-files`, `ms-required`
and `external-http` were left out, and so were tests that end PHP. All but 37
had the same outcome on both; several hundred fail on both in this test setup.

Of the 37, 32 test character sets and collations that FunDB does not have. Three expect a certain order of posts that were
created in the same second, which their queries do not ask for. Two choose posts at random and fail now and then on either server.
(The groups for the database, queries, terms, comments, users, options, posts, media and the REST API ran on 2027-01-01 beside MySQL 9.7,
the others on 2026-12-28 beside MySQL 8.4.) Plugins may use SQL
that FunDB lacks; it then returns an error that names what is missing.

On a small machine with about 50 posts, pages took 1.3 to 2.5 times as long as with
MySQL: 118 ms instead of 93 ms for the front page, 140 ms instead of 80 ms for the
list of posts in the admin area.

To back up a site or move it, use `mysqldump`. It works with its default options; these leave out
locks, which FunDB has within one server only:

```bash
mysqldump --skip-lock-tables --skip-add-locks -h127.0.0.1 -uroot -p wordpress > wordpress.sql
```

Each table is read separately, so nothing should change the site meanwhile, unless
[long transactions](operations.md#logical-dumps) are on and you add `--single-transaction`.
Dumps of FunDB name `ENGINE=FoundationDB`; replace that with `InnoDB` to load one
into MySQL. With a password, MySQL's command-line clients also need
`--get-server-public-key`, or TLS.
