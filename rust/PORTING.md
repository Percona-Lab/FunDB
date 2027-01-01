# FunDB in Rust: how the port is done

The Go version in `internal/` is the specification of what users see: results, errors, isolation. **The format of the data in FoundationDB
may change** wherever that makes FunDB faster, smaller or simpler. The release is experimental, and data move with a dump or a copy.
Each change of the format is listed below with its reason and what was measured. Without a reason, the format stays, as it is tested.

The two versions are compared through SQL: the same statements against both, each with its own keyspace.

## Changes of the format

Times are of one core of the development machine (EPYC 7713), best of 30 rounds, and sizes are means. *sysbench* is its table with
`k`, `c` and `pad`; *orders* is a table of 14 columns of 10 types with some NULLs. The benchmarks are `crates/*/benches` and
`reference/*/bench_test.go`. Times compare the two implementations, not only the formats, except where the text says so.

| What | Now | Why, and what was measured |
|---|---|---|
| Sort keys of text in keys | A weight that an ASCII character has takes 1 byte, others 2 or 3; runs of usual accents and letter case take 1 byte | Smaller keys: names of 12 characters with case 76 → 25 bytes, 119 digits 718 → 125. An entry for a name of 15 characters 66 → 35 bytes with its value. The order stays that of Go |
| Rows | Columns are not named in each row. A row has the number of a *layout*, which the definition of the table lists, then numbers of a fixed size, then where each text ends, then the texts. NULLs take a bit | The place of each column is known, so that the others are not looked at. Size: sysbench 191 → 186 bytes, orders 183 → 149. Both formats read by Rust: all columns of sysbench 24 → 24 ns (no gain), all of orders 103 → 74, one of sysbench 24 → 15, two of orders 103 → 24 |
| Adding and dropping columns | Adds a layout to the definition, at most 255 | Rows are not written again, as before. After 255 different layouts the change fails until the table is written anew |
| Texts in a primary key | Kept in the row only if the key does not tell them. For ASCII texts of collations without case, a bit for each character tells which are capitals | They were there twice |
| Entries of indexes | What an entry holds besides its key has no types. ASCII texts are taken from the key, with a bit for each character up to the last capital | Value of an entry for a name 21 → 5 bytes |
| Large Decimals | Two's complement bytes | 65 digits take 28 bytes; digits as text took 65 |
| Values compressed with zstd | Without the 4 bytes that say that it is zstd, and without the number of the dictionary, which the column has | 4 to 8 bytes of each value. Documents of 1,439 bytes: 513 → 501 bytes, with a dictionary 431 → 391, which is also because this is the original library |
| Definitions | Any definition of 16 KB and more is deflated, not only that of tables with many partitions | One rule for all, and long stored procedures fit into 90,000 bytes more often. They stay JSON: reading one takes 4 to 12 µs, once for each version of the catalog |
| Changes of definitions | A list of which definitions each change has touched, `(ks, "m", "x", version, n)`, and where the list begins, `(ks, "m", "y")`. Entries that no server at hand needs are cut off now and then | A server reads only what has changed. With 5,000 tables it knows a change after 1.2 to 1.4 ms, and 100 changes after 4.8 ms; to read all definitions takes 70 to 190 ms. One that has missed what was cut off does read all. Measured by `crates/store/benches/definitions.rs` |
| Global values of system variables | Definitions of their own, `(ks, "m", "o", name)`, with the time and the account of the change. What tells an instance from others, `server_uuid`, is one of them | A server knows a change as it knows those of tables, without reading anything else, and `performance_schema.variables_info` tells who made it |
| Ids of tables and partitions | A server takes ten at a time in a transaction of their own | `CREATE TABLE` of different tables do not conflict on the counter. Ids have gaps, and a smaller id does not tell that a table is older |
| Generated columns | `VIRTUAL` ones are stored like `STORED` ones | As in Go. A row is read without computing anything; adding one writes the rows anew |
| Definitions of tables | New fields: `collated` of a column (the statement named the collation), `btree` of an index, and `options`, `key_comment`, `key_btree`, `key_desc` of a table | `SHOW CREATE TABLE` gives what MySQL shows. They change nothing else |
| Definitions of views | The query names every table with its database, and with a space after the name of the database: `` `d` .`t` `` | `SHOW CREATE VIEW` leaves out the name of the current database, as MySQL does, without reading the query |

Not changed, as nothing was found that pays: the tuples of keys apart from text, the version byte, `PART_SIZE` and how values are kept
apart, the blocks of zlib and LZ4, and the names in the JSON of definitions.
* **What accounts and tenants have used** (`"k"` and `"z"`): one value has all numbers of an hour, or of all time, instead of a key for each number, and request
  units are computed from the others. The time of a server's last report is the read version of FoundationDB and not the clock of its machine. See
  `store/src/usage.rs`. What 27.1.1 has counted is not read.

