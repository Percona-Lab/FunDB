---
name: fundb-migration
description: Move a database or an application from MySQL, Percona Server or MariaDB to FunDB, or back. Use it to judge whether an application fits FunDB, to load a dump, to set up replication in either direction, to compare data and to switch over with little downtime.
license: Apache-2.0
---

# Moving to FunDB and back

FunDB is an early version and not for production. Say so, and keep the old database until the person decides otherwise.

## 1. Does it fit?

Run this on the **source** and look into the application's code.

```sql
-- SPATIAL indexes work, in MySQL's modes for searches only if the column has an SRID; FULLTEXT works, but not with parsers other than ngram or with own stopwords
SELECT TABLE_SCHEMA, TABLE_NAME, INDEX_NAME, INDEX_TYPE FROM information_schema.STATISTICS WHERE INDEX_TYPE IN ('FULLTEXT', 'SPATIAL') AND TABLE_SCHEMA NOT IN ('mysql', 'sys');
-- partitions work as in MySQL, except with FULLTEXT or VECTOR indexes, and for SYSTEM_TIME and INTERVAL ... AUTO of MariaDB
SELECT DISTINCT TABLE_SCHEMA, TABLE_NAME FROM information_schema.PARTITIONS WHERE PARTITION_NAME IS NOT NULL;
-- events work, but replication creates them disabled: ALTER EVENT ... ENABLE when you switch over. mysqldump needs --events
SELECT EVENT_SCHEMA, EVENT_NAME, STATUS FROM information_schema.EVENTS;
-- without a primary key
SELECT t.TABLE_SCHEMA, t.TABLE_NAME FROM information_schema.TABLES t LEFT JOIN information_schema.STATISTICS s
  ON s.TABLE_SCHEMA = t.TABLE_SCHEMA AND s.TABLE_NAME = t.TABLE_NAME AND s.INDEX_NAME = 'PRIMARY'
  WHERE t.TABLE_TYPE = 'BASE TABLE' AND s.INDEX_NAME IS NULL AND t.TABLE_SCHEMA NOT IN ('mysql', 'sys', 'performance_schema', 'information_schema');
-- other character sets become utf8mb4
SELECT TABLE_SCHEMA, CHARACTER_SET_NAME, COUNT(*) FROM information_schema.COLUMNS WHERE CHARACTER_SET_NAME IS NOT NULL GROUP BY 1, 2;
```

| In the application | In FunDB |
|---|---|
| transactions and queries longer than 5 seconds | have to be split, or `SET GLOBAL fundb_long_transactions = ON`, which makes writes more expensive |
| transactions that change more than 10 MB | have to be split, or `SET GLOBAL fundb_large_transactions = ON`, which needs `fundb_long_transactions`, and memory of 3 to 4 times the changes |
| no code that repeats after a deadlock | has to be written, see the skill `fundb-development` |
| `LOAD DATA` of more than some MB | nothing to do for empty tables; for others add `COMMIT EVERY AUTO`, or `SET GLOBAL fundb_load_commit = 'AUTO'` |
| a driver that counts found instead of changed rows (`CLIENT_FOUND_ROWS`, as Connector/J and SQLAlchemy do) | the same |
| Percona Server's `COLUMN_FORMAT COMPRESSED` and compression dictionaries | the same, also with `USING LZ4` and `USING ZSTD` |
| limits per hour of accounts | not there; `MAX_USER_CONNECTIONS` is, and quotas: `ALTER USER name REQUEST_UNITS n` |
| XA transactions | the same; `XA PREPARE` can fail with 1613 or 1614, then the whole transaction has to be repeated |
| routines in JavaScript (Percona Server's `LANGUAGE JS`, MySQL Enterprise's `LANGUAGE JAVASCRIPT`) | the same; the definer needs `CREATE_JS_ROUTINE`. SQL works in procedures, not in functions. Libraries in WebAssembly do not work |
| `HANDLER` | another way |
| Oracle mode of MariaDB | works in the mode `mariadb`, with packages; see `docs/mariadb.md` for the few differences |
| one row that all requests change | redesign, or `fundb_lock_mode` `PESSIMISTIC` |

Report what does not fit before you move anything.

## 2. Choose the mode first

