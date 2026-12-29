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
| `(ks, "m", "t", schema, table)` | definition of a table with its triggers, or of a view, JSON |
| `(ks, "m", "p", schema, routine)` | stored procedure or function, JSON |
| `(ks, "a", table id)` | next AUTO_INCREMENT value |
| `(ks, "l", name)` | holder of a `GET_LOCK()` lock and when its lease ends |
| `(ks, "r", table id, pk...)` | row: all other columns, each with its column id |
| `(ks, "b", table id, pk..., n)` | n-th part of a row above 90 kB |
| `(ks, "i", table id, index id, columns..., pk...)` | index entry, empty |
| `(ks, "i", table id, index id, columns...)` | entry of a unique index: the primary key |

A point select is one key read. A range on the primary key is one range read.
Text appears in keys as its collation weights, so that equal text has equal keys
and keys sort as MySQL sorts; the row keeps the text itself. `DECIMAL` keys hold
up to 18 digits. A table without a primary key gets a hidden numeric one, or a real
invisible one if `sql_generate_invisible_primary_key` is on. An index on an
expression is an index on a hidden generated column. A definition, such as the text
of a procedure, must fit into one value of 100 kB.

A FoundationDB value holds 100 kB. A longer row is stored in parts, and its row
key then holds only the length. An index on a column prefix, such as `name(10)`,
holds the first 10 collation weights rather than characters, so that texts that
are equal still share an entry; the condition is checked again on the row.

## Queries

Expressions are type-checked and compiled to Go closures. A `SELECT` becomes a
query block: its tables in the order they are read, a primary key or index range
for each, and every condition attached to the first point where it can be checked.

* **Statistics** are a random sample of each table's rows, which a server reads in
  a few milliseconds when it first needs it and again when the table has changed.
  The planner evaluates the conditions of the query on the sampled rows,
  so conditions that depend on each other, `LIKE` and expressions are estimated as well as
  simple ones. Row counts come from FoundationDB. Nobody has to run `ANALYZE`.
* **The join order** is found by dynamic programming over sets of tables, keeping the
  best 128 plans of each size. Costs are microseconds, measured on
  FoundationDB: what counts there is how many requests wait for one another and how many
  single rows are fetched, not pages. Conditions that follow from others
  (`a = b AND b = c`) are added first. `STRAIGHT_JOIN` fixes the order.
* **Costs are times on all cores.** Large scans get about 8 times faster with 16 cores,
  single lookups only about twice, because they keep FoundationDB's client busy. So
  large joins scan and hash where a single core would have used an index.
* **Results of subqueries are remembered** for the outer values they were computed for,
  as PostgreSQL's Memoize does for joins, unless values hardly ever repeat.
* **Joins** look rows up through an index, with the reads for 128 rows in flight
  at once, or read a table once and join it by hash.
* **`IN` and `EXISTS` can be joins.** The planner may compute the different values
  that the subquery finds and join them like a table, at any place in the order. A
  `DELETE ... WHERE id IN (SELECT ...)` then reads and locks only the rows it needs.
  The other ways, a hash table or a subquery per row, stay in use where they cost less.
* **Plans change while they run.** If a join has looked up so many rows that reading the
  whole table would have cost no more, it reads the table and goes on with a
  hash join. So a wrong estimate costs at most about twice the time. A subquery
  that refers to the outer query changes in the same way from running per row
  to computing the result for all values at once.
* **All cores work on one query** if it costs more than a few milliseconds. The first
  table is cut into pieces of about the same size at keys that FoundationDB names, and
  many are read at once, so all storage servers work at the same time. Workers read the same version of the data,
  join, filter and aggregate their piece, and share hash tables. The results are put
  together in the order of the pieces, so they are the same as with one worker.
  This happens within one FunDB server; several servers do not work on one query.
* `ORDER BY`, `LIMIT`, `MIN` and `MAX` use the order of an index where they can.
  Otherwise sorting, grouping and `DISTINCT` happen in memory.
* A plan is made with the cached catalog. The catalog version arrives with the
  first data, and the statement starts over if it does not match.