## Steps

| | Content | Done when |
|---|---|---|
| 1 | Foundations: `parser`, `collate`, `fdb`, `store` (values, keys, rows, catalog, transactions) | each gives the same results as the Go code on the same input; where the format differs, values survive a round trip and keys sort in the same order |
| 2 | **Checkpoint:** point selects, sysbench read-write and one scan with grouping, in the final structure | CPU **and memory** are measured against Go on the same machine; the user decides whether to go on |
| 3 | Queries: expressions, joins, aggregates, windows, subqueries, optimizer, parallel work, memory limits | query parts of the script tests and MySQL's suites |
| 4 | Writes, locks, isolation, DDL, online changes, accounts, stored programs, events, XA | the rest of the integration tests |
| 5 | Replication, tenants, branches, quotas, full text, vectors, spatial, JavaScript, export, fast load, metrics, MCP, setup | all integration tests |
| 6 | Full regression run and benchmarks beside the Go version; packages | same pass rates as Go or better, no benchmark slower, and the [memory](#memory) checks pass |
| 7 | Rust replaces Go on `main` | the user says so |

PostgreSQL starts after step 7. Its needs shape the structure now: `engine` knows no dialect, and `mysql` is a front end to it.

## Crates

`parser` (MySQL and MariaDB grammar), `collate`, `fdb` (client), `store`, `wire` (MySQL's network protocol), `engine` (plans and how they run), `mysql` (front end: names,
types, functions, `information_schema`), `server` (protocols), then `geo`, `vector`, `export`, `js`, `binlog`, `agents`.
A crate knows only those before it. `parser` is used only by `mysql`.

## To do better than in Go

* **Catalog:** after a schema change, read and decode only the definitions that changed. In Go, each DDL statement decoded those of all
  tables again: 90 to 280 ms with 5,000 tables.
* **Work per query:** a point select takes about 219 µs of CPU, where a minimal Go server needs 87 µs.
* **Unique indexes:** new entries are locked like rows. The second of two transactions that insert the same key waits at the `INSERT` and then
  gets error 1062, not 1213 at `COMMIT`.
* **Schema changes of different tables:** they wait in line and conflict only on what they use. In Go each conflicts with every other that
  commits while it runs: with 4 clients and 5,000 tables the slowest took 14 s, and some failed with error 1213.
* **Character sets:** connections and columns in latin1, ascii and the others that drivers use, converted at the edge.
* **Collations of languages,** such as `utf8mb4_swedish_ci`. Django asks for them.
* **Reads with locks:** `FOR SHARE` and reads under `SERIALIZABLE` wait for writers instead of failing at `COMMIT`. Locking reads of a range and
  changes of one see rows that others have added since the transaction began, as in MySQL, instead of failing at `COMMIT`.
* **The first statement after `START TRANSACTION`** sees everything that was committed before it. Go keeps the version of `START TRANSACTION`
  if the statement comes soon after it, and how soon depends on a measured time.
* **Prepared statements:** parameters have the types that MySQL gives them, and JSON parameters are accepted.
* **LIKE:** a pattern with many `%` takes time in proportion to the text, not to the number of ways to match.
* **Functional indexes:** queries use them, also for an expression that equals a generated column with an index. Go keeps them up to date, but reads all rows.
* **SET with 64 members in a key:** the last member is read back.

## Different from MySQL in queries

* **Better:** `VALUES ROW(...), ... ORDER BY` sorts, which MySQL 9.7 does not. Its rows have one type, as in `UNION`: 1 beside 2.5 is shown as 1.0.
  A recursive query returns rows while it runs, so with `LIMIT` around it it may end well where MySQL gives error 3636.
* **Warnings:** `BETWEEN` and comparisons of rows stop as soon as the result is known, so that there can be fewer.
* Errors name `expression` where MySQL writes the expression out.
* `FOUND_ROWS()` after `LIMIT offset, n` without `SQL_CALC_FOUND_ROWS` does not count the rows of the offset.
* A recursive query converts to the types of its first part, but not to `ENUM`, `SET` or `JSON`: that gives error 1235.

## Different from MySQL in definitions

* A literal beside a binary column is shown as `_utf8mb4'x'`, where MySQL shows `_binary'x'`.
* Constant dates that do not exist in a `CHECK ... NOT ENFORCED` are accepted. MySQL gives error 1292.
* If a row violates two rules, such as a default and a generated column, another one of them may be reported.
* `SHOW CREATE TABLE` names `FoundationDB` as the engine.
* `CREATE TABLE ... SELECT` makes an `INT` column of `(SELECT MAX(a) FROM t)` and of `SELECT 1 UNION ALL SELECT 2`, where MySQL makes `BIGINT`.

* **Texts of views** are MySQL's for nearly all queries that were compared. Others mean the same: `count(1)` is shown as `count(0)`, `N'x'` as
  `_utf8mb3'x'`, and EXCEPT and INTERSECT without the conditions that MySQL adds.
* **Views whose tables have changed** do not say so in `TABLES.TABLE_COMMENT` and are not `IS_UPDATABLE`. Queries and `DESC` fail as in
  MySQL (1356).
* **INSERT through a view** that names a column twice is an error (1110). MySQL takes it. Without strict mode, a column without a default
  gives warning 1364 instead of 1423. Warnings of `INSERT IGNORE` count the rows before them that the view has left out.

## Transactions in `store`

* A statement is a loop around `Txn::enter` and `Txn::leave`, and blocks that may run again are given to the macros `update!` and
  `change!`. Functions that take async closures would read better, but the compiler cannot prove of those that a task may move to
  another thread.
* A `&Arena` must not be held across an `await`, because an arena is for one thread at a time. So reads wait for a batch, and its rows are
  then read in a plain loop.
* FoundationDB decides conflicts, and locks are only a courtesy: they spare transactions that would fail. So a lost lock, or two
  keys with the same name of 64 bits, cost time but no correctness.
* `testdata/scenarios.txt` has sessions side by side with the answers of Go, and `testdata/mysql.txt` with those of MySQL 9.7.
* Tests read the history of long transactions from the first statement on with `FUNDB_TEST_LONG=1`. That finds what would otherwise need a
  transaction older than 3.5 seconds at the right moment.
* `crates/store/benches/transactions.rs` and `reference/store/transactions_test.go` do the same work and print the same lines.

## Memory

Rust has no garbage collector, but memory can still leak (cycles of `Arc`, tasks that never end, results of the C library) or grow without a limit
(caches, queues, buffers). So:

* **Everything that can grow has a limit** which follows from the memory limit of the server: caches, queues between tasks, batches, results, buffers of
  connections. Queues are bounded. A query that needs more fails with an error, and the server goes on.
* Memory of queries is counted where it is allocated, as in `internal/sql/memory.go`, and compared with what the allocator says.
* **Each benchmark reports** for both versions: CPU per query, resident memory at its highest and at the end, bytes and number of allocations per query,
  memory per idle connection, and memory of the C library apart from ours.
* **Leak test:** the same load in rounds. After a warm-up, live memory at the end of each round must not grow from round to round. Also for connecting and
  disconnecting, prepared statements, failed and cancelled queries, rolled back transactions, temporary tables, and DDL. In long runs, resident memory
  has to become flat.
* **Limit test:** queries and results much larger than the limit, many at once. The process must stay below its limit and alive.

## Defects to fix before a release

- Online schema changes: one rewrite of a table sometimes does not end within 180 s (random changes, seeds 12 and 24249). Whether it is stuck or slow is not known. Rows stay right and the change can be stopped.
- Online schema changes with long transactions on: an UPDATE can end with error 1412 while an index is added (`indexes_while_others_write`).

## Tests that find mistakes stay

A way of testing that finds a mistake becomes part of the suite, not only the case that it found:

* **The case** becomes a fixed test that fails without the fix. Cases from random tests keep their seed.
* **The idea** (random statements compared with MySQL, random changes of tables while others write, processes that get killed, little time or memory, a busy
  machine) becomes a part of the long regression, [test/regression](../test/regression). Each run takes a new seed, prints it, and can be repeated with it.
  A short run of the same test with a fixed seed belongs to the quick tests.
* Ask where else the idea applies: what found mistakes in one part is tried on the others.
* Differences that are mistakes of MySQL or MariaDB are written down with the reason, so that the comparison stays free of known noise.

## Rules

* Same behaviour first, including error numbers and texts. Something that looks wrong in Go is written down and not changed silently.
* Do not translate line by line. Where Go copies or allocates to please its garbage collector, use borrowing, arenas and small inline values.
* `unsafe` only in `fdb` and where a measurement shows that it pays, with a comment that says why it is sound.
* No panics on data or statements from outside. `unwrap` only where a comment or the code above shows that it cannot fail.
* Waiting for FoundationDB is `async`; work on rows is not.
* Unit tests compare results with files made by the Go code (`testdata/`), made by small programs in `rust/reference/`.
* Comments are short, plain sentences about what is there.
* Code taken from other projects keeps its licence and is named in `NOTICE`. Allowed: Apache-2.0, MIT, BSD, PostgreSQL. Not: GPL, AGPL.
