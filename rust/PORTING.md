# FunDB in Rust: how the port is done

The Go version in `internal/` is the specification. The Rust version reads and writes **the same bytes in FoundationDB**, so both can
serve the same data at the same time, and each can check the other.

## Steps

| | Content | Done when |
|---|---|---|
| 1 | Foundations: `parser`, `collate`, `fdb`, `store` (values, keys, rows, catalog, transactions) | each gives the same results as the Go code on the same input |
| 2 | **Checkpoint:** point selects, sysbench read-write and one scan with grouping, in the final structure | CPU per query is measured against Go on the same machine; the user decides whether to go on |
| 3 | Queries: expressions, joins, aggregates, windows, subqueries, optimizer, parallel work, memory limits | query parts of the script tests and MySQL's suites |
| 4 | Writes, locks, isolation, DDL, online changes, accounts, stored programs, events, XA | the rest of the integration tests |
| 5 | Replication, tenants, branches, quotas, full text, vectors, spatial, JavaScript, export, fast load, metrics, MCP, setup | all integration tests |
| 6 | Full regression run and benchmarks beside the Go version; packages | same pass rates as Go or better, and no benchmark slower |
| 7 | Rust replaces Go on `main` | the user says so |

PostgreSQL starts after step 7. Its needs shape the structure now: `engine` knows no dialect, and `mysql` is a front end to it.

## Crates

`parser` (MySQL and MariaDB grammar), `collate`, `fdb` (client), `store`, `engine` (plans and how they run), `mysql` (front end: names,
types, functions, `information_schema`), `server` (protocols), then `geo`, `vector`, `export`, `js`, `binlog`, `agents`.
A crate knows only those before it. `parser` is used only by `mysql`.

## Rules

* Same behaviour first, including error numbers and texts. Something that looks wrong in Go is written down and not changed silently.
* Do not translate line by line. Where Go copies or allocates to please its garbage collector, use borrowing, arenas and small inline values.
* `unsafe` only in `fdb` and where a measurement shows that it pays, with a comment that says why it is sound.
* No panics on data or statements from outside. `unwrap` only where a comment or the code above shows that it cannot fail.
* Waiting for FoundationDB is `async`; work on rows is not.
* Unit tests compare with files made by the Go code (`testdata/`), made by small programs in `rust/reference/`.
* Comments are short, plain sentences about what is there.
* Code taken from other projects keeps its licence and is named in `NOTICE`. Allowed: Apache-2.0, MIT, BSD, PostgreSQL. Not: GPL, AGPL.
