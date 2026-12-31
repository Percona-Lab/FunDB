# Additions from MariaDB

FunDB behaves like MySQL 9.7 unless you choose another
[compatibility mode](compatibility.md). In all modes it also has the features of MariaDB below,
which save round trips, make scripts simpler, or both. For an application written for MariaDB,
choose the mode `mariadb`: then the server reports MariaDB's version and follows its rules.

**They do not change what MySQL statements do.** Each one is syntax that MySQL
reports as an error, or a name that MySQL does not know, and what a user defined
goes first:

* A stored function called `nvl` is used instead of the built-in one.
* A table called `seq_1_to_10` is used instead of the numbers from 1 to 10.
* The server still calls itself MySQL in the MySQL modes, so that drivers and
  applications behave as they do with MySQL.

An application that uses these features needs FunDB or MariaDB, not MySQL.

## Fewer round trips

### RETURNING

`INSERT`, `REPLACE`, `UPDATE` and `DELETE` can return the rows that they wrote.
One statement replaces two or three, and there is no `SELECT ... FOR UPDATE`
before a change just to read a value:

```sql
INSERT INTO orders (customer, total) VALUES (7, 90), (8, 15) RETURNING id, created;
DELETE FROM jobs ORDER BY id LIMIT 1 RETURNING id, payload;
UPDATE district SET next_order = next_order + 1 WHERE id = 3
  RETURNING OLD_VALUE(next_order), tax;
UPDATE accounts SET balance = balance - 10 WHERE id = 5 RETURNING balance INTO @left;
```

* The list can hold `*`, columns and any expression without aggregate functions.
* `UPDATE` returns the new values, `OLD_VALUE(column)` is the one before. All rows
  that match are returned, also those that already had the new values. `UPDATE` of
  several tables can return columns of all of them.
* `INSERT ... SELECT`, `INSERT IGNORE` (only new rows) and `ON DUPLICATE KEY UPDATE`
  (the row as it is afterwards) work too.
* `INTO` puts the values of a single row into user variables or, in stored
  programs, into local ones. More than one row is error 1172.
* The user needs the `SELECT` privilege for the columns.

MariaDB has `RETURNING` for `UPDATE`, and `OLD_VALUE()`, since version 13.0.

### BEGIN NOT ATOMIC

Runs a block with variables, loops and handlers without creating a stored
procedure:

```sql
BEGIN NOT ATOMIC
  DECLARE n INT;
  SELECT COUNT(*) INTO n FROM jobs;
  IF n = 0 THEN INSERT INTO jobs (name) VALUES ('first'); END IF;
END
```

`IF`, `FOR`, `WHILE`, `REPEAT` and `LOOP` can also be statements of their own:
`FOR i IN 1..100 DO INSERT INTO t VALUES (i); END FOR`.

### In stored programs

* `FOR i IN 1..n DO ... END FOR` counts, with `IN REVERSE` downwards.
* `DECLARE price TYPE OF items.price` takes the type of a column or of another variable.

### EXECUTE IMMEDIATE

`PREPARE`, `EXECUTE` and `DEALLOCATE` in one statement:
`EXECUTE IMMEDIATE 'SELECT * FROM t WHERE id = ?' USING 5`. The text can be an
expression.

## Numbers

### Sequences

```sql
CREATE SEQUENCE invoice START WITH 1000 INCREMENT BY 1 CACHE 1000;
SELECT NEXT VALUE FOR invoice;                -- or NEXTVAL(invoice)
CREATE TABLE bills (id BIGINT PRIMARY KEY DEFAULT NEXTVAL(invoice), amount INT);
```

`PREVIOUS VALUE FOR` or `LASTVAL()`, `SETVAL()`, `ALTER SEQUENCE`,
`CREATE OR REPLACE SEQUENCE`, `DROP SEQUENCE` and `SHOW CREATE SEQUENCE` are there
too, and `SELECT * FROM invoice` shows the state.

`CACHE` is how many numbers a FunDB server reserves at a time. With several servers
the numbers are unique, but not in the order of time, and a server that stops
leaves a gap. `NOCACHE` avoids both, but then each number is a transaction of its
own, and all that take one wait for the same key. In either case a number is not
given back when a transaction is rolled back.

### seq_1_to_100

`seq_FROM_to_TO` and `seq_FROM_to_TO_step_N` are tables with a column `seq`, for
test data, calendars and gaps in series:

```sql
INSERT INTO t SELECT seq, seq * 2 FROM seq_1_to_100000;
SELECT DATE('2027-01-01') + INTERVAL seq DAY FROM seq_0_to_364;
```

They exist only while the statement runs.

### Keys in the order of time

`UUID_v7()` begins with the time. Rows inserted together stay together, unlike
with `UUID()`, whose first part changes fastest. `UUID_v4()` is completely random.
Both can be the default: `id CHAR(36) PRIMARY KEY DEFAULT UUID_v7()`.

In FoundationDB keys that only grow go to one storage server at a time, whichever
way they are made. If inserts have to use all servers, random keys spread them.

## Limits for one statement

* `SET STATEMENT max_statement_time = 2 FOR SELECT ...` sets variables only while
  the statement after `FOR` runs.
