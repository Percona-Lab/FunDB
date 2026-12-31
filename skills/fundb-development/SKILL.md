---
name: fundb-development
description: Write and review application code, SQL and table definitions for FunDB, the MySQL-compatible database on FoundationDB. Use it when a project connects to FunDB, or when tables, indexes, transactions, retries, bulk loading, counters, pagination or an ORM are to be designed for it.
license: Apache-2.0
---

# Developing for FunDB

FunDB speaks MySQL's protocol. Use the ordinary MySQL (or MariaDB) driver and ORM of the language; there is no special client. It is an early version, not for production.
What is different comes from FoundationDB below it. Get these six things right:

1. **A transaction may last 5 seconds** from its first read, and change **10 MB**. So may a single query. Never wait for a user, a message queue or another service inside a transaction. If `SELECT @@fundb_long_transactions` is 1, the 5 seconds do not apply; if `SELECT @@fundb_large_transactions` is 1, the 10 MB do not either. Still keep what changes data short.
2. **Repeat transactions after error 1213** (also reported at `COMMIT`), and after 1020, which FunDB reports in MariaDB mode if a row was changed since the transaction began to read. It is part of normal work, more often than in InnoDB.
3. **Give every table a `PRIMARY KEY`**, and spread inserts over it.
4. **Every query over a large table needs an index.** There is no buffer pool in the server that makes scans cheap; hints like `FORCE INDEX` have no effect.
5. **Do not update one row from everywhere.** Such rows make transactions wait for or fail with each other.
6. **Large changes go in portions** by ranges of the primary key.

If there is an MCP server for FunDB (tools `query`, `describe_table`, `explain`, `documentation`), look at the real tables before you write SQL and `explain` each new query.

## Repeat after a conflict

Wrap the **whole** transaction, with its reads, in a function that can run again. It must have no effects outside the database.

```python
import random, time
import pymysql

def in_transaction(conn, work, attempts=8):
    for attempt in range(attempts):
        try:
            conn.begin()
            with conn.cursor() as cur:
                result = work(cur)
            conn.commit()
            return result
        except pymysql.err.OperationalError as e:
            try:
                conn.rollback()
            except pymysql.err.MySQLError:
                pass
            if e.args[0] not in (1213, 1020) or attempt == attempts - 1:
                raise
            time.sleep(random.uniform(0, 0.01 * 2 ** attempt))   # with chance, so that two do not meet again
```

| Error | What the code should do |
|---|---|
| 1213, conflict or deadlock | repeat the whole transaction. "exceeded FoundationDB's 5 second limit" in the text: it was too long; repeating rarely helps |
| 1412, table definition has changed | a table was altered since the transaction began: repeat the whole transaction |
| 1205, lock wait timeout | only the statement failed; roll back and repeat, or report it |
| 1180, "Lost contact during COMMIT" | **it may have been applied.** Look first, or make the transaction safe to repeat: a unique key with an id that the client has chosen |
| broken connection | connect again; the open transaction is gone. The same doubt as with 1180 if it broke during `COMMIT` |
| 1197 | more than 10 MB, or, with large transactions, more than memory allows; use portions |
| 3170, 1041 | the server's memory is used up: fewer rows at once, an index that gives the order; repeat later |
| 1226 | the account has too many connections: a smaller pool |
| 1235 | FunDB lacks this |

A single statement with autocommit repeats itself, so `UPDATE t SET n = n + 1 WHERE id = 5` alone needs no such code.

## Tables

* Rows are stored in the order of the primary key and split into ranges that spread over machines. With `AUTO_INCREMENT`, all new rows go to the end, that is to one place. That is fine up to some thousand
  inserts per second. For more, begin the key with something that varies: `PRIMARY KEY (customer_id, order_id)`, or a random UUID in a column of the type `UUID`.
