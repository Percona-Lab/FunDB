# FunDB architecture

This document explains how FunDB is built and why: how a statement travels through the
server, how tables become keys, how transactions and locks work on a store that never
waits, and how the optimizer and parallel queries fit a query into FoundationDB's 5 seconds.

It is meant for people who want to judge the design, change the code or understand what they
see in production. For daily work see the [operations guide](operations.md), for changing the code the
[developer guide](development.md).

> This text, like FunDB's code, was written with an AI assistant and only spot-checked by a
> person. It may contain mistakes; the code decides.

**Contents:**
[Overview](#overview) ·
[Life of a statement](#life-of-a-statement) ·
[Keys](#keys) ·
[Loading empty tables](#loading-empty-tables) ·
[Sharding](#sharding) ·
[Catalog and DDL](#catalog-and-ddl) ·
[Transactions](#transactions) ·
[Queries](#queries) ·
[The optimizer](#the-optimizer) ·
[Parallel execution](#parallel-execution) ·
[Full-text search](#full-text-search) ·
[Vector search](#vector-search) ·
[Spatial data](#spatial-data) ·
[Exports](#exports) ·
[Stored programs](#stored-programs) ·
[Events](#events) ·
[Accounts and privileges](#accounts-and-privileges) ·
[Types and text](#types-and-text) ·
[Several servers](#several-servers) ·
[Limits](#limits-and-where-they-come-from) ·
[Differences from MySQL](#where-fundb-is-more-lenient-than-mysql)

## Overview

FunDB is a SQL layer: a stateless server that speaks the MySQL protocol and
turns each statement into operations of one FoundationDB transaction.
FoundationDB does storage, replication, sharding, recovery and concurrency
control. It is a pinned git submodule, built from source and not modified.

```mermaid
flowchart LR
  subgraph clients [Applications]
    A1[MySQL client]
    A2[MySQL client]
  end
  subgraph fundb [FunDB servers, any number, no state on disk]
    F1["fundb<br/>protocol, SQL, row locks"]
    F2["fundb"]
  end
  subgraph fdb [FoundationDB cluster]
    P["Proxies and resolvers<br/>versions, conflict checks"]
    T["Transaction logs<br/>durability"]
    S1[(Storage server)]
    S2[(Storage server)]
    S3[(Storage server)]
  end
  A1 -- MySQL protocol --> F1
  A2 -- MySQL protocol --> F2
  F1 -- read version, commit --> P
  F2 -- read version, commit --> P
  P --> T
  T --> S1 & S2 & S3
  F1 -- reads --> S1 & S2 & S3
  F2 -- reads --> S1 & S2 & S3
```

Four layers of Go code, each of which knows only the one below it:

| Layer | Package | Does | Builds on |
|---|---|---|---|
| Server | `internal/server` | connections, logins, TLS | [go-mysql](https://github.com/go-mysql-org/go-mysql) for the protocol |
| SQL | `internal/sql` | sessions, parsing, planning, execution, privileges, stored programs | [TiDB's MySQL parser](https://github.com/pingcap/tidb/tree/master/pkg/parser), [Vitess](https://github.com/vitessio/vitess) for collations |
| Store | `internal/store` | keys, rows, catalog, DDL, transactions, row locks, statistics | |
| Client | `internal/fdb` | requests to FoundationDB and their results | FoundationDB's C library; types and tuples of its Go binding |

Go was chosen because FoundationDB ships a binding for it and because a
complete MySQL grammar exists for it under a compatible license.

`internal/fdb` replaces the client part of that binding, with the same names. The binding leaves it to Go's garbage collector to
release what the C library has allocated for each request. At 20,000 queries per second that were several hundred thousand objects per cycle, released
at once, during which the threads of the C library answered nobody. FunDB releases a result as soon as it was read, and a transaction when it ends.

### What FoundationDB gives, and what it does not

| FoundationDB provides | FunDB adds |
|---|---|
| An ordered map from keys to values, up to 100 kB each | Tables, rows, indexes, types, constraints |
| Strictly serializable transactions, checked at commit | MySQL's isolation levels, row locks that wait, savepoints |
| Data split into shards, which it moves and replicates by itself | A key layout in which tables and indexes are contiguous ranges |
| Snapshots that can be read for about 5 seconds | Plans and parallel reads that finish in that time |
| One value, the metadata version, that comes with every read version | A catalog cache that is always checked and costs no round trip |

It has no query language, no secondary indexes, no users and no waiting for locks.
The rest of this document is about those.

### What a server keeps in memory

All of it can be lost at any time, and a new server starts empty:

* the catalog, checked in every transaction
* samples of tables, for the optimizer
* row locks, `LOCK TABLES` and the list of connections
* blocks of reserved `AUTO_INCREMENT` ids
* session state: variables, prepared statements, definitions of temporary tables, the open transaction
* a hash of each password that has logged in, so that later logins are fast

### Memory

A server has a limit for the memory of the whole process, by default a part of what the machine or its control group has (`internal/memory`). What it uses is what the system says that the process has, less the part of Go's heap that is free for reuse, because
FoundationDB's client and DuckDB have memory of which Go knows nothing.

* **Results** leave the server while they are read. A query that needs no sorting or grouping has a few blocks of rows in memory, and stops reading while the client does not keep up. FoundationDB's client keeps a copy of all that a transaction has read until it ends. Therefore a long read
  consists of many short transactions at the same read version, and of reads of the [history](#long-transactions) once that version is too old for FoundationDB.
* **Changes** have one copy, in sorted order when it is needed, with the old value next to it if somebody will ask for it. A transaction that has read or changed much gives up its transaction in FoundationDB's client, which would have further copies: it reads like a long one from then on.
* **Statements count** roughly what they keep, for one purpose: to know which of them needs most. The decision that there is too much in use does not depend on it.
* **Work that is shared among cores** is handed over in portions, in the order of the result. Who is ahead waits until the portions before have been taken, so the rows of a join do not pile up however many there are.
* **Long values** could fill the memory before anybody has looked. Those of 1 MB and more share a quarter of the limit while they are computed, and wait for each other.
* **A guard** looks ten times a second (`internal/sql/memory.go`). Near the limit it first collects garbage to see what is really in use, and then lets only the statement with most memory go on; the others wait. A statement that would keep more while the process is above the limit waits until the guard has looked. Above the limit it ends that one, and looks again before it ends the next.
* **Libraries** do not give all memory back that they have once used. A quarter of the limit is always there for statements, on top of what the libraries hold without using it.

How it looks to users is in the [operations guide](operations.md#memory).

## Life of a statement

```mermaid
flowchart TD
  Q["Text or prepared statement<br/>Session.HandleQuery"] --> P["Parse<br/>own parser for stored programs, accounts and more,<br/>else TiDB's, with rewrite.go for what it lacks"]
  P --> K{"SELECT, INSERT,<br/>UPDATE, DELETE?"}
  K -- no --> O["Session.other<br/>SET, SHOW, DDL, transactions, ..."]
  K -- yes --> C["Catalog of the last statement<br/>its check is already on its way"]
  C --> L["Plan, or reuse the plan<br/>Session.planFor"]
  L --> R["Run: read, join, group, sort<br/>writes go to a batch"]
  R --> S{"A row changed after<br/>the read version?"}
  S -- "yes: move to a newer version" --> C
  S -- no --> V{"Catalog still<br/>the same?"}
  V -- "no: start over" --> C
  V -- yes --> W["Apply the batch to the transaction"]
  W --> M["Autocommit: commit, or run again after a conflict"]
  M --> E["Result to the client"]
```

1. **Connection.** Each connection has a goroutine and a `Session`. While it waits for a command it has
   a buffer of 512 bytes, and borrows larger ones and a parser from pools for the time that a command runs (`idle.go`, `parsers.go`). Another goroutine looks once a
   second for clients that have gone while a statement runs, and ends that statement.
2. **Parsing.** Some statements are parsed by FunDB itself (`spparse.go`, `spddl.go`,
   `grants.go`): stored programs, accounts, `LOCK TABLES` and others. All others go to TiDB's parser. If that
   fails, `rewrite.go` changes the text into an equivalent that it knows, such as for column lists of
   derived tables.
3. **Planning.** `planFor` keeps the plan with the statement. A plan is used again while the
   catalog, the account's rights, the types of the parameters and the samples it was based on are the same.
   Prepared statements and statements in stored programs profit from that.
4. **Running.** Reads are sent as early as possible: the first data and the check of the catalog
   arrive together, so using the catalog costs no round trip.
5. **Writing.** A statement collects its writes in a `Batch`. They reach the transaction only if the
   whole statement succeeds, so a failed one leaves its transaction usable, as in MySQL.
6. **Retrying.** An autocommit statement that conflicts runs again, up to 30 times. One in an explicit
   transaction reports error 1213, because only the application can repeat what came before.

### Round trips

The time of small statements is the time spent waiting for FoundationDB, so the number of
waits in a row is what the code tries to keep low:

| Statement | Waits, one after another |
|---|---|
| Point select, plan known | read version; row |
| Select through a secondary index | read version; index entries; rows, all at once |
| Autocommit `UPDATE` by primary key | read version; row; commit |
| `INSERT` | as above; all checks for duplicates are sent at once. One more each 1,000 ids |
| Join by index | one more per joined table. Later rows are asked for while earlier ones are processed |

## Keys

Keys use FoundationDB's tuple encoding, under one prefix per `-keyspace`.

| Key | Value |
|---|---|
| `(ks, "m", "s", schema)` | marks a database |
| `(ks, "m", "t", schema, table)` | definition of a table with its triggers, or of a view, JSON |
| `(ks, "m", "p", schema, routine)` | stored procedure or function, JSON |
| `(ks, "m", "n", schema, event)` | [event](#events), JSON |
| `(ks, "j", ...)` | when [events](#events) are due, and their executions |
| `(ks, "m", "u", user, host)` | account with its privileges, JSON |
| `(ks, "m", "d", name)` | [compression dictionary](#compressed-columns), JSON |
| `(ks, "m", "id")` | next id for tables and other objects |
| `(ks, "a", table id)` | next AUTO_INCREMENT value; a [partition](#partitions) has a table id of its own in the keys below |
| `(ks, "c", table id, n)` | n-th of 16 numbers whose sum is the number of rows, see [below](#row-counts) |
| `(ks, "x", ...)` | channels that replicate from other servers, with their positions |
| `(ks, "o", ...)` | the [binary log](#from-fundb-to-mysql), if it is on |
| `(ks, "m", "v")` | version of the definitions: every statement compares it with what the server has in memory |
| `(ks, "w", table id, ...)` | an online change of the table: rows written meanwhile, and signs of life of the server that works on it |
| `(ks, "z", ...)` | [tenants](#tenants) |
| `(ks, "k", ...)` | savings, connections and usage of [accounts](#tenants) |
| `(ks, "m", "e")`, `(ks, "h", ...)`, `(ks, "g", ...)`, `(ks, "y", ...)` | [snapshots and branches](#snapshots-and-branches) |
| `(ks, "o", "l")`, `(ks, "q", ...)` | setting and history of [long transactions](#long-transactions) |
| `(ks, "u", ...)` | changes of [large transactions](#large-transactions) on their way to where they belong, and a list of these transactions |
| `(ks, "t", ...)` | [prepared XA transactions](#prepared-xa-transactions) |
| `(ks, "s", name)` | a place in [S3 storage](operations.md#s3-storage) that `CREATE SERVER` made, JSON |
| `(ks, "l", name)` | holder of a `GET_LOCK()` lock and when its lease ends |
| `(ks, "r", table id, pk...)` | row: all other columns, each with its column id |
| `(ks, "b", table id, pk..., n)` | n-th part of a row above 90 kB |
| `(ks, "i", table id, index id, columns..., pk...)` | index entry: [texts and included columns](#covering-indexes), or empty |
| `(ks, "i", table id, index id, columns...)` | entry of a unique index: the primary key, then the same |
| `(ks, "i", table id, index id, word, pk...)` | entry of a [`FULLTEXT` index](#full-text-search): how often the word is in the row, and where |
| `(ks, "i", table id, index id, "e", cluster, pk...)` and others | a [`VECTOR` index](#vector-search): the rows of each cluster with short codes, the cluster of each row, the centres |
| `(ks, "i", table id, index id, 0x01, square, pk...)` → box, `(…, 0x02, size)` | a [`SPATIAL` index](#spatial-data) |

A point select is one key read. A range on the primary key is one range read.
Text appears in keys as its collation weights, so that equal text has equal keys
and keys sort as MySQL sorts; the row keeps the text itself. `DECIMAL` keys hold
up to 18 digits. A table without a primary key gets a hidden numeric one, or a real
invisible one if `sql_generate_invisible_primary_key` is on. An index on an
expression is an index on a hidden generated column. A definition, such as the text
of a procedure, must fit into one value of 100 kB.

An index on a column prefix, such as `name(10)`,
holds the first 10 collation weights rather than characters, so that texts that
are equal still share an entry; the condition is checked again on the row.

### Covering indexes

The key of an index entry has the weights of a text, and from those one cannot tell `Oslo` from `oslo`. InnoDB keeps the text in its indexes, and FunDB does the same: what the key does not tell is in the value of the entry.
So a query whose columns are all in the index does not read rows, which `EXPLAIN` shows as "Covering index" or "Using index". Each row that it need not look up is a read less.

* **Nothing is stored twice without need.** `utf8mb4_0900_bin` and binary strings are in the key as they are. The other texts are left out of the value if they follow from the weights: in `utf8mb4_bin` and the like, those without a space at the end;
  in `utf8mb4_0900_ai_ci`, `utf8mb4_uca1400_ai_ci` and `utf8mb4_general_ci`, those of ASCII characters without capital letters, such as `order-1234` or `ann@example.com`.
* **The texts of the primary key** are treated in the same way, as they are part of every index.
* **`INCLUDE (columns)`** [adds other columns](operations.md#covering-indexes) that do not count for the order.
* **What it saves**, measured on 4 cores on 1/1/2027 with a lookup in an index that finds 100 rows: 1.6 ms from the index, 3.1 ms with the rows. Changing an included column took 2.0 ms, as without `INCLUDE`.
* Only whole columns count. An index on `name(10)` does not have the text of `name`, and a query reads the row for it.
* The value begins with a byte that marks the format, so an entry written by a server that does not know it leads to an error, and never to a wrong text.

### Large values

InnoDB moves long values of a long row to pages of their own. FunDB does the same with keys: if a row takes more than 8,000 bytes, its texts, JSON documents and binary values of 1,000 bytes and more are stored under
`(ks, "b", table id, pk..., part)`, in parts of up to 90 kB. The value of the row key has everything else, and the lengths of these values. A value that does not fit into the rest of a part begins with the next one.

* **A statement reads only the parts of columns that it uses**, whether it scans or looks up rows. The planner's statistics count only what is at the row keys. So `SELECT id, status` costs the same whatever documents the rows have.
* **The parts of many rows are read at once**, about 1 MB at a time, so a scan does not wait for them row by row.
* **Why 8,000 bytes?** For one row, the second read takes 0.25 ms more. Measured with rows of 1.5 to 48 kB on 4 cores, 12/31/2026:

| Rows of | scan without the value: in the row | apart | scan with it: in the row | apart |
|---|---|---|---|---|
| 1.5 kB, 2,000 rows | 7 ms | 3 ms | 7 ms | 33 ms |
| 6 kB, 2,000 rows | 22 ms | 3 ms | 25 ms | 48 ms |
| 12 kB, 1,000 rows | 20 ms | 1.5 ms | 20 ms | 29 ms |
| 24 kB, 500 rows | 20 ms | 1.3 ms | 19 ms | 21 ms |

`STORAGE EXTERNAL` and `STORAGE INLINE` [choose for a column](operations.md#large-values). A row tells itself what is where, so all kinds can be in one table. A row whose many short values together exceed 90 kB is stored in parts
as a whole, as versions before 12/31/2026 did with all rows of that size.

### Compressed columns

FoundationDB does not compress what it stores, and a row passes through its log and its replicas as it is. So a
[compressed column](operations.md#compressed-columns) is compressed by the FunDB server, value by value, before the row is written:

| In the row | |
|---|---|
| column id | as always |
| a mark, the type of the value, the method | 1 byte each |
| size before and after | |
| the compressed bytes | without checksum, as FoundationDB has its own |

A value says itself whether and how it is compressed. Short ones, and those that would not get smaller, are stored like in any other column. So settings can change at any time, and servers with different ones
work on the same table. Only the dictionary follows from the definition of the column. Another method or dictionary therefore means that the rows are [written again](#catalog-and-ddl), while the table is in use.

A row is decoded only as far as a query needs it, and columns that it does not name are not decompressed. An index has no compressed columns, but an expression of one can be indexed, as its value is computed before.

Dictionaries are part of the definitions that each server has in memory, along with what each method prepares from them. They never change and have ids, so that a dictionary with the name of an older one cannot
be mixed up with it. Snapshots and branches have those of their time.

What is stored tells little about how much memory a value needs: 1 MB of the same letter takes 1 kB. Wherever FunDB limits memory, or the size of its own steps, it counts what comes out.

The binary log has the values as they are, as MySQL does it. MariaDB logs them compressed, and FunDB reads that when it replicates from MariaDB.

LZ4 and zstd come from Go libraries. The one for LZ4 can read values with a dictionary but not write them, which `lz4.go` does. Zlib writes the plain deflate format without header.

### Past rows

A [system-versioned table](mariadb.md#tables-that-remember) keeps its past rows among its own index entries, with one index id for the rows and one for each index:

| Key | Value |
|---|---|
| `(ks, "i", table id, id of the history, pk..., end)` | a past row, in the same format as a current one |
| `(ks, "i", table id, id of an index of it, columns..., pk..., end)` | entry of an index of past rows |

So whoever reads current rows does not meet past ones, and all that works on the keys of a table, such as dropping it, counting its size, snapshots and long transactions, includes them. A current row has its start;
its end is not stored, as it is the same for all. A query of the past reads both places, current rows only if their start fits. It filters by the times and otherwise plans as usual, with all indexes.

A change writes the version that ends and the one that begins in one transaction. The new one begins when the statement began, but not before the old one: if the clock of this server is behind, it takes the time of the old
one and a microsecond more. An insert looks up when the last version with its key ended, for the same reason. With an empty history that is one read for the whole statement.

A key `WITHOUT OVERLAPS` has the end of the period before its start: `(columns..., end, start)`. As the rows that are there do not overlap, the first one that ends after a new one begins is the only one to compare with. The transaction
relies on the range that it has read, so a row that another server puts there makes one of the two repeat.

### An example

```sql
CREATE TABLE users (id INT PRIMARY KEY, email VARCHAR(100), city VARCHAR(50),
                    UNIQUE KEY (email), KEY (city));
INSERT INTO users VALUES (7, 'ann@example.com', 'Oslo');
```

If the table got id 42, the row is stored as three pairs, written in one transaction:

| Key | Value |
|---|---|
| `("fundb", "r", 42, 7)` | the version of the format, then column id, type and value of `email` and `city` |
| `("fundb", "i", 42, 1, weights of "ann@example.com")` | the encoded primary key, 7 |
| `("fundb", "i", 42, 2, weights of "Oslo", 7)` | a mark of the format, then column id, type and value of `city` |

Some consequences:

* `ann@example.com` follows from its weights, and "Oslo" does not, because of its capital letter. So the value of the second entry has the text too, and
  a query for `city` and the primary key can be [answered from the index alone](#covering-indexes).
* A unique index allows several NULLs, as in MySQL, so entries with a NULL have the primary key in the key.
* Every row names its columns by id. This is why adding, dropping and renaming columns leaves rows alone.
* Rows of a table are neighbours, sorted by primary key, as in InnoDB. Reading a range is one request that
  returns many rows.

## Loading empty tables

`LOAD DATA`, dumps and the [copy of a replication channel](#copying-the-source) fill empty tables in a way of their own (`internal/store/load.go`):

* The rows go to a table with a new id, which nobody reads. When all are there, a short transaction puts it in the place of the empty table and checks that this is still empty. So a load may take many transactions, and is still all or nothing.
* Nobody else writes there, so nothing is read before a row is stored. Two rows with the same key leave fewer entries than rows. FunDB finds that out in the end, by counting if it has to.
* **Rows** are stored as they come, by as many workers at once as make it faster (`crowd.go`): it begins with two, tries half as many again, and keeps them if that gives a good part of what they could.
* **Index entries** come in another order than the rows. If each were stored with its row, nearly every entry would change another page of a storage server. So they are kept in memory, up to an eighth of the server's `-memory` for all loads together, and stored
  in the order of their keys (`sorted.go`). Rows whose primary key is in no order, such as a UUID, take the same way. In a test with four million rows and four secondary indexes, that took the storage server less than half of the CPU time.

FoundationDB puts a new table on one storage server, or one group of them with replicas, and divides it when it has grown. So how fast that server can write is a limit for a single table, also in a large cluster.

## Sharding

Nobody configures it. FoundationDB cuts the key space into shards of roughly 10 to 500 MB, depending
on how large the database is, splits those that grow or are written to a lot, and moves them so that all
storage servers have about as much data and load. Tables, indexes and shards are independent of each other: a small table
shares a shard with others, a large one has many.

What an application can influence is which keys are hot:

* **Growing keys.** Rows with an `AUTO_INCREMENT` key are all inserted at the end of the table, so one
  shard, and the few servers that hold it, get all inserts into it. A primary key that starts with something else, such as
  a customer, spreads them. The same is true of an index on the time of insertion.
* **Hot rows.** A row that every transaction updates lets only one of them commit at a time.
  Sharding does not help, but row locks make the transactions wait instead of failing.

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
they conflict with writers, and then the index becomes public. Without rows, all of
this is one transaction.

`ALTER TABLE` changes only the definition if every stored row is valid under the
new one: columns have ids, so adding, dropping, moving and renaming them leaves
rows alone, and a row without a column yields the default from the time it was
added. New indexes are then built as above. Other changes, such as of a type or of
the primary key, convert every row. Up to 4 MB of rows are converted in the
transaction that changes the definition. Larger tables are copied while they stay in use:

1. The new version of the table gets an id of its own, and the old definition a note
   about that. From then on, whoever writes a row, on any server, also writes a mark with its key.
2. Rows are copied in transactions of up to 1 MB.
3. Marked rows are copied again, until few are left.
4. Writers wait for some milliseconds while the last marked rows are copied and the new
   definition replaces the old one. The old rows are removed by clearing a few ranges.

Copying never conflicts with writers. It reads snapshots, and a mark is a random
value that FoundationDB's `COMPARE_AND_CLEAR` removes only if it is still the one that was
read, so a row that changes in the meantime stays marked. While rows are read at
different times, one can seem to have a unique value that another one has given up
since. If that other row is marked, the first waits for a later pass; if not, the
duplicate is real and the statement fails.

### Partitions

Each partition, or each subpartition if there are any, has a table id of its own, taken from the same counter as those of tables. Its rows, index entries, big values and row
count have keys as if it were a table. Nothing else is different in the data: the definition of the table lists the partitions with their ids.
The id of the table itself is used for what all partitions share, which is `AUTO_INCREMENT`, hidden row ids and the state of online changes.

| Alternative | Why not |
|---|---|
| `(ks, "r", table id, partition id, pk...)`, a partition as a part of the key below the table | `EXCHANGE PARTITION` would have to rewrite all keys of both sides. Snapshots, branches, statistics and the removal of old rows know tables by one id, and would need to know partitions as well |
| Partitions only in the definition, rows where they would be without | `DROP PARTITION` would be a `DELETE`, and reading one partition would need an index on its columns |
| Unique indexes over the whole table | not needed: MySQL demands the partitioning columns in every unique key, so that equal rows are in the same partition |

So `DROP` and `TRUNCATE PARTITION` clear one range of keys per kind of key, and `EXCHANGE PARTITION` swaps two ids in two definitions. The table that a partition is exchanged with may have other ids for columns and
indexes, because the two were altered in different ways. Each partition remembers those of its own keys if they differ (`Layout`), so no row has to change. Before an exchange, the rows of the table are checked in small
transactions while it stays in use, with the same marks for changed rows as in a copy.
`REORGANIZE` and its like are online copies as above that read some partitions and write others. A table without partitions has the same keys as ever, and costs one comparison with `nil` where a row is written or read.

**Finding the partitions of a query** (`prune.go`). When a table is read, the conditions that compare a partitioning column with values known by then, constants, parameters, or columns of tables read before, are turned into a set of partitions:
values are put into the partitioning function; ranges are compared with the bounds of `RANGE` and `LIST` for columns and for `TO_DAYS`, `TO_SECONDS`, `YEAR` and
`UNIX_TIMESTAMP`, which grow with their argument; short ranges of integers are tried one by one; `OR` and `IN` give the union. A partition is left out only if no row in it can be wanted, and a
random test compares the results with those of a table without partitions. In joins this happens again for each row of the first table.

**Reading several partitions.** Each needs its own range. Up to 128 are requested at the same time. If the order of an index matters, as for `ORDER BY ... LIMIT`, the
sorted streams are merged; if not, rows are returned partition by partition. The statistics of the optimizer are the sums of those of the partitions, and
[parallel scans](#parallel-execution) take pieces of all of them.

**Partition numbers.** `HASH` and `RANGE` depend on values only. `KEY` hashes bytes, and FunDB does that like MySQL 5.5 and later or, with `ALGORITHM=1`, like 5.1: with each type in the form in which InnoDB stores it, and texts
by their collation weights (`partitionhash.go`). A recorded test has the partition of thousands of values of all types from MySQL.

DDL statements for a table that is being copied wait, except `DROP TABLE`, which ends
the copying.

**If the server stops**, another one takes care of what it leaves behind. Every step of
building an index or copying a table changes a key as a sign of life. Each server looks
every 3 seconds for such work, and if its key has not changed for 15 seconds, one of them
continues to build the index from where the other one has got to, or gives up the
copy of the table, which has remained as it was. A server that was only slow
notices that, because each of its steps depends on the table's definition (`rewrite.go`, `caretaker.go`).

**Temporary tables** have their definition in the session's memory and their rows
in FoundationDB. The session sees the catalog with its own tables laid over it.
Rows are removed when the table is dropped or the connection ends. If a server
stops abruptly, the rows of its temporary tables stay behind unused.

This is how `CREATE INDEX` runs:

```mermaid
sequenceDiagram
  participant D as CREATE INDEX
  participant F as FoundationDB
  participant W as Writers, on any server
  D->>F: definition with the index in state "building"
  Note over W: the next transaction sees the new catalog
  W->>F: rows, and entries of the new index
  loop up to 2,000 rows per transaction
    D->>F: read rows, write their entries
    Note over D,W: if both touched a row, one of them runs again
  end
  D->>F: state "public"
  Note over W: queries use the index
```

## AUTO_INCREMENT

Each server reserves ids in blocks of 1,000. With one server ids are
consecutive, which sysbench relies on. With several servers, or after a
restart, there are gaps, and ids do not follow insertion order across servers.
`ALTER TABLE ... AUTO_INCREMENT = n` only raises the next id. In MySQL it can also lower it.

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

FoundationDB's limits apply: 5 seconds and 10 MB per transaction. Both can be lifted, see [long transactions](#long-transactions) and [large transactions](#large-transactions).

| Isolation level | Plain `SELECT` | Statements that write or lock |
|---|---|---|
| `REPEATABLE READ` | snapshot from the first statement of the transaction, plus its own changes | latest committed rows |
| the same with `innodb_snapshot_isolation` | the same | rows of the snapshot; error 1020 if others have changed them since |
| `READ COMMITTED`, `READ UNCOMMITTED` | new snapshot for every statement | latest committed rows |
| `SERIALIZABLE` | as `REPEATABLE READ`, and checked at commit | latest committed rows |

The version of a transaction is requested at `BEGIN`, so that it is there when the first
statement comes. If the client takes longer than such a request does, the first
statement gets a newer one. `START TRANSACTION WITH CONSISTENT SNAPSHOT` keeps that of the start.

### What can happen at each level

These are the known anomalies between two transactions. "no" means that one of the
transactions waits, reads something older or fails, so that it cannot happen.

| Anomaly | `READ COMMITTED` | `REPEATABLE READ` | with `innodb_snapshot_isolation` | `SERIALIZABLE` |
|---|---|---|---|---|
| Dirty write, dirty read, intermediate read, circular reads | no | no | no | no |
| Non-repeatable read, phantom, read skew | yes | no | no | no |
| Lost update: both read a row, both write it | yes, if one waits for the other | yes, if one waits for the other | no | no |
| Write skew: both read rows, each writes another one | yes | yes | yes | no |
| Write skew when both read `FOR UPDATE`, also of rows that do not exist yet | no | no | no | no |
| Both at work although both have locked the same row `FOR UPDATE` | no | no | no | no |

It is the same with both sessions on one server and on two, and in all lock modes, except for lost updates: they need
one transaction to wait and go on with the new row. In `OPTIMISTIC` mode, and in `LOCAL` mode on two servers, it fails instead. MySQL prevents nothing that FunDB allows. FunDB prevents more:
`READ UNCOMMITTED` is like `READ COMMITTED`, and the last but one line is "yes" for MySQL
at `READ COMMITTED`. MariaDB, whose setting `innodb_snapshot_isolation` is, has the same third column.

A program that reads a value, computes and writes it back therefore needs `SELECT ... FOR UPDATE`,
`SERIALIZABLE` or `innodb_snapshot_isolation`, as with InnoDB.

`innodb_snapshot_isolation` is on by default in `mariadb` mode, as in MariaDB, and off in the MySQL
modes, where a session can turn it on. After a transaction has read something, it
cannot lock or change a row that others have changed or added since. The statement fails with
error 1020, "Record has changed since last read", and the transaction is rolled back.
If only the commit notices, the error is 1213.

Three tests check all this. `TestAnomalies` provokes each anomaly at each level, in each lock mode, on
one and two servers, and on MySQL and MariaDB. `TestSnapshotIsolation` compares 27 scenarios
with MariaDB. `TestHistories` runs random transactions on three servers and looks for circles in
what they have read and written, in the way of [Elle](https://github.com/jepsen-io/elle),
also while a server leaves and while processes of FoundationDB get killed.

### Row locks

FoundationDB never waits: of two transactions that change a row, the second to
commit fails. In TPC-C, where every order updates one of ten district rows, that
failed about a third of all transactions. So FunDB servers have row locks, in
memory. Statements that change rows, or read them `FOR UPDATE`, lock them until
the transaction ends, and others wait.

The locks only avoid pointless conflicts. FoundationDB still checks everything
such statements have read, including ranges, so results are correct in all modes, and
also if a lock gets lost. Conflicts that no lock has avoided surface as error 1213.
For that, rows read `FOR UPDATE` count as written by a transaction that writes anything: a
row can stand for data elsewhere.

Each session chooses with `fundb_lock_mode` how it locks:

| Mode | A statement that wants a row which another transaction has changed | Costs |
|---|---|---|
| `OPTIMISTIC` | goes on. The second transaction to commit gets error 1213 | nothing |
| `LOCAL` | waits if the other transaction runs on the same server; else as `OPTIMISTIC` | memory only |
| `PESSIMISTIC`, the default | waits wherever the other transaction runs, as with InnoDB. Without `-peer-listen`, it works like `LOCAL` | messages between servers, sent while the rows are being read |

All modes can be used at the same time, but a transaction waits only for those that
lock too: one that is `OPTIMISTIC` can make others fail.

Locked are rows and, when a statement adds them, entries of unique indexes. So of two transactions that insert
the same key, the second waits at its `INSERT` and then gets error 1062, or succeeds if the first rolls back.

A transaction that has waited holds a read version from before the other's
commit, and could no longer commit itself. It therefore moves on:

1. What it has read so far for writing is checked by a FoundationDB transaction
   that has the same read conflicts and no data. If that commits, the reads are
   still valid at its commit version.
2. A new FoundationDB transaction starts just before that version, with the earlier writes
   and read conflicts, and the waiting statement runs again there.
3. Plain `SELECT`s stay in the old transaction, which also receives later writes,
   so they see the original snapshot plus the transaction's own changes.

The same happens without waiting if a row was changed since the transaction
began. A server knows this from the commit versions of its own recent writes.
Nothing tells it about rows that were added or removed. So if a statement in a transaction fails,
for example because of a duplicate key, or finds no row to change or lock, FunDB
asks FoundationDB whether what it has read is up to date, and runs it again if not.
That takes one more round trip, also for `SELECT ... FOR SHARE`, which takes no row locks.

A wait that would close a circle ends at once with error 1213. Other waits end
after 50 seconds with error 1205, MySQL's default. There are no gap locks: rows
appearing in a range that was read for writing cause error 1213 at commit.

`SKIP LOCKED` leaves out rows that are locked in a way the session's mode can see, and the transaction then
does not depend on the range it searched, so that several workers can take jobs from a
table without conflicts. Foreign key checks take no row locks: if one transaction adds a
child while another deletes its parent, the second to commit gets error 1213. An `INSERT` of many rows looks for all their
parents at the same time, unless the table has triggers or refers to itself.

`LOCK TABLES` and the list of connections are kept per FunDB server. `GET_LOCK()`
locks are keys in FoundationDB with a lease of 10 seconds that the holder renews, so
they work across servers and end if a server dies.

Here two transactions update the same row, as in TPC-C:

```mermaid
sequenceDiagram
  participant A as Transaction A
  participant L as Row locks of the server
  participant B as Transaction B
  participant F as FoundationDB
  A->>F: read version 100
  B->>F: read version 100
  A->>L: lock district 5
  B->>L: lock district 5
  Note over B: waits
  A->>F: commit, becomes version 120
  A->>L: release, remember 120 for the row
  L-->>B: granted, but the row is newer than 100
  B->>F: commit only the read conflicts so far
  F-->>B: valid at version 130
  Note over B: new transaction at 129 with the earlier writes
  B->>F: read district 5 again, update, commit
```

The version of the last change is kept in a table of about a million slots that rows share by
their hash. Two rows in one slot cost an unnecessary move to a newer version and nothing else.

### Locks among servers

For `PESSIMISTIC`, servers started with `-peer-listen` know each other. Each writes its address and a random token
to FoundationDB and renews that entry every second. There is no server with a special role, and nothing to elect:

* Every row lock belongs to one server. Its key is hashed with the id of each server, and the highest result wins.
  When a server comes or goes, only its own share of the locks moves.
* A transaction asks the owner for the lock. The answer also has the version of the row's last change.
  At the end the transaction tells the owners, without waiting for them.
* Questions about many rows go out together, one message per server, and at the same time as the reads of these rows. This is safe because a
  read returns the data as of the transaction's read version, whenever it arrives: if the row has changed since, the answer about
  the lock says so, and the statement runs again. Only locks that somebody else has are asked for a second time, one by one, to wait for them.
* A transaction that waits looks for a circle after about 5 times as long as looking takes, which the
  servers measure. The one that closes the circle finds it, and tells the one that has to give up to look too. Its server follows who waits for whom, from server
  to server. All servers with a part in the circle pick the same transaction, which gets error 1213.
* If a server cannot be reached, transactions go on without its locks. If it ends, the others drop the locks
  of its transactions when the connection breaks.

Servers compare tokens when they connect, so only one that can read the keyspace can take part. Rows are named by a hash,
so messages do not show keys. They are not encrypted.

Locks end with the transaction, not with FoundationDB's 5 seconds. A client that stays idle in a transaction
keeps others waiting, although it can no longer commit unless [long transactions](#long-transactions) are on.

### Long transactions

With `fundb_long_transactions = ON`, transactions and single queries can last longer than 5 seconds. It is off by default, because every write then costs more. How to use it is in the
[operations guide](operations.md#long-transactions).

FoundationDB forgets old versions after 5 seconds, so FunDB keeps the old values itself.

| Key | Content |
|---|---|
| `(ks, "o", "l")` | the setting, JSON: on or off, how much history there can be |
| `(ks, "q", "h", part, key..., version)` | the value that a key had before this commit, or that there was none |
| `(ks, "q", "s")` | the version since which the history has everything |
| `(ks, "q", "l", server)` | the oldest version that transactions on this server still read |

**Writing.** At commit, a transaction reads the present value of each key it changes, and adds it to the history with the version of the commit, which FoundationDB fills in. This is for rows, the parts of
long rows and index entries. Row counts, AUTO_INCREMENT, temporary tables and what an online `ALTER TABLE` is still building have no history.

**Reading.** For the first seconds a transaction reads as always, so short ones pay next to nothing for reads. After that (`internal/fdb/past.go`), its version stays what it was, and each read asks for two things at one newer version: the present data,
and what the history has for these keys since the transaction's version. The first old value after that version is what the transaction has to see; a key without one has not changed. Ranges are merged in the same way. So the state is exactly
that of the snapshot, however old it is, and what has not changed is read only once. The newer version is replaced by the next one every few seconds.

**Changing data.** Before an old transaction locks, changes or commits, it moves to a new read version, as transactions also do [when they wait for a lock](#locks-among-servers). That is right only if nobody has changed what it relies on. FoundationDB can tell for 5 seconds; for more, FunDB looks into the
history, where every change is. The result is the same as in a short transaction: error 1213 after a conflict.

**The history is divided into parts** of about one minute by version. A server tells every few seconds what its oldest transaction reads. Parts that nobody needs are cleared with one range, whatever their size. If a server
dies, its word counts for another minute. When the history reaches its limit, its oldest parts go, and transactions that need them end with error 1213.

**Definitions** of tables have no history. If a table was altered or dropped after the start of the transaction, the next statement that uses it fails with error 1412, as in InnoDB.

### Large transactions

FoundationDB commits 10 MB at most at once. With `fundb_large_transactions = ON` a transaction may change more, and still all of it appears at one moment, or nothing. How to use it is in the
[operations guide](operations.md#large-transactions).

A transaction keeps its changes in the memory of its server until `COMMIT`, as short ones do. What fits into one transaction of FoundationDB is committed by one, as always. For more, the server takes these steps (`internal/store/large.go`):

1. **Store the changes aside**, under keys of their own that nobody reads, in many small transactions at the same time. Rows with a `VECTOR` index get their clusters before that. If the binary log is on, its events are stored in the same way, in parts of 90 kB.
2. **Check** that nobody has changed what the transaction relies on. The history of [long transactions](#long-transactions) tells, therefore these have to be on. The check runs while others go on writing, and is repeated for
   what was committed during the previous one, until little is left. Vectors whose cluster was split meanwhile get a new one.
3. **Mark** the tables in the catalog. Others who are about to commit something to them now wait. The last check is short.
4. **Commit.** One small transaction changes the mark to "committed". It also writes the one entry of the binary log, which refers to the events stored before. From this moment all servers see all of the changes: a server that reads one of these tables puts the changes stored aside over what is in their usual place, row by row and
   index entry by index entry. Others write again.
5. **Move the changes** to their usual place, in the background and in small transactions. A row that somebody changes meanwhile is newer and stays as it is. When everything has moved, the mark goes.

| Key | Content |
|---|---|
| `(ks, "u", "p")` | the marks: which transactions, their tables, and whether they have committed. Part of the definitions that every statement compares |
| `(ks, "u", "d", id, key)` | the new value of a key, or that it is gone |
| `(ks, "u", "b", id)`, `(ks, "u", "s", id)` | that the transaction may go on; signs of life of its server |
| `(ks, "u", "f", table)` | the version at which the last one has changed a table |

**When a server dies** before step 4, nothing has happened, and another server removes what was stored aside. After it, another server goes on with moving. The client gets the usual answer to a lost connection during `COMMIT`.

**Older transactions** go on seeing the state from before, by means of the history.

**Reading while changes move.** A change is either aside or in its usual place, and moving leaves no history of that. A read that lasts for more than some seconds goes on at newer versions of FoundationDB, and it reads both places. Therefore
it never reads the usual place at an older version than the changes aside (`internal/fdb/over.go`): a row that was moved in between would be in neither.

**The speed of moving** follows its effect, as for [other work in the background](#snapshots-and-branches): it slows down when reads take longer than without it. If somebody waits for the end, such as an `ALTER TABLE` or the next large transaction on the same table, they
help, at full speed.

### Prepared XA transactions

After [`XA PREPARE`](operations.md#xa-transactions) a transaction has to be able to commit for any length of time, although a transaction of FoundationDB lives for 5 seconds. So FunDB stores it and protects by itself what it relies on (`internal/store/prepared.go`, `preparedlocks.go`).

**Prepare** is one transaction of FoundationDB. It has the read conflicts of the XA transaction, so it fails if somebody has changed what was read, exactly as `COMMIT` would. Instead of the changes it writes a record with them, and the locks: the keys of changed rows and index entries and of rows
read `FOR UPDATE` are exclusive; what `SERIALIZABLE`, foreign keys and `FOR SHARE` rely on is shared. Unique keys need nothing special, since the entry is one of the keys.

**Others** meet the locks in two ways:

* Each server has all of them in memory. At the end of a statement that writes or locks, it reads the list of events since the last time, one short range that is mostly empty, and looks whether one of its keys is locked. If so, the statement waits, as for any row lock, and then runs again.
* A transaction may be prepared between that look and the commit of the other. For this case each lock is also a write conflict on a shadow of the key, `(ks, "t", "c", key)`, and those who commit have a read conflict on the shadows of what they change. No such key is ever stored. FoundationDB then lets
  only one of the two succeed, and the other starts over.

**Commit** is an ordinary transaction that applies the record and removes it with its locks, at once. The counts of rows, the [history](#long-transactions) and the binary log get what any transaction gives them. A large one takes the [steps of large transactions](#large-transactions).

**Definitions.** The record names tables by id. `ALTER TABLE`, `DROP TABLE` and the like wait until no prepared transaction uses their table. If there is always one, they announce themselves: for half a second in every five, new ones for that table have to wait.

**What it costs others.** Whether XA is in use is a mark in the definitions, which every statement compares anyway. Without the mark nothing of all this happens. The first `XA START` sets it, in the way of an `ALTER TABLE`: transactions that began without it cannot commit. After 10 minutes without use a server removes it.

Processor time of the FunDB server for one transaction that changes a row and adds one, and for a point select, 8 connections, 12/31/2026. The servers ran at the same time on one machine that had other work, so times say more than transactions per second:

| | Before there was XA | XA not in use | In use | 1,000 prepared |
|---|---:|---:|---:|---:|
| Ordinary transaction | 1.44 ms | 1.43 ms | 1.75 ms | 1.9 to 2.2 ms |
| `XA COMMIT ... ONE PHASE` | | | 2.3 ms | 2.5 to 2.8 ms |
| `XA PREPARE`, then `XA COMMIT` | | | 5.3 ms | 5.5 to 5.8 ms |
| Point select | 0.48 ms | 0.48 ms | 0.51 ms | 0.49 ms |

The first two columns are from other runs than the last two, in which the version without XA needed 1.54 ms and 0.52 ms. So an ordinary transaction costs an eighth more while XA is in use. An XA transaction in two phases takes three times as long as an ordinary one, because it is two
transactions of FoundationDB and has more statements. MySQL 9.7 reached between a quarter and a fifth of its ordinary transactions with it, on the same machine. `bench/xa` is the program.

| Key | Content |
|---|---|
| `(ks, "t", "o")`, `(ks, "t", "u")` | the mark, and when XA was used last |
| `(ks, "t", "x", global part, branch)` | the id of a prepared transaction; the format does not tell them apart, as in MySQL |
| `(ks, "t", "p", id)` | its record: XID, user, time, tables, sizes |
| `(ks, "t", "d", id, n)`, `(ks, "t", "l", id, n)` | parts of its changes and of its locks |
| `(ks, "t", "t", table, id)` | which tables it uses |
| `(ks, "t", "e", version)` | event: something was prepared or finished |
| `(ks, "t", "b", id)` | that a transaction whose parts are being stored may go on |

More than 20,000 changed keys do not get a lock each: neighbours are locked together with the gap between them.


## Queries

Expressions are type-checked and compiled to Go closures. A `SELECT` becomes a
query block: its tables in the order they are read, a primary key or index range
for each, and every condition attached to the first point where it can be checked.

How a block runs:

1. Conditions that read no table are checked first; if one is false, nothing is read.
2. The first table is read along its primary key or an index.
3. Each further table is joined by one of the methods below, for up to 128 rows at a time.
4. Conditions with subqueries that depend on the row come last, many rows at once, because each of them waits
   for reads of its own. If fewer rows are expected before one of the joins than at the end, they are checked there:
   `DELETE k FROM k JOIN p ON ... WHERE NOT EXISTS (SELECT 1 FROM x WHERE x.p = p.id)` looks for `x` before it reads `k`.
5. Rows are grouped, sorted and cut to `LIMIT` in memory, unless the order of an index already does that.

Joins look rows up through an index, with the reads for 128 rows in flight
at once, or read a table once and join it by hash. `LIMIT`, `MIN` and `MAX` stop reading early if an index has the right order.

`ONLY_FULL_GROUP_BY` follows functional
dependencies through keys, equalities, views and generated columns, as MySQL does.

### Subqueries

There are five ways to run one, and the planner chooses by cost:

| Way | When |
|---|---|
| Once, result kept | the subquery does not depend on the outer row |
| As a hash table | `IN` with many rows to test |
| As a join | `IN` and `EXISTS` with few different values |
| For all outer values at once | correlated subqueries with equalities, many outer rows |
| Per row, results remembered | other correlated subqueries |

* **`IN` and `EXISTS` can be joins.** The planner may compute the different values
  that the subquery finds and join them like a table, at any place in the order. A
  `DELETE ... WHERE id IN (SELECT ...)` then reads and locks only the rows it needs.
  The other ways, a hash table or a subquery per row, stay in use where they cost less.
* **Results of subqueries are remembered** for the outer values they were computed for,
  as PostgreSQL's Memoize does for joins, unless values hardly ever repeat.

Views are merged into the query where MySQL would merge them, and computed first
otherwise. Derived tables are blocks of their own, into which conditions of the outer query are moved, so that they
can use an index there. The same goes for every member of a `UNION`, `INTERSECT` or `EXCEPT` whose column has the type of the
result, and a member that has a constant there, like `SELECT 'lift' AS kind, ...`, is not read at all if the constant does not match.
A `WITH` is computed as it is written, once for all its uses; a condition that is
to use an index belongs inside it.

`SHOW` and `information_schema` are lists computed from the catalog, which the
same executor filters and sorts. Row counts and sizes in them are FoundationDB's
estimates, as are the row counts of `EXPLAIN`.

## The optimizer

The optimizer does not imitate MySQL's. What makes a query slow is different here: there is no buffer pool
and there are no pages, but every read is a request over the network, and hundreds of
them can be under way at once.

### Where estimates come from

Statistics are a sample of each table's rows, which a server reads in
a few milliseconds when it first needs it and again when the table has changed.
The planner evaluates the conditions of the query on the sampled rows,
so conditions that depend on each other, `LIKE` and expressions are estimated as well as
simple ones. Row counts come from FoundationDB. Nobody has to run `ANALYZE`.

A sample has about 1,000 rows. Tables below 2 MB are read completely, for others 16 places are
chosen at keys that FoundationDB names, and neighbours are read there. For each index the sample also tells how many different
values its first one, two, ... columns have, and for values with many rows FunDB asks FoundationDB how large
their ranges are.

While a table is used, its sample is compared every 5 seconds with the number of rows this server has changed and with
the size that FoundationDB reports. If either has moved by about a fifth, a new sample is taken in the background; after
changes to more than half of the rows the next query waits for it. `ANALYZE TABLE` makes the next query take one. The
sample is per server and never stored, so writes have nothing to maintain.

### What things cost

Costs are microseconds, measured with small rows (`optimize.go`):

| Work | Cost |
|---|---:|
| A round trip that everything after it waits for | 300 |
| One more range read among others that are under way | 18 |
| One more row by its key, likewise | 11 |
| A row that a range read returns | 0.8, and 0.005 per byte |
| Putting a row into a hash table, looking one up | 0.5, 0.4 |

So a row found through an index costs as much as about a dozen that a scan returns, and one wait as much
as a scan of several hundred rows.

Costs are times on all cores. Large scans get about 8 times faster with 16 cores,
single lookups only about twice, because they keep FoundationDB's client busy. So
large joins scan and hash where a single core would have used an index.
A query below 3 ms runs on one core.

### Join order and join methods

The join order is found by dynamic programming over sets of tables, keeping the
best 128 plans of each size. Conditions that follow from others
(`a = b AND b = c`) are added first. `STRAIGHT_JOIN` fixes the order.

For each table and each set of tables before it there are these ways to join, and the cheapest is kept:

* look rows up through the primary key or an index, 128 of them on their way at any time
* read the table once and match rows by hash
* look up, but be ready to change to the hash join

An `OR` can use a key for each of its parts: `a = 1 OR b = 2` reads the entries of both indexes and leaves out rows that it has had. Conditions that follow from an equality count too, so in a join with `x.id = y.id`,
`x.id = 1 OR y.parent = 1` finds the rows of `y` through its primary key and an index on `parent`. All conditions are checked again on the rows. `EXPLAIN` shows `index_merge`. What is not there is the reverse, several indexes for an `AND`.

`IS NULL` and `<=>` are looked up in an index like `=`, except in a unique one, whose entries for NULL have another form.

### When estimates are wrong

Plans change while they run. If a join has looked up so many rows that reading the
whole table would have cost no more, it reads the table and goes on with a
hash join. So a wrong estimate of this kind costs at most about twice the time. The reverse exists too: a hash join
looks the rows up instead if only a few come to be matched. `EXPLAIN ANALYZE` tells what happened. A subquery
that refers to the outer query changes in the same way from running per row
to computing the result for all values at once.

### Keeping plans

A plan is made with the cached catalog. The catalog version arrives with the
first data, and the statement starts over if it does not match. A prepared statement keeps its plan until the catalog,
the rights of the account, the types of the parameters or the samples change; a plan for text sent as a query is used once.

### Sources

* A sample instead of histograms: Leis et al.,
  [Cardinality Estimation Done Right](https://www.cidrdb.org/cidr2017/papers/p9-leis-cidr17.pdf), CIDR 2017
* Queries cut along the key space, batches of lookups for joins, and starting over
  invisibly: [Spanner: Becoming a SQL System](https://research.google/pubs/spanner-becoming-a-sql-system/), SIGMOD 2017
* Costs that include where data is:
  [CockroachDB](https://www.cockroachlabs.com/docs/v24.1/cost-based-optimizer) and
  [YugabyteDB](https://www.yugabyte.com/blog/yugabytedb-cost-based-optimizer/), whose batched nested loops are
  close to FunDB's lookups
* Two-phase aggregation: [TiDB's MPP mode](https://docs.pingcap.com/tidb/dev/explain-mpp/)
* Remembering results per outer value: PostgreSQL's
  [Memoize](https://www.postgresql.org/docs/current/runtime-config-query.html#GUC-ENABLE-MEMOIZE)

## Parallel execution

All cores work on one query if it costs more than a few milliseconds. The first
table is cut into pieces of about the same size at keys that FoundationDB names, and
many are read at once, so all storage servers work at the same time. Workers read the same version of the data,
join, filter and aggregate their piece, and share hash tables. The results are put
together in the order of the pieces, so they are the same as with one worker.
This happens within one FunDB server; several servers do not work on one query.

```mermaid
flowchart LR
  subgraph q [One query, one read version]
    K["Split the first table at keys<br/>from the statistics"] --> P1 & P2 & P3 & P4
    P1["worker: read a piece,<br/>join, filter, aggregate"] --> G
    P2["worker"] --> G
    P3["worker"] --> G
    P4["worker"] --> G
    G["Put results together<br/>in the order of the pieces"]
    H[("Shared hash tables")] -.-> P1 & P2 & P3 & P4
  end
  S1[(Storage server)] --> P1 & P2
  S2[(Storage server)] --> P3 & P4
```

* There are 4 pieces per core, so that uneven pieces even out, and twice as many workers as cores,
  because workers also wait.
* If the first table is too small to split, tables are joined until there are enough rows to
  share out.
* With several FoundationDB client threads, workers read through all of them at the same version. This matters:
  one client thread can receive less than the storage servers can send.
* Every worker can read everything, so rows never move between workers. Databases whose nodes own
  the data need such exchanges; FunDB would need them only if several servers worked on one query.

These run on one core: queries that lock rows, queries that can stop early at a `LIMIT` because an index has the
right order, subqueries that run per row, and expressions whose order matters, such as stored functions, except deterministic ones in [JavaScript](#javascript), and `@a := @a + 1`.
A transaction that has changed something reads through one client thread, because only that one sees the changes.

### Measuring plans

`EXPLAIN` describes the plan that would run, from the same objects that run it (`plantree.go`), and both formats are written from that one description. `EXPLAIN ANALYZE` plans the statement with a place for
measurements at each step (`measure.go`). A statement without `ANALYZE` has none of these places, and what is left is a comparison with nil per step or batch of rows.

Each goroutine that works on a block has a clock. At the end of a step it takes the time since the last reading and gives it to that step, so every moment belongs to one step and none counts twice. The time of
a step in the output is the sum of its own and of those below it. Workers of a [parallel](#parallel-execution) query measure for themselves. Together they take longer than what passes, so the time that the statement has waited for them is
divided among the steps in the ratio of what they have measured. The clock is read twice for each row, which is most of what measuring costs:

| Query on a table of 200,000 rows, one client | Plain | `EXPLAIN ANALYZE` |
|---|---:|---:|
| Row by primary key | 0.8 ms | 2.4 ms |
| Sum of 1,000 rows by primary key | 2.0 ms | 4.3 ms |
| All rows with a condition, parallel | 59 ms | 66 ms |
| The same on one core | 117 ms | 139 ms |
| Hash join and `GROUP BY` of all rows | 70 ms | 81 ms |
| Join of 4,000 rows | 69 ms | 74 ms |
| 200 runs of a correlated subquery | 758 ms | 751 ms |

These are medians on a machine that others used too, so differences of a few percent mean nothing. About 1.5 ms of each are planning, which a repeated statement does without, and writing the tree.
Without `ANALYZE`, sysbench's updates needed as much processor time per query as before these measurements existed, and its point selects and read-only mix 1 to 2% more, which is about how much two copies of the same program differ.

## Full-text search

A `FULLTEXT` index has one entry for each different word of a row (`text.go`). The key is the word, as its collation weights, followed by the
primary key. The value tells how often the word is in the row, and at which places, as differences of a byte or two each.
The entries are written in the transaction of the row, so a search always fits the rows. Two transactions that write different rows never conflict
over a word, however common it is, because each has its own entry. There is no statistic of a word that writers would have to share.

```mermaid
flowchart LR
  Q["MATCH (title, body)<br/>AGAINST ('+fox -dog &quot;red hat&quot;')"] --> P["Parse it<br/>into words, phrases, brackets"]
  P --> R1["entries of <i>fox</i>"] & R2["entries of <i>dog</i>"] & R3["entries of <i>red</i>, <i>hat</i>"]
  R1 & R2 & R3 --> C["Combine the lists,<br/>which have the same order;<br/>compute the ranks"]
  C --> W["Read the rows: by key,<br/>or a scan if there are many"]
```

A search (`textquery.go`, `textsearch.go`) reads the entries of all its words at the same time. A long list is cut at keys that FoundationDB
names and read in pieces from all storage servers at once. The lists are sorted by primary key, so combining them takes one pass;
where one is much shorter it skips through the longer one. Phrases compare places. Only a phrase with a stopword or a short word in it has to look into the
text, since the index does not have those.

The rank of a row is that of InnoDB: for each word, how often the row has it times the square of log10(rows of the table / rows with the word).
Both numbers are known after the read, the first from the [row count](#row-counts).

`MATCH` is a number for a row, and `WHERE MATCH ...` is also a way to read the table, which the optimizer (`search.go`) weighs against others by the size of the
lists. When the search has run, FunDB knows how many rows there are and chooses how to fetch them: none if the
primary key is all that is needed, by key on several cores, or a parallel scan of the table that picks them out if that is
faster. Without `ORDER BY`, the most relevant ones come first; `ORDER BY MATCH ... DESC LIMIT 10` reads 10 rows.

Rules for words are InnoDB's: letters, digits and `_`, 3 to 84 characters, and 36 stopwords, unless the index was created with
`innodb_ft_enable_stopword = OFF`. `WITH PARSER ngram` takes every two neighbouring characters as a word. Boolean mode knows all operators.

### Speed

200,000 texts of 30 words on average, with common and rare ones, on one machine with 16 cores that ran FunDB, FoundationDB and MySQL.
Milliseconds, the average of 10 runs:

| | Rows found | MySQL 9.7.4 | FunDB |
|---|---:|---:|---:|
| `COUNT(*)`, one word | 1,693 | 3 | 3 |
| `COUNT(*)`, a common word | 62,677 | 22 | 19 |
| Two words, both required | | 3 | 2 |
| The 10 best rows for a word | 1,693 | 6 | 4 |
| The 10 best rows for three common words | | 369 | 88 |
| `SUM` of another column over the rows with a common word | 62,677 | 120 | 59 |
| `COUNT(*)`, a phrase of two common words | 696 | 50 | 31 |
| Loading the texts with the index, 8 connections | 200,000 | 2,225 | 5,711 |
| Building the index | 200,000 | 2,654 | 8,373 |

> The measurements were made and written down by an AI assistant and only spot-checked by a person. They may contain mistakes.

### Differences from InnoDB

* A search sees the changes of its own transaction. InnoDB sees them after the commit.
* FunDB finds these rows, which MySQL 9.7.4 misses: for a word with `*` that comes after a phrase, for some phrases of common words
  (195 of 696 rows in the table above), and with accent-sensitive collations for words with `*`.
* If a query names a word twice, InnoDB counts its rows twice, and the rank changes. FunDB does not.
* `word*` counts all words that begin so for the rank, InnoDB just one of them. `~word` always lowers the rank; in InnoDB that depends on what comes before.
* `WITH QUERY EXPANSION` takes the words of the 20 best rows.
* `MATCH` needs a table with an index on exactly these columns, so not a view or a derived table.
* There are no stopwords of your own, no other parsers, and none of the `INNODB_FT_` tables of `information_schema`.

## Vector search

```sql
CREATE TABLE docs (id INT PRIMARY KEY, body TEXT, v VECTOR(768) NOT NULL, VECTOR INDEX (v) DISTANCE=cosine);
SELECT id, body FROM docs ORDER BY DISTANCE(v, TO_VECTOR('[0.1, ...]'), 'COSINE') LIMIT 10;
```

Vector indexes are mostly graphs (HNSW), through which a search walks from neighbour to neighbour. In a distributed database each step is a request over the
network that has to wait for the one before, and each new row changes the lists of its neighbours, so that writers conflict. FunDB therefore has the other
family, clusters, as in [SPANN](https://arxiv.org/abs/2111.08566) and [SPFresh](https://arxiv.org/abs/2410.14452). A search has two steps, whatever the size of the table:

```mermaid
flowchart LR
  Q["the vector<br/>of the query"] --> C["Compare it with the centres<br/>of all clusters, in memory"]
  C --> E["Read the nearest clusters<br/>at the same time: 1 bit<br/>per dimension and row"]
  E --> R["Read the rows that can be<br/>among the nearest,<br/>compute exact distances"]
```

* **Clusters.** An index divides the rows into groups of up to 512 vectors that are near each other. Every server keeps the centres in memory, about 10 bytes per row
  of the table with 768 dimensions. A transaction reads one key to know that its list is right.
* **Codes.** In a cluster, a row has a code of one bit per dimension and three numbers ([RaBitQ](https://arxiv.org/abs/2405.12497)): 108 bytes instead of 3,072. They give the distance with a known error, so
  FunDB reads only those rows that can be among the nearest. What it returns and sorts by is always computed from the vector in the row.
* **Writing.** The entry of a row is written with the row, so a search sees all that is committed, and what its own transaction has done. Transactions that write different rows never
  conflict over the index.
* **Growing.** A cluster that has become too large is divided in the background: new clusters open and the rows move there in small transactions, while
  reading and writing go on. If the server stops, another one continues. An index can begin empty; it needs no training.

**How far to look.** The nearest rows can be in several clusters, and an approximate search does not look at all of them. `fundb_vector_recall` says which part of the
nearest rows it should find, 0.95 if you do not change it. How many clusters that takes differs a lot between collections of vectors, so there is no number of clusters to set.
FunDB looks at how far away the rows are that it has found and how fast their number grows with the distance. It also learns: at most a twentieth of the reading goes into repeating searches
in the background, farther than necessary, to see where the nearest rows were. With `SET fundb_vector_recall = 1` a search uses the error of the codes to prove that no nearer row is missing. That
is slower than an approximate search, but much faster than reading the table.

**Conditions.** `WHERE` can be combined with a search. The rows are checked in the order of their distance until there are enough. If only few rows match, the optimizer
prefers another index and sorts; `FORCE INDEX` and `IGNORE INDEX` overrule it. `EXPLAIN` shows "Using vector index". A query uses the index if it has
`ORDER BY` the distance between the column and a value, ascending, a `LIMIT`, and the distance of the index: a `cosine` index does not help `EUCLIDEAN`.

### Speed

Public collections of vectors with their true neighbours: SIFT (images, 128 dimensions, Euclidean) and GloVe (words, 100 dimensions, cosine). `LIMIT 10`, 1,000 different searches. One machine with 16 cores ran
FunDB, FoundationDB with 4 storage servers, and the client, [`bench/vectors`](../bench/vectors):

| Rows | `fundb_vector_recall` | Part of the 10 nearest that was found | One client, median | 16 clients |
|---|---:|---:|---:|---:|
| SIFT, 100,000 | 0.9 | 0.915 | 3.9 ms | 752 per second |
| | 0.95 | 0.947 | 4.5 ms | 627 |
| | 0.99 | 0.988 | 6.6 ms | 447 |
| | 1 | 1.000 | 29 ms | 49 |
| | without index | 1.000 | 281 ms | 15 |
| SIFT, 1,000,000 | 0.9 | 0.889 | 6.4 ms | 450 |
| | 0.95 | 0.922 | 7.3 ms | 364 |
| | 0.99 | 0.982 | 11.0 ms | 201 |
| | without index | | ends after 5 seconds | |
| GloVe, 100,000 | 0.9 | 0.893 | | 191 |
| | 0.95 | 0.944 | | 189 |
| | 0.99 | 0.981 | | 122 |

So the setting is a goal that the result comes near to, not a promise; with a million rows it was up to 3 points below. Loading SIFT with the index took 26,000 rows per second, building the index later 25,000, loading
without an index 80,000. Conditions cost little as long as many rows match: with one that a tenth of the rows meet, a search took 8.3 ms.

> The measurements were made and written down by an AI assistant and only spot-checked by a person. They may contain mistakes.

### Differences from other databases

* MySQL 9.7 has the type and `STRING_TO_VECTOR`, but neither distances nor indexes in the community edition. FunDB adds `DISTANCE(a, b, metric)`, also called `VECTOR_DISTANCE`, with
  `EUCLIDEAN`, `EUCLIDEAN_SQUARED`, `COSINE`, `DOT` and `MANHATTAN`. The first three can use an index.
* The functions of MariaDB, `VEC_DISTANCE_EUCLIDEAN`, `VEC_DISTANCE_COSINE`, `VEC_FromText` and so on, work in all modes, and so does its syntax for indexes. `M` and `ef_construction` belong to graphs: FunDB checks and ignores them.
* A table can have several vector indexes. The column of one can be NULL; such rows are not in it.
* A vector has up to 16,383 dimensions.

## Spatial data

[Spatial data](spatial.md) describes what there is. The calculations are in the package `internal/geo`, which knows nothing of SQL: it reads and writes the bytes of a geometry, measures, compares and combines shapes. On a
plane it uses [simplefeatures](https://github.com/peterstace/simplefeatures), a port of JTS, for combining shapes, and on the globe
[geodesic](https://github.com/tidwall/geodesic) for distances along the ellipsoid. `internal/geo/srs` has the reference systems and the projections between them.

**The index.** InnoDB has R-trees. In a distributed database a tree has nodes that all writers change, and each step down is a request that waits for the one before. FunDB
therefore gives each row one key in a sorted list, by [XZ-ordering](https://doi.org/10.1007/3-540-48482-5_7): the world is divided into four squares, these again, and so on, 52 times. A shape belongs to the
smallest square that holds the lower left corner of its box and, made twice as wide and high, all of the box. The key is the path to that square:

```
prefix of the index, 0x01, path of the square (13 bytes), its size (1 byte), primary key -> box
prefix of the index, 0x02, size -> nothing
```

* **Writing** a row changes only its own key, so writers never conflict over the index. Rows that are near each other are mostly near each other in the list.
* **Searching** turns the box of the search into about 8 ranges of keys, which are read at the same time. The boxes in the values sort out what does not touch it. For the rest the row is read, and the condition itself is calculated.
* **The second kind of key** tells which sizes of squares there are. A table that has only points has no large squares, and a search does not look for them. These keys are written once per size and never removed.
* **The globe.** Squares are of degrees. The box of a shape in a geographic system takes into account that its edges are shortest lines, that it can contain a pole, and that it can cross the 180th degree of longitude.
* **A plane** has no end. Its middle, 67 million units wide, is divided evenly, and what is outside by the logarithm of the coordinates.
* **The nearest rows.** FunDB looks at a square around the point, whose size it guesses from the distances of the rows in its sample of the table, and makes it larger until enough rows are nearer than its border. So it knows that no nearer row is missing.
* **Joins.** For each row of one table, its box searches the index of the other one; many such searches run at the same time.
* Shapes that are empty, and those with coordinates that are not on the globe, have a key at the end, where searches do not look.

An index on a column in one transaction with the row is as up to date as any other index, and it is built online as they are. The axis and the flattening of the ellipsoid are part of the definition of the index, so that
writing a row needs no look at the reference systems.

## Exports

[`INTO OUTFILE`](operations.md#exporting-data) is a clause that TiDB's parser does not know well enough. FunDB cuts it out, and the rest is planned as any query. Instead of a result, rows go to a writer (`internal/export`):

```mermaid
flowchart LR
  P["workers read pieces<br/>of the first table"] --> M["rows in order"] --> F["format: text, CSV,<br/>Parquet, DuckDB"]
  F --> C["compress blocks<br/>on several cores"] --> T["a file, or parts<br/>of an S3 upload"]
```

* **Rows are not collected.** Pieces of the table are about 1 MB here, or less if `-memory` is small, and not a share of the table as for other parallel queries, and as many are read ahead as there are workers. The writer holds up to two row groups of Parquet, which end at a million rows,
  128 MB or a 16th of `-memory`, and the parts of an upload that are under way. A slow destination slows the reading down.
* **Files appear at the end.** The statement can run again after a conflict, as any other; then the files begin again. Only when it is certain that it has succeeded are the uploads completed, one request per file, and then the manifest. If one of them
  fails, the files before it are deleted. That is not atomic: somebody who lists the bucket at this moment can see some of the files without the others. The manifest is there for that.
* **Compression in blocks.** gzip and zstd files are made of blocks of 1 MB, which are members or frames of their own. The formats allow that, and usual programs read them as one. They are compressed on several cores.
* **Parquet is written by FunDB itself**, since libraries for it bring many others along: plain or dictionary pages, chosen per column and row group, with checksums and the smallest and largest value of each column, by which readers skip row groups.
* **DuckDB is written by its own library**, loaded with `dlopen` at the first use. FunDB neither links to it nor contains it.
* **The client for S3 is small too**: requests with signature version 4 that includes a hash of the content, uploads in parts, `If-None-Match` so that two exports cannot overwrite each other. It follows no redirects.
  If the answer to the last request gets lost, it compares the checksum of what is there.

The places for S3 are data of the instance and not of a server, so all servers know them. Snapshots, branches and the binary log do not have them.

## Stored programs

Procedures, functions and triggers are parsed by FunDB, stored as text in the catalog and compiled when first
called. They run inside the server; each of their statements is planned like any other and
keeps its plan. A function or trigger belongs to the statement that called it: if that has to run again,
its effects on tables and variables are undone first. A result set of a procedure goes to the client at once.

A variable is a slot of the running program. A row has one slot per field, and an expression with the name of the row becomes `ROW(field, ...)` when it is
parsed, so that the rest of FunDB needs no type for rows. An [array](mariadb.md#sql_modeoracle) is a sorted list, whose bytes count as memory of the statement. Types taken from tables (`TYPE OF`, `%ROWTYPE`)
are looked up when the program is compiled; it is compiled again when they have changed. While a program is only created, such tables may be missing.

A package is two texts in the catalog, the specification and the body. Each session compiles them when it first uses the package, and holds
the package's variables; they are forgotten when the catalog has another version of either text.

For `sql_mode=ORACLE`, `oracle.go` changes the text of a statement before the parser sees it, for example `ROWNUM` to a function, `MINUS` to `EXCEPT` and `b.x(+)` to a mark,
and then the tree: marks become outer joins, `||` gets Oracle's place among the operators, and functions that differ get the names with which MariaDB
stores them, such as `substr_oracle`. Views, defaults and generated columns keep those names, so they work for sessions in other modes.

### JavaScript

[Routines in JavaScript](operations.md#javascript) run in [QuickJS-ng](https://github.com/quickjs-ng/quickjs), compiled to WebAssembly, which [wazero](https://github.com/tetratelabs/wazero) translates to machine code inside the server. Both are free (MIT, Apache 2.0) and need no C compiler.
The WebAssembly file is part of the program, 1.1 MB.

**Why this one.** The engine must not be able to harm the server, must stop when it is told to, must have a limit for its memory that the server can count, and should be fast. Measured on 12/31/2026, in microseconds per call on one core of a busy machine:

| | QuickJS in wazero | goja | QuickJS translated to Go (`modernc.org/quickjs`) |
|---|---:|---:|---:|
| `return a + 1` | 0.16 | 0.19 | 2.3 |
| a loop of 100,000 steps | 7,700 | 16,200 | 4,800 |
| recursion, `fib(20)` | 1,570 | 2,000 | 1,400 |
| three functions of strings | 10 | 8 | 8 |
| `JSON.parse` and `stringify` | 8 | 5 | 7 |
| Limit of memory | the instance's own | none | in the process |
| A mistake in the engine | stays in the instance | is one in Go | can overwrite memory of the server |

An engine in Go like goja shares the heap of the server, and nothing can say how much a script has of it, so one script could end the server. V8, which Percona Server has, needs C++ and a part of the process that is as large as FunDB.

**Contexts.** An instance has its own memory, beginning with 1.3 MB, and takes about a millisecond to make. A session keeps one per account with whose rights its scripts run, so accounts never see each other's `globalThis`. The first script of a process costs 0.1 to 0.5 seconds, for the translation.
Values go in and out as bytes in one buffer per call. The engine asks every some thousand steps whether to stop; loops within built-in functions of arrays and calculations with large integers count as well, for which QuickJS has a small patch.

**All cores.** Workers of a [parallel query](#parallel-execution) call deterministic functions in contexts of their own, which are dropped after the statement. Whether a query becomes parallel depends on its cost, so the server measures one of 16 calls and remembers the average for each routine.

**Speed** against Percona Server 9.7.4 on the same machine, 100,000 rows, seconds per query, median of 5 (12/31/2026, 16 cores, other work on them):

| For each row | FunDB, deterministic | FunDB, one core | Percona Server | The same in SQL, FunDB | The same in SQL, Percona Server |
|---|---:|---:|---:|---:|---:|
| `return a + 1` | 0.05 | 0.18 | 0.41 | 0.66 | 0.20 |
| three functions of strings | 0.06 | 0.36 | 0.57 | 1.10 | 0.31 |
| `JSON.parse` and `stringify` | 0.14 | 1.1 | 0.68 | | |
| a loop of 1,000 steps | 0.80 | over 5 | 2.2 | | |
| `fib(20)`, for 2,000 rows only | 0.66 | 3.3 | 0.15 | | |

Percona Server runs a query on one core. Calls are cheaper in FunDB, also than those of functions in SQL. Calculations take longer, because V8 compiles what runs often: `fib(20)` 20 times as long on one core.

**The binary log** has routines in a comment that only FunDB reads. MySQL parses the text of every statement that it applies, so a comment on its own would be an empty query, and a `DO 0` before it makes it a statement without effect. `*/` in the body gets a backslash, which is taken out again.

## Events

Definitions of events are part of the catalog like those of routines. What changes with each execution has keys of its own, so that executing does not make servers load their catalogs again:

| Key | Content |
|---|---|
| `(ks, "j", "q", due, id)` | queue: when an event is due next |
| `(ks, "j", "e", id)`, `(ks, "j", "h", id)` | the event's place in its schedule; counters and the last error |
| `(ks, "j", "r", id, token)` | an execution under way, and its server |
| `(ks, "j", "s", server)` | sign of life of a server that executes something |
| `(ks, "j", "o")`, `(ks, "j", "w")` | `event_scheduler`; a key that changes when something is due earlier than before |

**Once.** The queue is in the order of time, so one small range read finds what is due. The server that takes an event removes its entry, writes the one for the next time and the record of the execution, all in
one transaction. If two servers try, FoundationDB lets one commit, and the other finds the queue changed. Several events that are due go into one transaction.

**Dying servers.** Every transaction of the event's body reads the record of the execution, and fails if that is gone. The first one also marks it as started, in the same commit as its changes. So the record tells for certain whether
anything was changed. While a server executes something, it renews its sign of life every 5 seconds. Others notice when a sign has not changed for 15 seconds of *their* clock, so clocks need not agree. They remove
the record, and run the event again if it was not marked. A server that was only slow comes back to find the record gone, and can commit nothing more.

**Idle.** A server waits for the time of the first entry, or for FoundationDB to say that `"w"` has changed, which is one watch and no traffic. It looks once a minute in case that got lost. An instance without executions has no signs of life.

**Tenants.** A tenant that is not in memory has nobody to wait for its events. So the time of its first one is also in the operator's instance, `(ks, "z", "j", tenant)`, and servers wait for the first of all tenants in the same
way. When it comes, a server loads the tenant, which stays a minute after its last execution.

**Time.** The next time is computed from the last one it was due and not from when it ran, so there is no drift. An execution may begin before another one of the same event has ended, as in MySQL.

## Accounts and privileges

Accounts and their privileges are part of the catalog, one FoundationDB key each. That
has two effects. Checks are free: they are made when a statement is planned, a plan is
kept together with the rights it was made for, and a change of either makes
a new plan. And changes count at once on all servers, because each transaction
notices that the catalog has changed, see [above](#catalog-and-ddl).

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

On the network there are two separate borders. Clients authenticate to FunDB, with or without TLS.
FunDB is an ordinary client of FoundationDB, which has no users: whoever reaches its ports can read and
write everything. The [operations guide](operations.md#security) tells what to protect.

## Types and text

Text has one character set, utf8mb4, and five collations: `utf8mb4_0900_ai_ci`
(default), `utf8mb4_0900_as_ci`, `utf8mb4_0900_as_cs`, `utf8mb4_0900_bin` and
`utf8mb4_bin`. The weight tables come from
[Vitess](https://github.com/vitessio/vitess) and are MySQL's own. Names of similar
Unicode collations are accepted and mean the closest of these. New databases, tables and columns in `latin1` or `ascii`
become utf8mb4 with a warning (`storedAs` in `ddl.go`). `BINARY`, `VARBINARY`
and `BLOB` columns hold bytes and are compared as such.

Each value in memory is a `store.Value`: a kind, a number and a string. Expressions are compiled to Go closures
that take the current rows and return such a value; their types are found while planning, by MySQL's rules, because clients see
them in the result.

A `UUID`, `INET6` or `INET4` is a value with 16 or 4 bytes, in the order in which it is compared, so that keys and rows hold the same
(`internal/store/address.go`). The parser does not know these types. `rewrite` puts an `ENUM` with a marked name in their place, and
`cast_as_uuid(x)` for `CAST(x AS UUID)`; stored expressions keep that name and are shown as the cast. `internal/sql/address.go` has the rest: which types go
together, and the text or bytes that functions get.

`TIMESTAMP` values and defaults are stored in UTC and shown in the session's
`time_zone`.

## Row counts

Each table knows how many rows it has, so `SELECT COUNT(*) FROM t` does not read them. A transaction adds the
difference when it commits, with an operation of FoundationDB that does not conflict with others. It picks one of 16 keys, so
that they do not all write to one place. Tables from before there were counts get them with `ANALYZE TABLE`, while they stay in use.

## Replication

FunDB speaks MySQL's replication protocol on both sides. The [replication guide](replication.md) tells how to use it, this section how it
works. The aim of the design: FunDB servers keep nothing of their own, so losing one must neither lose a change nor apply it
twice, in either direction.

```
 MySQL, MariaDB ── binary log ──▶ one FunDB server ──▶ rows + position ─┐
                                  (others watch it)                     │ one transaction
                                                                        ▼
                                                                  FoundationDB
                                                                        ▲
 clients ─────────────────────────▶ any FunDB server ──▶ rows + log ────┘ one transaction
                                                                        │
 MySQL replicas ◀── binary log ─── any FunDB server ◀──── log entries ──┘
```

### From MySQL to FunDB

**Five records per channel** hold everything about it:

| Record | Written by | Content |
|---|---|---|
| source | `CHANGE REPLICATION SOURCE`, `START REPLICA`, `STOP REPLICA` | address, account, filters, whether it is to run |
| position | the server that applies, with each group of changes | GTIDs or file and position, rows of an unfinished transaction, the last error |
| claim | whoever takes the channel | the server's random name and an epoch that grows with every claim |
| status | the server that applies, every second | a beat, state, delay |
| beat | FoundationDB, with the status | the versionstamp of that commit |

**Taking over.** Every server looks at all channels once a second. A channel without a claim is taken at once. One with a claim is taken if its
beat has not changed for 6 seconds *by the watcher's own clock*, so the clocks of the servers need not agree. Claiming is a transaction, so
only one of several servers succeeds.

**A server that only seemed dead** is the difficult case: it was suspended, or cut off, and goes on later. Each transaction that
applies something reads the claim and writes the position. If another server has claimed the channel since, FoundationDB rejects the commit.

**Exactly once.** Rows and position commit together, so after a crash the next server reads the position and goes on behind it. If a commit ends without
an answer (FoundationDB's error 1021), the server reads the position again: it contains a counter that shows whether the commit took place.

**DDL** cannot be in the transaction that stores the position. So the position first notes that a statement has begun. A server that finds this note runs the
statement again and accepts errors such as "table exists" as proof that it was done before.

**Speed.** One worker applies all changes of a channel in order. It puts transactions that arrive together into one, up to 1 MB or 200 ms, requests all old rows at
once and commits them together. Transactions above 3 MB are applied in parts, and the position counts the rows that are done. Smaller ones are never cut: what has arrived of a transaction
waits for its end.

**The delay** follows from the commit times of what arrives, corrected by the difference of the clocks, which FunDB asks for when it connects. As long as a transaction waits or is applied, FunDB has
everything from before it. If nothing more arrives, it has everything up to now. As a slow network makes pauses, too, this takes a second of silence if what came last was old.

**Monitoring** reads the records, so any server can tell about a channel. Whether the server that has the claim still lives follows from the beat: FoundationDB's versions
grow by a million per second, so the present version minus that of the last report is its age, and needs neither clocks that agree nor a second look. The counters of transactions and rows are in the position,
which is written anyway.

### Copying the source

With `FUNDB_COPY_DATA = 1`, a channel copies the data before it replicates (`internal/sql/copier.go`). There is no snapshot that lasts as long as the copy:

1. FunDB notes the position in the source's log, then the list of tables, and creates them.
2. Each table is divided by its primary key into pieces of about 4 MB. Several connections read pieces at the same time, each with a short query. How many there are depends on what makes it faster, and on how long the source takes to answer a trivial query meanwhile.
3. Each piece shows its rows at another moment, but never at one before the noted position. Everything newer is in the log.
4. When all pieces are stored, FunDB notes the position again and applies the log from the first to the second one (`catchup.go`). A row that is there already, or is gone already, is no error in this phase: every change puts the row into the state that it had after it. Since the
   changes of a row are applied in their order, each row ends in the state of the second position, whatever its piece had.
5. A table whose definition changes in between is copied again, in another round.

Two rows can have the same value in a unique index if they were read at different moments. One of them is out of date, so its change is in the log. FunDB leaves one of them out until then.

The state of the copy and of each table is stored next to the channel's position, so another server can go on.

### From FunDB to MySQL

**The log is data in FoundationDB**, written by each transaction itself:

| Key | Value |
|---|---|
| `(ks, "o", "s")` | settings: on or off, epoch, how long to keep it. They are part of the catalog, so every transaction knows them |
| `(ks, "o", "e", epoch, "l")` lane, versionstamp, part | what one transaction did, as events of MySQL's binary log without their headers; parts of 90 kB |
| `(ks, "o", "e", epoch, "k", file, position)` | a mark: the result of counting up to there |
| `(ks, "o", "e", epoch, "b", id, part)` | the events of a [large transaction](#large-transactions), to which its entry refers |
| `(ks, "o", "e", epoch, "x", versionstamp)` | which of them belong to an entry, for purging |
| `(ks, "o", "e", epoch, "f")` | up to where the log was purged |
| `(ks, "o", "e", epoch, "c", table id)` | up to which row a table has been copied to the log |

**The order comes from FoundationDB.** It assigns every commit a versionstamp that grows, and puts it into the key. No server has to
coordinate commits, and no transaction waits for another because of the log. As keys that only grow would all go to one storage server, each transaction
picks one of 16 lanes at random. A reader reads all lanes up to one read version and merges them; nothing can appear before that later.

**Files, positions and GTIDs are computed, not stored.** Which transaction gets number 1,000, and at which byte of which file it is, follows from the
entries before it. Everyone who counts comes to the same result, and the rules, such as a new file after 256 MB or an hour, use only what is in the
entries. That is why a replica can change from one server to another in the middle. Marks, saved every 16 MB or 10 seconds, spare a server from
counting from the beginning.

**Turning it on without a gap.** Some transactions run while the log is turned on. Each transaction checks at commit that the definitions of its tables have not
changed, and turning the log on counts as a change of all of them. So a transaction either commits before the log begins, or fails with a
conflict and is in the log when it is repeated.

**Copying existing data** (`fundb_binlog = COPY`). In one transaction the log begins with all databases and routines, and every table is marked as waiting. Then one server
copies table by table, in the order of the keys and in transactions of about 1 MB. Each moves the boundary of its table. A change of a row before the boundary is logged; one behind it
is not, because the copy will get there. Both read what the other writes, so neither can slip through. Views follow after the tables, triggers after
the rows of their table. If the copying server is silent for 6 seconds, another goes on at the boundary.

**Statements are generated.** For DDL, FunDB compares the definitions before and after and writes the `ALTER TABLE` that leads from one to the other in
MySQL's language (`internal/sql/logtext.go`). The text that the client sent could contain what MySQL does not know, or have had no effect.

**Parallel replicas.** Entries contain hashes of the keys that a transaction has changed, primary and unique ones. The server that sends the log
derives from them which transactions are independent (`last_committed`), like MySQL's `WRITESET`. Transactions on tables with foreign keys or without a primary key, and
DDL, run alone.

**Transactions from elsewhere** keep the GTID, server id and time of their source. DDL and parts of large transactions cannot keep the GTID, as
there would be several with the same one. They get one of FunDB, but their entry still has the server id of the source. If that server reads the log, as in a
[loop](replication.md#both-directions-at-once), it gets an empty transaction with the same GTID. MySQL would ignore the changes anyway because of its server id, but
then it would lack the GTID.

**Smaller entries** (`binlog_row_image = MINIMAL`). An update's entry has the primary key and the new values of the columns that differ. An event has one list of
columns for all its rows, so a new event begins when the next row changed others.

| Part | Where |
|---|---|
| Channels, claims, positions | `internal/store/replica.go` |
| Watching channels, taking over | `internal/sql/replicator.go`; `replicalag.go` for the delay |
| Applying events | `internal/sql/applier.go` |
| Copying the source | `internal/sql/copier.go`, `catchup.go` for what changes meanwhile, `internal/store/replicacopy.go` for the state |
| Writing the log | `internal/store/binlog.go`, `rowevent.go` (rows as events), `logcopy.go` (existing data) |
| Files, positions, GTIDs, sending | `internal/binlog` |
| Statements about replication | `internal/sql/replicacmd.go`, `logcmd.go` |
| Metrics | `internal/store/replicastate.go`, `internal/server/replication.go` |

## Several servers

Any number of FunDB servers can work on one keyspace. They exchange everything but
[row locks](#locks-among-servers) through FoundationDB:

| Shared by all servers | How they learn of it |
|---|---|
| Rows | each transaction reads the latest version |
| Tables, views, routines, accounts | version of the keyspace's definitions, in every transaction |
| Row locks of sessions in `PESSIMISTIC` mode | messages between servers |
| [Tenants](#tenants) | a list that each server reads every second |
| Replication channels | records that each server reads every second |
| [Events](#events) | a queue by time, and a key that each server watches |
| `GET_LOCK()` | keys with a lease of 10 seconds, renewed every 2 |
| Conflicts between transactions | FoundationDB, at commit: error 1213 |

| Per server | Consequence |
|---|---|
| Row locks in `LOCAL` mode, `LOCK TABLES` | transactions on two servers do not wait for each other; one fails with 1213 |
| `SHOW PROCESSLIST`, `KILL` | see and end only connections to the same server |
| `SET GLOBAL` | is lost when the server ends, and others do not have it |
| `AUTO_INCREMENT` blocks | ids are unique but do not follow the order of insertion |
| Samples | plans can differ for a while |

An application with hot rows runs best if the transactions that touch the same rows use the same
server: then `LOCAL` avoids the conflicts at no cost.

## Tenants

One cluster can serve many tenants. To its users, a tenant is a MySQL server of its own: it has a port, accounts, databases,
global variables, a binary log and replication channels, and nothing shows that there are others.

A tenant is a keyspace. The operator's instance, which is the keyspace that `fundb` is started with, has the list:

| Key | Content |
|---|---|
| `(ks, "z", "t", id)` | name, port or user, state and limits, JSON |
| `(ks, "z", "id")`, `(ks, "z", "v")` | next id; a version that changes with the list |
| `(ks, "z", "b", id)` | request units that the tenant has saved, how many it may use at once, and as of when |
| `(ks, "z", "s", id, server)` | connections of the tenant to a server |
| `(ks, "z", "u", id, hour, what)` | usage per hour, added up without conflicts |
| `("ks/id", ...)` | the tenant's data, with the same [keys](#keys) as any instance |

**Separation.** Everything a tenant's session reads or writes goes through an object that puts the keyspace in front of all keys.
No statement can name another keyspace. The keyspace has the id and not the name, and ids are not used
twice, so that `RENAME` moves no data and a new tenant never sees what a dropped one with its name has left.
Accounts belong to one keyspace: the administrator of a tenant can create accounts there and do nothing elsewhere.
Versions of definitions are per keyspace too, so one tenant's `ALTER TABLE` does not make others read their catalog again.

**Processes.** One `fundb` process can serve all tenants, or some (`-tenants`), and several processes can serve the same tenant. In one process
tenants share memory, FoundationDB's client threads and the queue for processors.

**Request units.** FoundationDB 9 has no quotas, so FunDB counts what a tenant asks for. One unit is 8 read
requests, 64 KiB read, 3,000 rows read, 1 transaction that writes, or 1 KiB written with keys and indexes. CockroachDB and TiDB weigh in
much the same way. The unit makes different work comparable; it is no measurement of CPU time.

**Limits over all servers.** One key per tenant has two buckets: its savings fill with what it earns per second and hold 15 minutes of that, and a second one
fills with the most it may use and holds one second. Five times per second, each busy server takes from both what its sessions are likely to need next, or
at once when a statement would have to wait although there are savings. The clock is FoundationDB's read version, which is the same for all servers.
When a server gets less than it asked for, it hands that out little by little until it asks again, and counts each statement that starts as an average one
until the real number is known. So a tenant at its limit goes on evenly, although FoundationDB sees few requests. A server without units left lets statements wait
before they start. It does not stop one that runs, so a large query can take more than there is; what follows waits for longer.

**Quotas for accounts** are the same two buckets once more, in the keyspace of the account under `(ks, "k", ...)`: `"b"` savings, `"a"` usage, `"u"` usage per hour,
`"c"` connections per server, and `"s"` when that server last told. A session asks the bucket of its account first and that of the tenant second, so somebody whose quota is used up takes nothing from the tenant while waiting. Each transaction adds its
work to counters in memory for the account that has logged in. A query under way looks at its quota after each batch of rows, and pauses if it holds no locks and can last longer than 5 seconds, which
takes long transactions. All others go on, because a pause would only make them fail or others wait for their locks.

**Users instead of ports.** For a tenant with a single user, the server of the operator's port decides during the login, by the name of the user, in
which instance the session is to be; `COM_CHANGE_USER` can lead to another one. The instance is started then and ended a minute after its last
connection, so that thousands of idle tenants cost only their entry in the list, which servers read again when its version changes.

**Dropping.** `DROP TENANT` marks the tenant. Servers see that within a second or so and end its connections; schema changes fail
from the mark on. After 20 seconds, one `clearRange` removes the data, whatever its size. The usage stays.

## Snapshots and branches

FoundationDB keeps old versions for 5 seconds. For a state that stays, FunDB saves the old value of a key when it changes for the first time
afterwards. A branch puts its own changes on top.

| Key | Content |
|---|---|
| `(ks, "m", "e")` | the list of snapshots, JSON: name, epoch, limit, next table id at that time |
| `(ks, "h", epoch, key...)` | the value that a key had before its first change in the epoch, or that there was none |
| `(ks, "g", epoch, table id[, index id])` | a table or index that was dropped in the epoch while its data is still needed |
| `(branch, key...)` | what the branch has written |
| `(branch, "y", key...)` | marks what the branch has removed |

**Epochs.** A snapshot begins an epoch. Its state of a key is the first one found in the history of its epoch, of each later one, and at last at the key itself.
Everything is read at one version, so the answer is right although the original goes on. The epoch comes first in the key, and what
only the oldest snapshot needs is one range: dropping a snapshot clears it, whatever its size.

**Saving old values.** This is part of the commit. For each key that the transaction has written, it reads the history and the present value, all at once and at its read
version, and stores the value if the history has none. A table or index that is newer than the newest snapshot needs none of this. Without a snapshot, the
commit does nothing more. The list of snapshots is part of the catalog, so that looking for it costs no request either.

**The moment of the snapshot.** `CREATE SNAPSHOT` writes only the list, and marks all definitions of tables as changed. A transaction that has read an older list and commits
later conflicts with that and has to be repeated, so none can miss to save old values.

**Row counts** change without being read, as adding needs no conflict. Their history therefore has the sum of the changes since, with the opposite sign: added to the present
number, it gives the old one.

**Branches.** A branch is a tenant whose transactions have layers below its own keys (`internal/fdb/layers.go`): own keys, marks of removed ones, histories, original. Reads of single keys ask all
layers at once, and reads of ranges merge them. All above, such as locks, indexes, the optimizer and `ALTER TABLE`, works on this as on any instance. Conflicts are about the branch's
own keys, so branches and the original never disturb each other. Definitions, accounts and the number of the next table come through the layers too; the binary log, channels, peers and locks do not.
A table that was created after the snapshot, on either side, has an id from the snapshot's next one on and is never looked for in lower layers. Indexes that a branch adds
to a table of the snapshot have ids from 2<sup>20</sup> on for the same reason.

**Becoming independent.** `PROMOTE BRANCH` (`internal/store/promote.go`) copies what a branch still sees through its layers to its own keys, 1 MB per transaction. What is below the layers never changes, and
the branch's own changes are always in its own keys, so the order does not matter and work done twice does no harm. The copying transactions conflict with changes of the same keys and with DDL in the branch, but their writes
are marked as no conflict for others, because nobody sees a difference. Row counts are added to the own ones. `(ks, "z", "p", tenant)` has the progress and is a lease, so that one server does it and another can go on.

The speed is up to a governor (`internal/store/governor.go`), which has no fixed numbers of bytes per second, because disks and networks differ. It compares the time of small transactions, a read and a commit, while the copying runs and while it
pauses for a second. Below the allowed slowdown the speed doubles at most, above it, it goes down in proportion. If others have less than one transaction under way on average, which FoundationDB's status tells, the allowed slowdown grows accordingly. The status also tells when
transactions of batch priority, which the copying uses, are held back, and then the speed is halved. Steps are a fiftieth of a second's worth, since large commits hold up others.

Then one transaction removes the branch from the tenant's record and notes the tenant in its former snapshot. Servers learn the former within a second or so, at different times. The latter counts at once: every transaction through layers
reads the list of snapshots at its own version, and one that finds the tenant there uses only own keys. So servers that know and servers that do not see the same. After 20 seconds the marks of removed keys are cleared.

**Giving up.** Every server compares the size of the histories with the limits each 10 seconds. Clearing the history also clears the snapshot from the list, and a
branch reads the list with each transaction.

## Counting and monitoring

Every server counts in its own memory what it does itself: statements by their text without values, use of tables and indexes, waits for locks, requests
to FoundationDB. A tool such as Prometheus adds up the servers. Counters in the database would cost every statement a write, and tell nothing that
the sum does not. The one exception is what tenants and accounts have used, because their limits apply to all servers together: each server adds its part every
five seconds.

Counters that all cores change at once cost more than what they count. Therefore they exist eight times, a session uses one of the
eight by its number, and reading adds them up. Point selects are as fast with the statistics as they were without, within what two runs differ.
Numbers are lost when a server stops, and work that a server repeats after a conflict counts each time.

`internal/agents` is the [MCP server](agents.md). Its tools are statements that any client could send, over a connection with the login of
the agent's user, so privileges, limits and tenants need no second implementation. Inside of a server that connection is a pipe in memory instead of
a socket, and it carries the address of the agent, for accounts that are bound to one.

## Limits and where they come from

| Limit | Reason |
|---|---|
| A transaction can read and commit for 5 seconds | FoundationDB keeps old versions that long. [Long transactions](#long-transactions) lift this |
| It can write 10 MB, including keys and indexes, with an entry for each word in a `FULLTEXT` index | FoundationDB; a statement that needs more fails with error 1197. [Large transactions](#large-transactions) lift this |
| A definition, such as the text of a procedure, takes 100 kB | it is one value |
| A `DECIMAL` in a key has up to 18 digits | they are stored as integers |
| An export with `FORMAT PARQUET` or to S3 has files of up to 10,000 parts, which is several TB | S3 |
| A query has 61 tables | sets of tables are bits of a number, and MySQL has the same limit |
| A server uses 60% of the machine's memory, or what FoundationDB leaves on the same machine | `-memory`. Sorting and grouping have no files to spill to |

A server has a [limit for its memory](#memory). A statement that needs more fails with an error instead of ending the server.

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

## Performance notes

* The client library has one network thread per loaded copy, and it is the
  first bottleneck. `-fdb-client-threads` loads several copies.
* Many transactions that begin at the same time [share a read version](performance.md#versions-and-commits).
* [Performance findings](performance.md) has measurements and what was learned from them.
* FunDB collects garbage less often than Go's default as long as its heap is small (`GOGC=400`), and approaches the default when there is
  1 GB of garbage per cycle, as with many connections (`adaptGC`).
* The likely next step is a small C shim for the hot path, which would release
  handles at once and make fewer calls between Go and C.

## How correctness is checked

`test/engine_test.go` and `test/mysql_test.go` run the same random statements on
FunDB and a MySQL server and compare rows, column types and final table contents.
`test/script_test.go` runs the scripts in `test/testdata` and compares every
outcome with the one recorded from MySQL 9.7, MySQL 8.0 or MariaDB 13.1, whichever the [compatibility mode](compatibility.md) follows. `test/lock_test.go` plays scenarios with several
sessions. `test/branch_test.go` changes an instance and its branches at random and compares each with a full copy that got the same statements, and
takes snapshots while sessions move amounts between accounts, whose sum has to be right in each. `test/xa_test.go` has a small coordinator of [XA transactions](#prepared-xa-transactions) that moves money between two databases, FunDB and MySQL too, breaks off at any step and recovers; `scripts/xa-crash.sh` does so
with separate processes of the coordinator, FunDB and FoundationDB that it kills with `kill -9` at random. [test/mtr](../test/mtr/README.md) does the same with MySQL's own test suite, and
[test/regression](../test/regression/README.md) runs all of it together with benchmarks. The
[developer guide](development.md#tests) has the details.