* `max_statement_time` is a limit in seconds, with fractions, for any statement.
  `max_execution_time` of MySQL is only for `SELECT`. The error is MySQL's 3024.
* `KILL USER name`, `KILL QUERY USER name` end all connections, or what they run.

## Schema changes that can run again

* `CREATE OR REPLACE` for tables, also with `LIKE` and `SELECT`, and for databases, indexes,
  sequences, users, roles, procedures, functions, triggers and [events](operations.md#events). A table is replaced in one step:
  others see the old or the new one, never none. With `SELECT` the query can read the old table.
* `IF EXISTS` and `IF NOT EXISTS` in `ALTER TABLE` for columns, indexes, constraints and keys that
  are added, dropped, changed or renamed, and in `ALTER TABLE`, `RENAME TABLE`, `CREATE INDEX` and `DROP INDEX`. What was left
  out is in `SHOW WARNINGS`.
* `ALTER TABLE t CONVERT PARTITION p TO TABLE x` makes a partition a table of its own, and `CONVERT TABLE x TO PARTITION p VALUES ...` the other way round, in
  milliseconds. The second one reads the rows of `x` first, unless `WITHOUT VALIDATION` is there. `LIST` partitions can have one that is `DEFAULT`, for all
  other values. See [partitions](operations.md#partitions).
* `WAIT n` and `NOWAIT` are accepted after the table's name in schema changes.
  FunDB's do not wait for transactions that use the table.
* `PERSISTENT` means `STORED` for generated columns. `COMPRESSED` columns are [compressed](operations.md#compressed-columns),
  with zlib as in MariaDB, or with `COMPRESSED=lz4` or `COMPRESSED=zstd`. The table options
  `TRANSACTIONAL` and `PAGE_CHECKSUM` are accepted without effect.

## In queries

| Syntax | Meaning |
|---|---|
| `OFFSET 10 ROWS FETCH NEXT 5 ROWS ONLY` | `LIMIT 10, 5`, from the SQL standard; each part also alone |
| `GROUP_CONCAT(name ORDER BY name LIMIT 3)` | only the first values; `LIMIT 1, 3` and `OFFSET` too |
| `VALUES (1, 'a'), (2, 'b')` | MySQL needs `ROW(...)`. The columns are `column_0`, `column_1` as in MySQL; in `mariadb` mode they are named after the first row |
| `ON DUPLICATE KEY UPDATE a = VALUE(a)` | the same as `VALUES(a)` |
| `ANALYZE SELECT ...`, `ANALYZE FORMAT=JSON UPDATE ...` | runs the statement, **also one that changes rows**, and shows the plan with the real numbers of rows beside the expected ones. `EXPLAIN ANALYZE` from MySQL [changes nothing](operations.md#plans) |
| `CAST(x AS INT)`, `CAST(x AS VARCHAR(10))` | `SIGNED` and `CHAR(10)` |

## Functions

| Function | Result |
|---|---|
| `NVL(a, b)`, `NVL2(a, b, c)` | `IFNULL(a, b)`; `b` if `a` is not NULL, else `c` |
| `ADD_MONTHS(date, n)` | `date + INTERVAL n MONTH` |
| `TO_CHAR(date, 'YYYY-MM-DD HH24:MI')` | a date as text, with Oracle's words |
| `CHR(n)`, `LENGTHB(s)` | a character by number; the length in bytes |
| `NATURAL_SORT_KEY(s)` | `ORDER BY` it puts `a9` before `a10` |
| `CRC32C(s)` | the checksum with the Castagnoli polynomial |
| `JSON_EXISTS(doc, path)`, `JSON_QUERY(doc, path)` | whether there is something; the object or array there |
| `JSON_EQUALS(a, b)` | whether two documents say the same |
| `JSON_COMPACT(doc)`, `JSON_LOOSE(doc)`, `JSON_DETAILED(doc)` | written without spaces, with some, on several lines |
| `UUID_v4()`, `UUID_v7()` | see above |
| `GeomFromText`, `AsText`, `ST_Relate` and the other [spatial functions of MariaDB](spatial.md#what-the-mode-changes) | in the mode `mariadb` |
| `VEC_DISTANCE_EUCLIDEAN(a, b)`, `VEC_DISTANCE_COSINE(a, b)`, `VEC_FromText(s)`, `VEC_ToText(v)` | for [vector search](architecture.md#vector-search), as is `VECTOR INDEX (v) DISTANCE=cosine` in `CREATE TABLE` |

In the MySQL modes JSON is written the way MySQL does it: `JSON_DETAILED` gives the
same as `JSON_PRETTY`.

## HammerDB

HammerDB's driver for MariaDB finds out at build time what the server can do. On
FunDB it uses `UPDATE ... RETURNING` for the next order number and passes whole
orders as JSON, so that a new order is a few statements instead of dozens.
[Results](../bench/README.md#hammerdb).

## How this is tested

`test/testdata/mariadb/` has the statements and the answers that MariaDB 13.1
gave. FunDB must give the same. The newer `UPDATE ... RETURNING` is in
`test/testdata/fundb/`. In the code, the additions are in `internal/sql/returning.go`,
`sequence.go`, `mariadb.go`, `mariarewrite.go` and `mariafunc.go`.
