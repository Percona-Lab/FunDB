# From Go to Rust: what changed, what it cost, what we learned

FunDB is a MySQL-compatible database on FoundationDB. Its first version has about 130,000 lines of Go. In January 2027 we began to write it again
in Rust. This document records the gains, the losses and the surprises while they happen.

> **Work in progress.** Rust has the basic statements so far, and the server with these was measured. AI agents write the code, the tests and this text. People have
> spot-checked only some of it, so it may contain mistakes.

## Why

The question was how much of the processor time is the price of the language. The first answer was a guess: "up to 25%". That says little, so the critical
parts were written in both languages and measured:

| One core, EPYC 7713 | Go | Rust | Rust needs |
|---|---|---|---|
| Parse and plan a point select | 10.7 µs | 4.9 µs | 54% less |
| Minimal server for point selects over FoundationDB, CPU per query | 87 µs | 62 µs | 29% less |
| Filter and group one row | 98 ns | 84 ns | 14% less |

Up to 5% would have been acceptable for a language that is easier to work with. This is more. FunDB itself needed 219 µs for a point select, so most of its time
was not the language but our own structure, and a rewrite can improve that too.

What did not help in Go: fewer calls into C for each read, and compiling with a profile of real use.

**What stays:** FoundationDB's client library, which is in C++. It has much of the logic of distributed transactions. Neither version writes that again.

## Results so far

Each part was measured beside the Go code that it replaces, on the same machine, in turns. Other work ran on the machine, so times are within about 15%.
Many parts also have a better format or algorithm. So **this is not a comparison of two languages**, but of a second version with the first.

### Better

| Part | Go | Rust |
|---|---|---|
| Parse a point select | 4.5 µs, 2.6 KB | 1.9 µs, 1.2 KB |
| Parse a long query | 114 µs | 46 µs |
| Point read through the client layer, all of it / our part | 33–40 µs / 15–17 µs, 11 allocations | 29–31 µs / 11 µs, 1 allocation |
| One row of a scan, client layer | 0.53–0.59 µs | 0.25 µs |
| Decode, filter and group a row | 83 ns | 29 ns |
| Read a row with 14 columns | 432 ns | 84 ns |
| All index entries of a row | 202–1,371 ns | 32–288 ns |
| `LIKE '%77-1%'` on 119 characters | 2,044 ns | 67 ns |
| Parse a decimal | 321 ns | 32 ns |
| Network part, CPU per command, 256 connections | 19–20 µs | 13 µs |
| The same with 16 connections | 26 µs | 21–22 µs |

**Transactions.** One process that runs them, without SQL and network between, with 16 sessions. CPU includes FoundationDB's client library and the kernel, which are the same for
both:

| | CPU, Go | CPU, Rust | Memory allocated, Go | Memory allocated, Rust |
|---|---|---|---|---|
| Point read | 64 µs | 56 µs | 2.4 KB | 0.2 KB |
| 100 rows of a range | 154 µs | 86 µs | 42.8 KB | 0.6 KB |
| Update of a row with an index | 149 µs | 114 µs | 5.3 KB | 1.2 KB |
| Insert | 130 µs | 113 µs | 4.5 KB | 1.4 KB |
| sysbench read-write | 1,085 µs | 832 µs | 191 KB | 4.6 KB |

The gain for a point read is only 12%, as most of its time is spent outside our code. It grows with the number of rows.

### Equal

| Part | |
|---|---|
| All columns of a narrow row | The new format of rows gains nothing here: 24 ns with both, in Rust |
| Comparing equal strings | About 7 ns in both |

### Worse

| Part | Go | Rust | |
|---|---|---|---|
| Compress with zlib, 1.4 KB | 21.6 µs | 25.7 µs | Unpacking is faster: 5.2 µs instead of 12.7. zstd and LZ4 are faster both ways |
| Memory to read a table definition | 10.5 kB | 14.9 kB | Once for each version of the definitions, and in a third of the time |

### The whole server

The server in Rust with the basic statements, beside the release 27.1.1 in Go. Both had 4 cores, FoundationDB 2 and the clients 2, on one machine with virtual processors.

**sysbench**, 16 connections, 4 tables with 50,000 rows each, FoundationDB with one process and the storage engine `ssd-redwood-1`, two rounds:

| | Transactions/s, Go | Rust | CPU of the server for each, Go | Rust |
|---|---|---|---|---|
| Point select, prepared | 11,640–11,710 | 10,430–12,700 | 195 µs | 148–152 µs |
| Point select, as text | 11,050–11,080 | 12,870–13,320 | 270 µs | 149–154 µs |
| Read-write transaction | 765 | 951–984 | 3.96 ms | 2.56–2.65 ms |