* Rows that are read together belong together: with `PRIMARY KEY (customer_id, order_id)` the orders of a customer are one range, which needs one request.
* Each secondary index is another write per row and contains the primary key. A query that needs only columns of the index and the key does not read the row.
* Long texts and documents: `doc JSON COLUMN_FORMAT COMPRESSED USING LZ4` (fast), `USING ZSTD` (small, for some kB and more) or without `USING` (zlib). Such a column cannot be in an index, except in an expression. For short values add `WITH COMPRESSION_DICTIONARY name`, made with `CREATE COMPRESSION_DICTIONARY name ('typical text')`.
* `AUTO_INCREMENT` numbers are unique, but have gaps and are not in the order of commits when there are several servers.
* `utf8mb4` is the only character set. The default collation ignores case and accents; use `utf8mb4_0900_bin` or `VARBINARY` for tokens and hashes.
* `CREATE INDEX` and `ALTER TABLE` do not block reading and writing. Each definition change makes open transactions that write to the table fail once with 1213.

**Counters and totals.** Instead of `UPDATE totals SET n = n + 1 WHERE id = 1` in each transaction, insert a row per event and add them up, or use several rows and choose one by chance:

```sql
INSERT INTO hits (page, slot, n) VALUES (7, FLOOR(RAND() * 16), 1) ON DUPLICATE KEY UPDATE n = n + 1;  -- PRIMARY KEY (page, slot)
SELECT SUM(n) FROM hits WHERE page = 7;
```

If one busy row is unavoidable, change it **last** in the transaction.

**A queue:** `SELECT id FROM jobs WHERE state = 'new' ORDER BY id LIMIT 10 FOR UPDATE SKIP LOCKED`, then change the state and commit at once. Do the work outside the transaction.

## Queries

* Pages: `WHERE id > ? ORDER BY id LIMIT 50` with the last id seen. `LIMIT 50 OFFSET 100000` reads all it skips.
* Many rows at once: `INSERT` with 100 to 1,000 rows, below 1 MB. `IN (...)` with many keys is read in parallel and better than one query per key.
* Files: `LOAD DATA LOCAL INFILE ... COMMIT EVERY AUTO`. Without `COMMIT EVERY` it is one transaction with the limits of one.
* Exports: `SELECT ... INTO OUTFILE 'file'`, or `INTO OUTFILE S3 's3://server/file'` with a server of `CREATE SERVER ... FOREIGN DATA WRAPPER s3`; `FORMAT TEXT|CSV|PARQUET|DUCKDB`, `COMPRESSION GZIP|ZSTD`. Never put keys into statements or code.
* Several statements that depend on each other cost a round trip each: join, or use `IN`.
* Batch jobs: an account of their own with a quota (`ALTER USER batch REQUEST_UNITS n`) leaves the rest to others. Statements then wait, so timeouts of the client have to allow for that, and short transactions matter even more.
* Large results: read them row by row (an unbuffered or streaming cursor) if they do not fit into the client's memory. The server sends them as they come.
* Large `DELETE` and `UPDATE`: `WHERE id BETWEEN ? AND ?`, one range after another, each with its own commit.
* `INSERT`, `UPDATE` and `DELETE` can have `RETURNING`, also in the MySQL modes. Sequences (`CREATE SEQUENCE s; SELECT NEXTVAL(s)`), `CREATE OR REPLACE TABLE` and `IF EXISTS` nearly everywhere work too.
  They tie the code to FunDB and MariaDB.
* Reports over much data have 5 seconds. FunDB uses all cores for them. What takes longer needs a table with totals, `fundb_long_transactions = ON` (global, makes every write more expensive), or another system fed by replication.

