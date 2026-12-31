# Compatibility modes

MySQL 9.7, MySQL 8.0 and MariaDB differ in what they report, allow and return. A FunDB instance follows one of them:

| Mode | Follows | Reports as its version |
|---|---|---|
| `mysql9.7`, the default | MySQL 9.7.4 | `9.7.4-FunDB-0.1.0` |
| `mysql8.0` | MySQL 8.0.46 | `8.0.46-FunDB-0.1.0` |
| `mariadb` | MariaDB 13.1.2 | `13.1.2-MariaDB-FunDB-0.1.0` |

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
| `EXPLAIN` | MariaDB's columns, `SIMPLE` | MySQL's |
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
* `MD5()` and `SHA1()`, which MySQL 9.7 has moved to a component, are built in.
* MariaDB's collations `utf8mb4_uca1400_ai_ci`, `_as_ci` and `_as_cs`, also with `nopad`, so that dumps of MariaDB load in every mode.
* The collation `utf8mb4_uca1400_ai_ci` orders characters by the Unicode version of `utf8mb4_0900_ai_ci`. Characters added to Unicode
  since then can sort otherwise than in MariaDB.
* The [binary log](replication.md#mysql-as-a-replica-of-fundb) is that of MySQL 8.4 whatever the mode, so that a MySQL server can replicate from an
  instance in MariaDB mode. Types, defaults and names of constraints are translated.
* Transactions, locks, limits and speed.
* `SELECT ... INTO OUTFILE` and `INTO DUMPFILE` write the same bytes as MySQL 9.7, with [more formats and S3](operations.md#exporting-data) on top. Where the clause has no place, FunDB always gives an error, while MySQL
  ignores it in `CREATE TABLE ... SELECT` and `INSERT ... SELECT` and accepts it in the last part of a `UNION` in parentheses. With `CHARACTER SET`, bytes of binary columns stay as they are, where MySQL cuts them at the first one that is no
  character. After an error FunDB leaves no file.

## What FunDB lacks

An unknown statement is an error in every mode, never a wrong result. Besides what FunDB
[does not support at all](../README.md#what-works), programs written for MariaDB can meet these:

* `sql_mode=ORACLE`, packages, `ROW` types, `FOR` over the rows of a query or a cursor, `SYS_REFCURSOR`
* `DENY`, `BACKUP STAGE`, `SET PATH`, events, application-time periods and system-versioned tables
* dynamic columns, `UNIQUE` keys on whole `BLOB` and `TEXT` columns
* `GROUP BY a DESC`
* the ranks of MariaDB's Aria and MyISAM tables: `MATCH` gives those of InnoDB

Accounts have `MAX_USER_CONNECTIONS` and [quotas](operations.md#quotas-for-accounts) of FunDB, but no limits per hour, and no `REQUIRE` beyond `SSL`. `EXPLAIN` has the table format only.

## How it is tested

Each mode is compared with the real server: with FunDB's own scripts, whose expected results
come from MySQL 9.7.4, MySQL 8.0.46 and MariaDB 13.1.2, and with the
[test suites of the three servers](../test/mtr/README.md), statement by statement. What the tests leave out, such as other character sets, is
listed there.

On 2026-12-30, with 30 seconds per test:

| Suite and mode | Tests that ran | Without any difference | Statements with the same outcome, average per test | Of all statements |
|---|---:|---:|---:|---:|
| MySQL 9.7.4 in `mysql9.7` | 856 | 388 | 91.6% | 99.3% |
| MySQL 8.0.46 in `mysql8.0` | 772 | 351 | 92.2% | 99.3% |
| MariaDB 13.1.2 in `mariadb` | 973 | 371 | 84.1% | 95.2% |

> The tests, measurements and this text were produced with an AI assistant and only
> spot-checked by a person. They may contain mistakes.