**Our own clients**, 8 connections (scans 1), FoundationDB with one process that keeps all data in memory, middle of three rounds:

| CPU of the server | Go | Rust |
|---|---|---|
| Range of 100 rows | 622 µs | 274 µs |
| Update of an indexed column | 502 µs | 269 µs |
| Insert | 469 µs | 268 µs |
| 1 million rows: filter and count | 690 ms | 257 ms |
| 1 million rows: group by an integer / a text | 1,008 / 734 ms | 302 / 303 ms |
| 1 million rows: sort, the first 10 | 1,502 ms | 240 ms |

* **About half of what remains is FoundationDB's client library**, and for prepared point selects that limits the gain.
* **Scans do not end sooner:** most took as long as in Go, as one process of FoundationDB limits both.
* **The server in Rust does less so far.** What Go does beside each statement (statistics, limits, metrics) is 2–4% of its CPU. Its planning with statistics is another 12% of a read-write transaction. If that cost
  Rust as much as Go, a prepared point select would gain only about 15%.
* A statement that the server has never seen needs 250 µs instead of 170. Go needs about 320 µs for both.

## Memory

Memory deserves its own part, as the two languages differ most here. Go has a garbage collector: it lets garbage pile up, needs room for that, and gives memory back
slowly. Rust frees memory at once, and the program decides who pays for it.

| | Go | Rust |
|---|---|---|
| An idle connection, process only | 9.4 KB | 1.5 KB |
| The same with TLS / compression / both | not measured / none | 5.5 / 2.5 / 6.4 KB |
| Process with 256 busy connections, network part only | 20–31 MB | 7.5 MB |
| Process after 25,000 connections have closed | 241 MB | 11 MB |
| A parsed point select that is kept | 2.5 KB | 1.0 KB |
| A parsed long query that is kept | 47 KB | 15 KB |
| Growth while an `INSERT` of 64 MB is parsed | 20–21 times the text | 5.7 times |
| Allocations of a point read in the client layer | 11 | 1 |
| Allocations to read a row, write it or make its index entries | 0–1, 1, 3–19 | 0 |
| Allocations to find the key of a row from an index entry | 10–11 | 0 |
| Allocations to parse a decimal / write a datetime | 3 / 4 | 0 |
| Allocations to read a table definition | 39–145, 4.3–10.5 KB | 48–112, 4.8–14.9 KB |
| 10,000 open transactions | 344–349 MB | 340–341 MB |

Resident memory of the process that runs transactions:

| | Go | Rust |
|---|---|---|
| At the start | 45 MB | 40 MB |
| After the first of 8 rounds / after the last | 103 / 108 MB | 80 / 81 MB |
| Peak with 1,000 sessions of sysbench | 296 MB | 213 MB |
| Peak with 3,000 sessions of point reads | 172 MB | 129 MB |

Resident memory of the whole server:

| | Go | Rust |
|---|---|---|
| At the start | 61 MB | 35 MB |
| After loading 1.1 million rows | 212–227 MB | 78–80 MB |
| With 10,000 idle sessions that have each run a statement | 388 MB | 111 MB |
| Each of these sessions | 16.7 KB | 3.0 KB |
| Peak of all measurements | 308 MB | 141 MB |
| After five rounds of new statements, transactions and scans | 272–315 MB | 126–132 MB |

* **A cache that counted wrong:** statements that were all different took the server to 320 MB at first. The plans in the cache were larger than their estimate. Estimates are now compared with what is really allocated.
* **Where Rust does not help:** memory of FoundationDB's library, which is nearly all that open transactions need, and definitions of tables, where it is larger.
* **Why fewer allocations matter twice in Go:** each costs time at once, and again when the garbage collector looks at it.
* **Leaks are possible in both.** Each part runs many rounds of the same work, and its memory must stay the same: 40 rounds for the client layer, 6 rounds over all
  statements for the parser, to the byte.
* **Everything that grows has a limit:** buffers, caches, what a statement keeps, what waits for a slow client. In Go many limits were added later, after a large query had used up the memory.

## Correctness

The old program is the best test of the new one. Each part had to give the same results as the Go code on the same input:

* **Parser:** 14,616 statements of FunDB's tests without a difference. Of 106,756 statements of MySQL's tests, 27 differ, and in 24 of these the Go parser stops with a panic.
* **Collations, values, rows:** more than 10 million comparisons, with every character of Unicode.
* **Protocol:** first compared with the Go library, then with recorded answers of MySQL 9.7 and MariaDB 12.3, which the tests replay. The recordings found three mistakes that reading the documentation and the Go code had
  not. Drivers for Java, Node, PHP, Python, C and Go work. Nonsense from 90,000 connections causes no panic.