There are joins, subqueries, CTEs with recursion, window functions, JSON with `JSON_TABLE`, triggers, views, stored procedures, foreign keys and `CHECK`.
`FULLTEXT` indexes and `MATCH (a, b) AGAINST ('+word -other "a phrase"' IN BOOLEAN MODE)` work as in InnoDB, with `WITH PARSER ngram` for Chinese and Japanese. For the best first, `ORDER BY MATCH ... DESC LIMIT 20`. Each word of a row is an index entry, so long texts make writes larger.
**Vectors:** `v VECTOR(768) NOT NULL, VECTOR INDEX (v) DISTANCE=cosine` and `SELECT ... ORDER BY DISTANCE(v, TO_VECTOR('[...]'), 'COSINE') LIMIT 10`. The index is used only for ascending order with a `LIMIT` and its own metric
(`EUCLIDEAN` is the default of an index); check that `EXPLAIN` says "Vector index search". Results are approximate: `SET fundb_vector_recall = 0.99` finds more, 1 finds all. Send vectors as binary (4-byte floats, little endian) rather than as text.
**Places:** `p POINT NOT NULL SRID 4326, SPATIAL INDEX (p)`. The index serves `ST_Contains`, `ST_Within`, `ST_Intersects`, `MBRContains` and the like, `ST_Distance_Sphere(p, @here) < 5000`, joins, and `ORDER BY ST_Distance_Sphere(p, @here) LIMIT 10`.
In the MySQL modes the column needs the `SRID` attribute for that, and the text of SRID 4326 is `POINT(latitude longitude)`; in `mariadb` mode it is `POINT(x y)`, all calculations are on a plane, and the attribute is `REF_SYSTEM_ID`. `ST_Distance_Sphere` returns metres.
**Events** work as in MySQL: `CREATE EVENT purge ON SCHEDULE EVERY 1 HOUR DO DELETE FROM log WHERE at < NOW() - INTERVAL 7 DAY LIMIT 10000`. With several servers each execution happens on one of them. The limits of 5 seconds and 10 MB apply to each transaction of the body, so work through large tables in a loop.
**Partitions** work as in MySQL (`RANGE`, `LIST`, `HASH`, `KEY`, subpartitions, `EXCHANGE PARTITION`). They are not needed for scale: use them where old data is dropped or emptied as a whole, which takes milliseconds, or where queries always name a period.
**XA:** all statements of MySQL work. `XA PREPARE` can fail with 1613 or 1614 like a commit with 1213: repeat the whole transaction. Use a small `innodb_lock_wait_timeout`, because nobody sees deadlocks between databases, and make sure that something finishes what `XA RECOVER` lists.
**JavaScript:** `CREATE FUNCTION f(a INT) RETURNS INT DETERMINISTIC LANGUAGE JS AS $$ return a + 1 $$` (`LANGUAGE JAVASCRIPT` for MySQL's conversions). Good for texts and JSON, faster than a function in SQL; slow for long loops. Say `DETERMINISTIC` if it is, or it uses one core.
Procedures have `session.runSql(text, [values])`. Values belong into the list, never into the text.
There is **no** `HANDLER`. Unknown statements give an error, never a wrong result.

`SELECT @@fundb_compatibility` tells which database the instance follows: `mysql9.7` (default), `mysql8.0` or `mariadb`. That decides `sql_mode`, collation and details of types.

## Review checklist

- [ ] every transaction can run again, and does after 1213, with an upper limit and a pause
- [ ] nothing slow happens between `BEGIN` and `COMMIT`; autocommit is on for single reads
- [ ] every `WHERE` and `JOIN` on a large table has an index: `EXPLAIN` shows no "Table scan" there
- [ ] no row that every request changes; if there is one, it comes last
- [ ] primary keys exist, and busy tables do not insert only at the end
- [ ] batches: below 1 MB per statement, below 10 MB and 5 seconds per transaction
- [ ] values are parameters, not text put together
- [ ] tests run against FunDB, with two clients at once for what may conflict

More: [compatibility](https://github.com/Percona-Lab/FunDB/blob/main/docs/compatibility.md), [additions from MariaDB](https://github.com/Percona-Lab/FunDB/blob/main/docs/mariadb.md),
[limits and why](https://github.com/Percona-Lab/FunDB/blob/main/docs/architecture.md#limits-and-where-they-come-from).