`SET GLOBAL fundb_compatibility = 'mysql8.0'` (or `mysql9.7`, `mariadb`) **before** tables are created, according to the source. Some properties are fixed with the table.

## 3. Load

**From the running server, the best way for anything large:** a replication channel with `FUNDB_COPY_DATA = 1` reads the tables in parallel without locking them, applies what has changed meanwhile, and then replicates. Do step 4 with it right away.
The source needs `log_bin`, `binlog_format=ROW`, `binlog_row_image=FULL`, a log that is kept for as long as the copy takes, and an account with
`REPLICATION SLAVE, REPLICATION CLIENT, SELECT, SHOW VIEW, TRIGGER, EVENT, LOCK TABLES` and in MySQL `SHOW_ROUTINE`. In FunDB the tables must not exist and `fundb_binlog` has to be `OFF`.
Ask before you copy from a server in production: it adapts to the load there, but it reads everything. `FUNDB_COPY_THREADS = n` limits the connections.

**From a dump**, if FunDB cannot reach the source, or for small databases:

```bash
mysqldump -h SOURCE --single-transaction --source-data --routines --events --databases shop > shop.sql
mysql -h FUNDB < shop.sql
```

Keep mysqldump's default options, as FunDB fills empty tables much faster with them. `--source-data` needs the binary log on the source; leave it out if you do not replicate.
For large databases dump tables separately and load several at once. **From files:** `LOAD DATA` without `LOCAL` into empty tables is as fast.

No way copies accounts: `CREATE USER ... IDENTIFIED WITH ... AS '<hash>'` keeps passwords.

## 4. Follow the source

The source needs `binlog_format=ROW`, better also `gtid_mode=ON`. All FunDB servers need the same `-secret-file`. In FunDB:

```sql
CHANGE REPLICATION SOURCE TO SOURCE_HOST='mysql', SOURCE_USER='repl', SOURCE_PASSWORD='...', SOURCE_AUTO_POSITION=1, SOURCE_SSL=1, FUNDB_COPY_DATA=1;  -- leave out the last one if the data came from a dump
CHANGE REPLICATION FILTER REPLICATE_DO_DB=(shop);
START REPLICA;
SHOW REPLICA STATUS;   -- both threads Yes, Last_*_Error empty, Seconds_Behind_Source small
```

While data is copied, `Replica_IO_State` tells how far it is ("Copying tables: 12 of 40 done"). Do not use the tables before it says something else. Views, triggers and routines that were left out are in the server's log.

From MariaDB: `MASTER_USE_GTID=slave_pos`, or file and position. Do not write to the replicated tables in FunDB meanwhile.

## 5. Compare

Stop writing for a moment or compare ranges that no longer change. `COUNT(*)` for each table, and for ranges of the primary key on both sides the same checksum:

```sql
SELECT COUNT(*), SUM(CRC32(CONCAT_WS('#', id, name, price, updated_at))) FROM items WHERE id BETWEEN 1 AND 100000;
```

`CONCAT_WS` leaves out `NULL`; add `ISNULL(column)` for columns that can have it. Then run the application's tests and its slowest queries against FunDB, with `EXPLAIN` for those over large tables.

## 6. Switch over

Agree on the time with the people concerned, and get their explicit go before you stop writes.

1. A way back: `SET GLOBAL fundb_binlog = COPY` in FunDB, and an **empty** MySQL 8.4 or later with GTIDs as its replica.
2. `SET GLOBAL super_read_only = ON` on the source, then `SELECT @@gtid_executed`.
3. In FunDB `SELECT WAIT_FOR_EXECUTED_GTID_SET('<that>', 60)` until it returns 0, compare once more, then `STOP REPLICA; RESET REPLICA ALL`.
4. Point the application to FunDB. Watch errors, `health_check` or `information_schema.FUNDB_STATEMENTS`.

Back again: stop writing to FunDB, wait until the MySQL replica has everything, make it writable, point the application there.

Details and what to do when replication stops: [replication](https://github.com/Percona-Lab/FunDB/blob/main/docs/replication.md),
[operations](https://github.com/Percona-Lab/FunDB/blob/main/docs/operations.md#when-something-fails), [compatibility](https://github.com/Percona-Lab/FunDB/blob/main/docs/compatibility.md).