* **The whole server** will run the tests of the Go version unchanged, over the network. That took some work first: many of these tests started the server inside their own process
  or looked at its data. Tests that only use the network would have been better from the beginning.
* **Random statements** run on both versions and on MySQL 9.7 at the same time, before each merge. Of 3,000 statements, the version in Rust answers 2,945 as MySQL does, to the type, warning and error
  number. About 300 of these are wrong in Go: a second look at the same problem, with MySQL beside it, finds more than the first. In the other direction there are 3.
* **Random changes of tables while others write them** found three mistakes in the new online DDL that planned tests had passed: changes that were too large for a transaction, a unique index that failed by rows
  which only took the place of others, and steps that became smaller and smaller on a busy machine until nothing got on. Each idea that finds a mistake is now part of the long regression.
* **A busy machine is a test of its own.** A task that waited for a result of FoundationDB asked again and again while the thread that announces it was stopped. Only a loaded machine showed that.
* **What a line of Go does without saying so** can get lost. A Go iterator had a copy of its options, because Go copies a struct that is passed by value. Its counterpart in Rust changed its own options
  and used them again: a range with a limit then missed rows, if a large transaction had removed some. A random test failed in one of six runs and led to it, before the server had large transactions.
* **Two parts that are right can be wrong together.** One stored what accounts use, the other the locks of `LOCK TABLES`, both below the same letter. The comment that lists all keys made it a merge conflict.
* **The dashboard needs a real Prometheus.** Its queries were correct and used existing names, but one panel would never have shown anything, as Prometheus 3 writes the limits of histograms in another form.

### Mistakes in Go that the port has found

Writing code again means reading each line of it. This alone found mistakes that tests had not:

* **Wrong results:** a long transaction could read old values and miss rows while the changes of a large transaction were being moved. Fixed in the Go version 27.1.1.
* `LIKE` with very many `%` took exponential time.
* A `SET` with 64 members in an index lost its last member.
* `2026-02-30 23:59:59.9999995` was accepted as a date.
* After the last number of a `BIGINT UNSIGNED AUTO_INCREMENT`, new rows got the numbers 0, 1, 2 … instead of an error.
* Large `TIME` parameters overflowed, and JSON parameters were refused.
* `SELECT ... FOR UPDATE` on a range, later in a transaction, did not see rows that others had added since it began. An `UPDATE` of such a range failed only at `COMMIT`.
* The first `SELECT` after `START TRANSACTION` may miss what another session has just committed, if the server is very busy. The port had copied this rule, and a test found it there; in Go it
  was found by reading and not seen in a test.
* `ROUND(x, -1)` of the largest `BIGINT UNSIGNED` sends a number that its type cannot hold, and clients fail to read the row.

## Observations

* **Freed memory is not always given back in Rust either.** After 100,000 connections had left, 0.1 MB was in use, but the system's allocator kept 26 to 144 MB, depending on chance and the number of threads. The next connections
  used it again, and it did not grow from round to round. One call, `malloc_trim`, gave it back: 144 MB became 10 MB in 17 ms, without a visible delay for others.
* **The first benchmark was wrong, in favor of Go.** The Rust kernel made a new text searcher for each row. Once that was fixed, the result was reversed.
* **The allocator matters as much as the loops.** Most parts that became much faster had allocated something for each row or value in Go. They can be written without that in Go too, but there
  it takes constant attention. In Rust, borrowing from the answer of the database is the natural way, and the compiler checks it.
* **Changing the format at the same time** was allowed, as FunDB is experimental. It makes the comparison of the languages less clean and the result better: rows of 14 columns are 19% smaller, entries of an index
  on names 47%.
* **Async functions have rough edges.** The compiler could not prove that functions that take async closures may move between threads, so blocks that run again after a conflict are
  macros.
* **Futures are values, and values are copied.** The state of each statement was a block of 24 KB, as two helpers took a future by value, and the compiler keeps the argument and the pinned copy
  apart: each helper doubled the size. Nothing in the code shows it, a count of allocated bytes did. Passing a pinned reference, and boxes for what is rarely awaited, brought it to a quarter.
* **Porting finds what was never used.** The Go version maintains functional indexes with each write, but no query reads them: in Rust a lookup in 100,000 rows takes
  1.0 ms with the index and 9.6 ms without. No test had looked, as the results were right.
