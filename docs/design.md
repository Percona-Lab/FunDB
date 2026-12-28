# FunDB design

FunDB is a SQL layer: a stateless server that speaks the MySQL protocol and
turns each statement into operations of one FoundationDB transaction.
FoundationDB does storage, replication, sharding, recovery and concurrency
control. It is a pinned git submodule, built from source and not modified.

```
MySQL client ── MySQL protocol ──> fundb (any number) ── libfdb_c ──> FoundationDB cluster
```

| Part | Where |
|---|---|
| Protocol, logins | `internal/server`, on [go-mysql](https://github.com/go-mysql-org/go-mysql) |
| Parser | [TiDB's MySQL parser](https://github.com/pingcap/tidb/tree/master/pkg/parser) |
| Planning, execution, sessions | `internal/sql` |
| Keys, rows, catalog, DDL, id allocation | `internal/store` |
| FoundationDB access | the Go binding from the submodule |

Go was chosen because FoundationDB ships a binding for it and because a
complete MySQL grammar exists for it under a compatible license.

## Keys

Keys use FoundationDB's tuple encoding, under one prefix per `-keyspace`.

| Key | Value |
|---|---|
| `(ks, "m", "s", schema)` | marks a database |
| `(ks, "m", "t", schema, table)` | table definition, JSON |
| `(ks, "a", table id)` | next AUTO_INCREMENT value |
| `(ks, "r", table id, pk...)` | row: all other columns, each with its column id |
| `(ks, "i", table id, index id, columns..., pk...)` | index entry, empty |
| `(ks, "i", table id, index id, columns...)` | entry of a unique index: the primary key |

A point select is one key read. A range on the primary key is one range read.
Key columns are limited to integers for now: MySQL compares text by collation,
which needs collation weights in keys.

## Sorting and text

FunDB sorts and removes duplicates in memory, on the rows the `WHERE` clause
selects. `ORDER BY` on the primary key needs no sort. Text supports one
character set and collation, utf8mb4 with `utf8mb4_0900_ai_ci`, using the
weight tables from [Vitess](https://github.com/vitessio/vitess), which are
MySQL's own. `test/mysql_test.go` compares results with a MySQL server.

## Transactions

* An autocommit statement runs in its own transaction and is retried on
  conflict. An explicit transaction is one FoundationDB transaction.
* **REPEATABLE READ** (default) reads from the snapshot at the transaction's
  start. Rows that are changed, or read `FOR UPDATE`, are checked at commit.
  **SERIALIZABLE** checks every read. Lower levels are rejected.
* Nothing waits for row locks. When two transactions change the same row, the
  second to commit gets error 1213, which applications already handle as a
  deadlock. `FOR UPDATE` does not block others; it makes the commit fail if the
  row changed.
* A statement's writes are collected first and applied only if all of it
  succeeds, so a failed statement leaves its transaction usable, as in MySQL.
* If contact is lost during a commit, FoundationDB cannot say whether it took
  effect. FunDB returns error 1180 rather than risk applying a statement twice.

FoundationDB's limits apply: 5 seconds and 10 MB per transaction, 100 kB per row.

## Catalog and DDL

Each server caches the catalog. Every transaction reads FoundationDB's
metadata version, which arrives with the read version at no extra cost, and
reloads the catalog if it changed. DDL changes that key, so a transaction that
writes under an old definition cannot commit. The key is shared by the whole
cluster: any DDL aborts all write transactions in flight, and autocommit
statements then retry on their own.

`CREATE INDEX` does not block writes. Writers maintain the new index from the
first step, existing rows are indexed in small transactions that shrink when
they conflict with writers, and then the index becomes public. If the server
dies in between, `SHOW CREATE TABLE` shows the index as being built; drop it
and create it again.

## AUTO_INCREMENT

Each server reserves ids in blocks of 1,000. With one server ids are
consecutive, which sysbench relies on. With several servers, or after a
restart, there are gaps, and ids do not follow insertion order across servers.

## Performance notes

* The client library has one network thread per loaded copy, and it is the
  first bottleneck. `-fdb-client-threads` loads several copies.
* Go's garbage collector releases FoundationDB handles in bursts that stall the
  network thread, so FunDB collects less often than Go's default (`GOGC=400`).
* The likely next step is a small C shim for the hot path, which would release
  handles at once and make fewer calls between Go and C.
