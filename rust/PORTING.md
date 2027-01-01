# FunDB in Rust: how the port is done

The Go version in `internal/` is the specification of what users see: results, errors, isolation. **The format of the data in FoundationDB
may change** wherever that makes FunDB faster, smaller or simpler. The release is experimental, and data move with a dump or a copy.
Each change of the format is listed below with its reason and what was measured. Without a reason, the format stays, as it is tested.

The two versions are compared through SQL: the same statements against both, each with its own keyspace.

## Changes of the format

None yet.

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

`parser` (MySQL and MariaDB grammar), `collate`, `fdb` (client), `store`, `engine` (plans and how they run), `mysql` (front end: names,
types, functions, `information_schema`), `server` (protocols), then `geo`, `vector`, `export`, `js`, `binlog`, `agents`.
A crate knows only those before it. `parser` is used only by `mysql`.

## To do better than in Go

* **Catalog:** after a schema change, read and decode only the definitions that changed. In Go, each DDL statement decoded those of all
  tables again: 90 to 280 ms with 5,000 tables.
* **Work per query:** a point select takes about 219 µs of CPU, where a minimal Go server needs 87 µs.
* **Unique indexes:** new entries are locked like rows. The second of two transactions that insert the same key waits at the `INSERT` and then
  gets error 1062, not 1213 at `COMMIT`.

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

## Rules

* Same behaviour first, including error numbers and texts. Something that looks wrong in Go is written down and not changed silently.
* Do not translate line by line. Where Go copies or allocates to please its garbage collector, use borrowing, arenas and small inline values.
* `unsafe` only in `fdb` and where a measurement shows that it pays, with a comment that says why it is sound.
* No panics on data or statements from outside. `unwrap` only where a comment or the code above shows that it cannot fail.
* Waiting for FoundationDB is `async`; work on rows is not.
* Unit tests compare results with files made by the Go code (`testdata/`), made by small programs in `rust/reference/`.
* Comments are short, plain sentences about what is there.
* Code taken from other projects keeps its licence and is named in `NOTICE`. Allowed: Apache-2.0, MIT, BSD, PostgreSQL. Not: GPL, AGPL.