* **Generated code stays generated.** The grammar has 19,000 lines. A program translates its actions and the syntax tree from the Go source, so they have no typing mistakes and can be made again.
* **Planning can be nearly free.** Finding a plan, making keys and parsing are together 1% of the CPU of a read-write transaction. In Go planning with statistics alone was 12%.
* **Less CPU is not less time.** With TPC-H at scale 0.05, 21 of 22 queries need less CPU than in Go, often half, but all of them take 3.6 s instead of 2.6 s, as Go reads several ranges at the same time and
  the new version does not yet.
* **A missing feature looks like speed.** The first whole server had no statistics of statements and no metrics. With them, a read-write transaction of sysbench needs 2,734 µs instead of 2,641, 3.5% more, and a point
  select 156 instead of 150. Profiles of both show that nearly all of this is the new work. Go, which does the same work, needs 4,041 and 193 µs (medians of 5 runs in turns).

## Effort

Agents work on several parts at once. This is the time from the order to the report, and includes their tests and measurements:

| Part | Lines of Rust without tests | Time |
|---|---|---|
| Parser | 81,600, most of them generated | 2 h 7 min |
| Values, rows, keys, collations | 8,400 | 1 h 30 min |
| Network protocol, and its comparison with real servers and drivers | 4,600 | 51 min + 53 min |
| Transactions, locks, definitions | 6,200 | 1 h 24 min, later 2 h 20 min for shared locks and fixes |
| Query engine, front end for MySQL, server: the basic statements | 23,200 | 3 h 33 min |

## To be added

Memory with 100,000 sessions, after large loads, and over days; how much time the garbage collector takes, and what Go needs if it is told to keep less.

The regression suites, TPC-C and TPC-H, with a cluster of several machines.
The size of the program, the time to compile, and what was harder in Rust.

## Metrics for Prometheus: changes from 27.1.1

They were built anew around the questions that operators ask. The dashboard and the alarms in `monitoring/` are for the new ones; own dashboards need changes.

| 27.1.1 | Now |
|---|---|
| `fundb_connections`, `fundb_statements_running`, `fundb_lock_waiting` | `fundb_sessions{state}`; all states together are the connections |
| `fundb_conflicts_total`, `fundb_lock_timeouts_total`, `fundb_memory_failures_total` | `fundb_failures_total{reason}`, with more reasons |
| `fundb_retries_total` | has a label `reason` |
| `fundb_lock_waits_total`, `fundb_lock_wait_seconds_total` | `fundb_wait_seconds_count{for="lock"}`, and `fundb_statement_time_seconds_total{part="lock"}` by `kind` |
| `fundb_memory_used_bytes`, `fundb_memory_other_bytes` | `process_resident_memory_bytes`, and `fundb_memory_bytes{part}`, whose sum it is. The limit is now for the part `statements`, no longer for the process |
| `fundb_info{go}`, `go_goroutines`, `fundb_gc_cycles_total`, `fundb_gc_live_bytes` | gone, as there is no Go and no garbage collector |
| `fundb_events_total`, `fundb_event_errors_total`, `fundb_fast_loads_total` | not there until events and fast loads are |

New: where the time of statements goes (`fundb_statement_time_seconds_total`), how long single waits for FoundationDB and locks take (`fundb_wait_seconds`), how close transactions are to the
limits of FoundationDB (`fundb_transaction_bytes`, `fundb_transaction_seconds`), `fundb_written_bytes_total`, `fundb_oldest_transaction_seconds`, `fundb_oldest_statement_seconds`, `fundb_workers`,
`fundb_workers_busy_seconds_total`, `fundb_plan_cache_total`.

`FUNDB_STATEMENTS` has new columns `WORK_MS`, `VERSION_WAIT_MS`, `READ_WAIT_MS`, `COMMIT_WAIT_MS`, `BYTES_WRITTEN`, and `SUM_CPU_TIME` in `performance_schema` is no longer 0. In `SHOW STATUS`,
`Fundb_memory_used` is the memory of the process as before, and `Fundb_memory_statements` what counts for the limit.

**What it costs:** about 4 µs for each statement in a busy server (sysbench read-write with 16 clients: 80 µs of a transaction with 20 statements, 3% of its CPU), by profiles from before and after. In a benchmark of its own it is 0.3 to 0.6 µs, because everything is in the caches there. Go needs 4 to 13 µs in such a benchmark.

**What we learned:** an `async fn` that gets a future and waits for it has room for it twice, once as an argument and once as its own variable. Each level doubles that. Passing it pinned made the memory
allocated for a point select 29% smaller (33 to 24 KB).
