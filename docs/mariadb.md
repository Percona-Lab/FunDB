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
* `FOR r IN (SELECT ...) DO ... END FOR` and `FOR r IN a_cursor(arguments) DO` run for each row, which is `r.column`.
* `DECLARE price TYPE OF items.price` takes the type of a column or of another variable.
* `DECLARE r ROW(a INT, b TEXT)`, `ROW TYPE OF items` and `ROW TYPE OF a_cursor` are variables with fields. Whole rows can be
  assigned, compared, passed to programs and returned by functions, and filled with `SELECT ... INTO r` and `FETCH ... INTO r`.
* `DECLARE c CURSOR(p INT) FOR SELECT ...` has parameters: `OPEN c(5)`. A `SYS_REFCURSOR` gets its query when it is opened, and can be a parameter.
* Parameters can have a default, `PROCEDURE p(a INT, b INT DEFAULT 5)`, and those of functions can be `OUT` and `INOUT`.
* `CREATE PACKAGE` works without `sql_mode=ORACLE` too, see [below](#sql_modeoracle).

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
Both can be the default: `id UUID PRIMARY KEY DEFAULT UUID_v7()`.

In FoundationDB keys that only grow go to one storage server at a time, whichever
way they are made. If inserts have to use all servers, random keys spread them.

## Types for UUIDs and addresses

```sql
CREATE TABLE visits (
  id UUID PRIMARY KEY DEFAULT UUID_v7(),
  client INET6,                  -- also has IPv4 addresses, as ::ffff:10.1.2.3
  gateway INET4 DEFAULT '10.0.0.1',
  KEY (client));
INSERT INTO visits (client) VALUES ('2001:db8::1'), ('::ffff:10.1.2.3');
SELECT id, gateway FROM visits WHERE client BETWEEN '2001:db8::' AND '2001:db8::ffff';
```

* A `UUID` or `INET6` takes 16 bytes, an `INET4` 4. Clients get and send text; `x'...'` with the bytes works too.
* Text that is no UUID or address is error 1292. Addresses are sorted by their bytes.
* UUIDs are stored and sorted as in MariaDB: those of the versions 6 to 8 like their text, those of the versions 1 to 5 from the last part to the first.
  So the ones with a time in them, which one computer makes with `UUID_v7()` or `UUID()`, are in the order of time.
* `CAST(x AS UUID)`, `CAST(x AS INET6)` and `CAST(x AS INET4)` convert text and bytes. An `INET4` compared with an `INET6` becomes `::ffff:...`.
* Numbers and times do not go together with these types, nor do functions such as `ABS` or `YEAR`: errors 4078 and 4079 instead of a meaningless result.
  FunDB raises 4078 for an assignment when there is a value, MariaDB also for NULL and without any row.
* `UUID()` and `UUID_v7()` return this type in `mariadb` mode, text in the MySQL modes.
* `ALTER TABLE t MODIFY id UUID` converts `CHAR(36)` and `BINARY(16)`.
* Rows are found and written as fast as with those. But an index alone answers a query for `UUID` keys, while the rows must be read for `CHAR` and `BINARY` ones: that was [7 to 8 times](../bench/README.md#mariadbs-types-and-versioned-tables) as fast.
* A replica that is MySQL has [text instead](replication.md#what-arrives-on-mysql).

## Tables that remember

A system-versioned table keeps what its rows were before each change, and queries can ask for any moment:

```sql
CREATE TABLE prices (item INT PRIMARY KEY, price DECIMAL(10,2), views INT WITHOUT SYSTEM VERSIONING) WITH SYSTEM VERSIONING;
SELECT * FROM prices FOR SYSTEM_TIME AS OF '2026-12-01 12:00:00';
SELECT item, price, row_start, row_end FROM prices FOR SYSTEM_TIME ALL WHERE item = 7;
DELETE HISTORY FROM prices BEFORE SYSTEM_TIME NOW() - INTERVAL 1 YEAR;
```

* `AS OF`, `FROM ... TO`, `BETWEEN ... AND` and `ALL` stand after a table, view, derived table or common table expression. `ALTER TABLE t ADD SYSTEM VERSIONING` and `DROP SYSTEM VERSIONING` work while
  the table is in use. The columns for the two times can be named, as in `s TIMESTAMP(6) AS ROW START, e TIMESTAMP(6) AS ROW END, PERIOD FOR SYSTEM_TIME (s, e)`, or stay invisible as `row_start` and `row_end`.
* **Queries of the current rows do not meet the history.** It has a place and indexes of its own, so their speed does not depend on how long the history is. Each current row is a bit longer, as it has its start: reading single rows was as fast as in a plain table, reading 100 [8% slower](../bench/README.md#mariadbs-types-and-versioned-tables). Queries of the past use the indexes as well.
* Changes cost more: an update or delete also writes the old row and its index entries, and an insert looks whether there was a row with its key. A change of nothing but columns `WITHOUT SYSTEM VERSIONING` does not.
* `UPDATE`, `DELETE`, `REPLACE`, `ON DUPLICATE KEY UPDATE`, triggers and the cascades of foreign keys write history. `TRUNCATE` is error 4137, `DELETE HISTORY` needs the privilege of this name.
* Changes of the definition are error 4119 until `SET system_versioning_alter_history = KEEP`. The past rows are then changed like the others.
* `system_versioning_asof` sets a moment for all queries of a session, `system_versioning_insert_history` allows to insert rows with their times, as `mariadb-dump --dump-history` needs it.

The time of a change is that at which its statement began, by the clock of the FunDB server, or by `SET timestamp`. Clocks of servers differ. If the version before began later than that, the new one begins
just after it. So versions of a row never overlap and never have negative spans, whichever servers write it.

Differences from MariaDB:

* A version that lasted no time, because a transaction or a fixed `timestamp` changed the row twice in the same microsecond, is not kept. MariaDB keeps it, but shows it only with `ALL`.
* Times are those of statements. Tables with the ids of transactions (`BIGINT UNSIGNED AS ROW START`) are error 1235, `AS OF TRANSACTION` is 4111. `PARTITION BY SYSTEM_TIME` is not part of this.
* `MATCH ... AGAINST` works on current rows only, else it is error 1235. Expressions of the definition, such as those of checks and generated columns, cannot use the two times.
* `AS OF '2026-12-01'` in a view works. In MariaDB, the view cannot be read (error 1525).

## Periods

Two columns with a date or time can form a period, for example of a contract. Statements then change a part of it, and keys see to it that there are no overlaps:

```sql
CREATE TABLE rates (room INT, price INT, from_day DATE, to_day DATE,
  PERIOD FOR valid (from_day, to_day), PRIMARY KEY (room, valid WITHOUT OVERLAPS));
INSERT INTO rates VALUES (1, 100, '2027-01-01', '2028-01-01');
UPDATE rates FOR PORTION OF valid FROM '2027-07-01' TO '2027-08-01' SET price = 150;  -- 3 rows now
DELETE FROM rates FOR PORTION OF valid FROM '2027-12-24' TO '2027-12-27';
```

* The first day belongs to the period, the last one does not. A row whose period ends before it starts is refused.
* What is left of a row is inserted, with triggers and a new `AUTO_INCREMENT` value, as in MariaDB.
* A row that would overlap another one with the same key is error 1062, also if two servers insert at the same time.
* `information_schema.PERIODS` and `KEY_PERIOD_USAGE` exist in `mariadb` mode.
* `REPLACE` and `ON DUPLICATE KEY UPDATE` do not go together with `WITHOUT OVERLAPS` (error 1235).

## sql_mode=ORACLE

With `SET sql_mode = ORACLE` in the mode `mariadb`, FunDB understands the part of PL/SQL that MariaDB does. The mode belongs to a program: it keeps the one with which it was created.

```sql
CREATE PACKAGE shop AS
  PROCEDURE sell(p_item items.id%TYPE, p_count NUMBER);
  FUNCTION sold RETURN NUMBER;
END;
/
CREATE PACKAGE BODY shop AS
  total NUMBER := 0;                              -- lives as long as the session
  PROCEDURE sell(p_item items.id%TYPE, p_count NUMBER) AS
    r items%ROWTYPE;
    too_few EXCEPTION;
  BEGIN
    SELECT * INTO r FROM items WHERE id = p_item;
    IF r.stock < p_count THEN RAISE too_few; END IF;
    UPDATE items SET stock = stock - p_count WHERE id = p_item;
    total := total + SQL%ROWCOUNT;
  EXCEPTION
    WHEN NO_DATA_FOUND THEN INSERT INTO unknown VALUES (p_item);
    WHEN too_few THEN INSERT INTO orders VALUES (p_item, p_count);
  END;
  FUNCTION sold RETURN NUMBER AS BEGIN RETURN total; END;
END;
/
```

| | |
|---|---|
| Programs | anonymous blocks, procedures, functions, triggers with `:NEW` and `:OLD`, packages with private routines, variables, cursors, types and an initialization; `END name` |
| Variables | `:=`, `%TYPE`, `%ROWTYPE`, `TYPE ... IS RECORD`, `TYPE ... IS TABLE OF ... INDEX BY` with `COUNT`, `FIRST`, `LAST`, `NEXT`, `PRIOR`, `EXISTS`, `DELETE` |
| Control | `ELSIF`, `LOOP`, `FOR ... IN [REVERSE] 1..n LOOP`, `FOR r IN (query)` or cursor, `EXIT WHEN`, `CONTINUE WHEN`, `GOTO`, `<<labels>>`, `NULL;` |
| Errors | `EXCEPTION WHEN ... THEN`, `OTHERS`, own exceptions, `RAISE`, `SQLCODE`, `SQLERRM` |
| Cursors | with parameters, `REF CURSOR`, `SYS_REFCURSOR`, `OPEN c FOR`, `%FOUND`, `%NOTFOUND`, `%ISOPEN`, `%ROWCOUNT` |
| Dynamic SQL | `EXECUTE IMMEDIATE ... USING [OUT] x`, `:name` as a placeholder |
| Types | `VARCHAR2`, `NUMBER`, `RAW`, `CLOB`; `DATE` has a time |
| Queries | `||` that ignores NULL, `ROWNUM`, `a.x = b.x(+)`, `MINUS`, `s.NEXTVAL`, `s.CURRVAL`, `SELECT UNIQUE`, subqueries in `FROM` without a name |
| Functions | `DECODE`, `TRUNC`, `TO_DATE`, `TO_NUMBER`, `MONTHS_BETWEEN`, `SYS_GUID`, `SUBSTR`, `TRIM`, `LPAD`, `REPLACE` and others that return NULL instead of an empty text |

`EMPTY_STRING_IS_NULL` and `SIMULTANEOUS_ASSIGNMENT`, which `ORACLE` includes, are `sql_mode`s of their own. `oracle_schema.substr(...)` and `mariadb_schema.substr(...)` choose a function in any mode.

The variables of a package are those of one session. When another session, on whichever server, replaces the package, they begin anew. If a statement that calls a function of the package has to run again
because of a conflict, the variables are put back first.

Differences from MariaDB:

* Not there, with the error 1235 or 1064: records as fields of records (MariaDB has none either), an array element as `OUT` argument of a function, `FETCH GROUP NEXT ROW`,
  the third argument of `TO_DATE` and `DEFAULT ... ON CONVERSION ERROR`, `DECODE(text, password)`, `mysql.proc`, `SHOW PROCEDURE CODE`.
* The modes `POSTGRESQL`, `MSSQL`, `MAXDB`, `DB2` and `MYSQL40` are error 1231.
* Some errors have another number: 1241 instead of 4078 where a row or an array stands for a single value, 1054 instead of 1109 or 4081 for `package.variable` outside of the package, which is not visible there either.
* FunDB accepts some programs that MariaDB refuses, such as a package body that names a type of its own specification without the package.
* MySQL does not know these programs. If a MySQL server replicates from FunDB, create them with `SET sql_log_bin = 0`; what they change arrives as rows.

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
| `JSON_NORMALIZE(doc)`, `JSON_ARRAY_INTERSECT(a, b)`, `JSON_OBJECT_TO_ARRAY(doc)`, `JSON_OBJECT_FILTER_KEYS(doc, keys)`, `JSON_KEY_VALUE(doc, path)` | a form to compare; what is in both arrays; the keys and values as arrays; only these keys; keys and values as objects. In the mode `mariadb` |
| `doc IS JSON`, `IS NOT JSON OBJECT`, `IS JSON WITH UNIQUE KEYS` | whether a text is a document of that kind |
| `UUID_v4()`, `UUID_v7()` | see above |
| `GeomFromText`, `AsText`, `ST_Relate` and the other [spatial functions of MariaDB](spatial.md#what-the-mode-changes) | in the mode `mariadb` |
| `VEC_DISTANCE_EUCLIDEAN(a, b)`, `VEC_DISTANCE_COSINE(a, b)`, `VEC_FromText(s)`, `VEC_ToText(v)` | for [vector search](architecture.md#vector-search), as is `VECTOR INDEX (v) DISTANCE=cosine` in `CREATE TABLE` |

In the MySQL modes JSON is written the way MySQL does it: `JSON_DETAILED` gives the
same as `JSON_PRETTY`. [What else depends on the mode](compatibility.md#json).

## HammerDB

HammerDB's driver for MariaDB finds out at build time what the server can do. On
FunDB it uses `UPDATE ... RETURNING` for the next order number and passes whole
orders as JSON, so that a new order is a few statements instead of dozens.
[Results](../bench/README.md#hammerdb).

## How this is tested

`test/testdata/mariadb/` has the statements and the answers that MariaDB 13.1
gave. FunDB must give the same. `test/testdata/mariadb-mode/` is for that mode only. The newer `UPDATE ... RETURNING` is in
`test/testdata/fundb/`. In the code, the additions are in `internal/sql/returning.go`,
`sequence.go`, `mariadb.go`, `mariarewrite.go`, `mariafunc.go`, `address.go`, `versioning.go`, `periods.go`, `portion.go`, `oracle.go`, `orafunc.go`, `plsql.go`, `package.go` and `assoc.go`.

`test/versioning_test.go` has what one session cannot show: servers whose clocks differ by hours change the same rows, sessions insert periods that overlap, tables are altered while others write, branches
have a history of their own, and FunDB replicates from MariaDB and to MySQL. After each, every index is compared with the rows, those of the past too.
`test/oracle_test.go` does the same for packages: other servers, conflicts, privileges, branches and replicas.