Text has one character set, utf8mb4, and five collations: `utf8mb4_0900_ai_ci`
(default), `utf8mb4_0900_as_ci`, `utf8mb4_0900_as_cs`, `utf8mb4_0900_bin` and
`utf8mb4_bin`. The weight tables come from
[Vitess](https://github.com/vitessio/vitess) and are MySQL's own. Names of similar
Unicode collations are accepted and mean the closest of these. `BINARY`, `VARBINARY`
and `BLOB` columns hold bytes and are compared as such.

TiDB's parser lacks parts of MySQL's grammar. FunDB rewrites or parses such
statements itself (`rewrite.go`, `spparse.go`): stored programs, column lists of
derived tables, functional indexes and more.

Views are merged into the query where MySQL would merge them, and computed first
otherwise. Stored programs are compiled when first called and run inside the
server; each of their statements is planned like any other. `ONLY_FULL_GROUP_BY` follows functional
dependencies through keys, equalities, views and generated columns, as MySQL does.

`TIMESTAMP` values and defaults are stored in UTC and shown in the session's
`time_zone`.

Statements may use 60% of the machine's memory together (`-memory` changes it). One
that needs more fails with an error instead of ending the server.

`SHOW` and `information_schema` are lists computed from the catalog, which the
same executor filters and sorts. Row counts and sizes in them are FoundationDB's
estimates, as are the row counts of `EXPLAIN`.

`test/engine_test.go` and `test/mysql_test.go` run the same random statements on
FunDB and a MySQL server and compare rows, column types and final table contents.
`test/script_test.go` runs the scripts in `test/testdata` and compares every
outcome with the one recorded from MySQL 8.4. [test/mtr](../test/mtr/README.md)
does the same with MySQL's own test suite.

## Transactions

An explicit transaction is one FoundationDB transaction, unless it has to move
to a newer read version (below). An autocommit statement runs in its own
transaction and is retried on conflict.

* **REPEATABLE READ** (default) reads from the snapshot at the start of
  the transaction (InnoDB takes it at the first read). As in
  InnoDB, `UPDATE`, `DELETE`, `INSERT` and `SELECT ... FOR UPDATE` work on the
  latest committed rows instead. **SERIALIZABLE** also checks every plain read at
  commit. **READ COMMITTED** starts every statement from a new snapshot, and
  **READ UNCOMMITTED** means the same.
* A savepoint is a position in the transaction's list of writes. `ROLLBACK TO`
  undoes the later ones. Locks taken since then stay until the transaction ends.
* A statement's writes are collected first and applied only if all of it
  succeeds, so a failed statement leaves its transaction usable, as in MySQL.
* If contact is lost during a commit, FoundationDB cannot say whether it took
  effect. FunDB returns error 1180 rather than risk applying a statement twice.

FoundationDB's limits apply: 5 seconds and 10 MB per transaction.

### Row locks

FoundationDB never waits: of two transactions that change a row, the second to
commit fails. In TPC-C, where every order updates one of ten district rows, that
failed about a third of all transactions. So each FunDB server keeps row locks in
memory. Statements that change rows, or read them `FOR UPDATE`, lock them until
the transaction ends, and others wait.

The locks only avoid pointless conflicts. FoundationDB still checks everything
such statements have read, including ranges, so results are also correct when
several FunDB servers change the same rows; those conflicts surface as error 1213.

A transaction that has waited holds a read version from before the other's
commit, and could no longer commit itself. It therefore moves on:

1. What it has read so far for writing is checked by a FoundationDB transaction
   that has the same read conflicts and no data. If that commits, the reads are
   still valid at its commit version.
2. A new FoundationDB transaction starts at that version, with the earlier writes
   and read conflicts, and the waiting statement runs again there.
3. Plain `SELECT`s stay in the old transaction, which also receives later writes,
   so they see the original snapshot plus the transaction's own changes.

The same happens without waiting if a row was changed since the transaction
began. A server knows this from the commit versions of its own recent writes.

A wait that would close a circle ends at once with error 1213. Other waits end
after 50 seconds with error 1205, MySQL's default. There are no gap locks: rows
appearing in a range that was read for writing cause error 1213 at commit.

`SKIP LOCKED` leaves out rows that are locked on the same server, and the transaction then
does not depend on the range it searched, so that several workers can take jobs from a
table without conflicts. Foreign key checks take no row locks: if one transaction adds a
child while another deletes its parent, the second to commit gets error 1213.

`LOCK TABLES` and the list of connections are kept per FunDB server too. `GET_LOCK()`
locks are keys in FoundationDB with a lease of 10 seconds that the holder renews, so
they work across servers and end if a server dies.

`test/lock_test.go` plays scenarios with several sessions on FunDB and MySQL and
compares every result.

## Accounts and privileges

Accounts and their privileges are part of the catalog, one FoundationDB key each. That
has two effects. Checks are free: they are made when a statement is planned, a plan is
kept together with the rights it was made for, and a change of either makes
a new plan. And changes count at once on all servers, because each transaction
notices that the catalog has changed, see [below](#catalog-and-ddl).

Every table a query names carries a guard, which knows what the account may do with
the table and each column. A view adds a guard for the view itself, and what is in it is
checked with the rights of its definer or invoker. A column nobody may read is
an error where it is used, not where it is listed. `SHOW` and `information_schema` work on
a copy of the catalog without what the account may not see.

FunDB stores password hashes in MySQL's formats and never passwords. It checks
logins itself rather than with the protocol library. For `caching_sha2_password`, a server
remembers in memory a double SHA-256 of the password after the first login, as MySQL
does, so that later logins need not compute the slow hash. Users that do not
exist go through the same exchange as others. `SHOW PROCESSLIST` hides passwords.

## Catalog and DDL

Each server caches the catalog. Every transaction reads FoundationDB's
metadata version, which arrives with the read version at no extra cost, and
reloads the catalog if it changed. DDL changes that key and the
definitions of the tables concerned. A transaction that writes also checks, when
it commits, that the definitions of the tables it used are still the same.
So DDL aborts write transactions that used the same table and no others, and
autocommit statements then retry on their own.

`CREATE INDEX` does not block writes. Writers maintain the new index from the
first step, existing rows are indexed in small transactions that shrink when
they conflict with writers, and then the index becomes public. If the server
dies in between, `SHOW CREATE TABLE` shows the index as being built; drop it
and create it again.

`ALTER TABLE` changes only the definition if every stored row is valid under the
new one: columns have ids, so adding, dropping, moving and renaming them leaves
rows alone, and a row without a column yields the default from the time it was
added. New indexes are then built as above. Other changes rewrite the table in the
same transaction, which limits them to 8 MB of rows.

**Temporary tables** have their definition in the session's memory and their rows
in FoundationDB. The session sees the catalog with its own tables laid over it.
Rows are removed when the table is dropped or the connection ends. If a server
stops abruptly, the rows of its temporary tables stay behind unused.

## Where FunDB is more lenient than MySQL

FunDB accepts some statements that MySQL refuses, and gives the obvious result:

* reading the changed table in a subquery (errors 1093 and 1443)
* `LIMIT` in an `IN` subquery (1235)
* using a temporary table twice in one query (1137)
* `ALGORITHM` and `LOCK` clauses that MySQL cannot honour (1845, 1846); FunDB
  ignores both
* some date texts that are not dates, which count as such without an error (1525)

`updatable_views_with_limit = NO` has no effect. An `INSERT` through a view on several
tables does not check the conditions of `WITH CHECK OPTION` that involve the other
tables; what MySQL answers there depends on the row it read last.
`CAST(x AS CHAR BINARY)` gives a binary string, because the parser does not
tell it from `CAST(x AS BINARY)`.

## AUTO_INCREMENT

Each server reserves ids in blocks of 1,000. With one server ids are
consecutive, which sysbench relies on. With several servers, or after a
restart, there are gaps, and ids do not follow insertion order across servers.

## What the optimizer is built on

* A sample instead of histograms: Leis et al.,
  [Cardinality Estimation Done Right](https://www.cidrdb.org/cidr2017/papers/p9-leis-cidr17.pdf), CIDR 2017
* Queries cut along the key space, batches of lookups for joins, and starting over
  invisibly: [Spanner: Becoming a SQL System](https://research.google/pubs/spanner-becoming-a-sql-system/), SIGMOD 2017
* Costs that include where data is:
  [CockroachDB](https://www.cockroachlabs.com/docs/v24.1/cost-based-optimizer) and
  [YugabyteDB](https://www.yugabyte.com/blog/yugabytedb-cost-based-optimizer/), whose batched nested loops are
  close to FunDB's lookups
* Two-phase aggregation: [TiDB's MPP mode](https://docs.pingcap.com/tidb/dev/explain-mpp/)

## Performance notes

* The client library has one network thread per loaded copy, and it is the
  first bottleneck. `-fdb-client-threads` loads several copies.
* Go's garbage collector releases FoundationDB handles in bursts that stall the
  network thread, so FunDB collects less often than Go's default (`GOGC=400`).
* The likely next step is a small C shim for the hot path, which would release
  handles at once and make fewer calls between Go and C.
