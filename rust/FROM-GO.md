# From Go to Rust: what changed, what it cost, what we learned

FunDB is a MySQL-compatible database on FoundationDB. Its first version has about 130,000 lines of Go. In January 2027 we began to write it again
in Rust. This document records the gains, the losses and the surprises while they happen.

> **Work in progress.** Only parts are finished, and no complete server has been measured yet. AI agents write the code, the tests and this text. People have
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
| Memory for parsing an `INSERT` of 64 MB | 20 times the text | 6 times |
| Point read through the client layer, all of it / our part | 33–40 µs / 15–17 µs, 11 allocations | 29–31 µs / 11 µs, 1 allocation |
| One row of a scan, client layer | 0.53–0.59 µs | 0.25 µs |
| Decode, filter and group a row | 83 ns | 29 ns |
| Read a row with 14 columns | 432 ns | 84 ns |
| All index entries of a row | 202–1,371 ns | 32–288 ns |
| `LIKE '%77-1%'` on 119 characters | 2,044 ns | 67 ns |
| Parse a decimal | 321 ns | 32 ns |
| Network part, CPU per command, 256 connections | 20–23 µs | 14 µs |
| An idle connection, without the kernel's part | 9.4 KB | 1.5 KB |
| Process after 25,000 connections have closed | 241 MB | 11 MB |

### Equal

| Part | |
|---|---|
| All columns of a narrow row | The new format of rows gains nothing here: 24 ns with both, in Rust |
| Comparing equal strings | About 7 ns in both |
| Memory of 10,000 open transactions | 341 MB instead of 346 MB: nearly all of it is in FoundationDB's library |

### Worse

| Part | Go | Rust | |
|---|---|---|---|
| Compress with zlib, 1.4 KB | 21.6 µs | 25.7 µs | Unpacking is faster: 5.2 µs instead of 12.7. zstd and LZ4 are faster both ways |
| Memory to read a table definition | 10.5 kB | 14.9 kB | Once for each version of the definitions, and in a third of the time |

## Correctness

The old program is the best test of the new one. Each part had to give the same results as the Go code on the same input:

* **Parser:** 14,616 statements of FunDB's tests without a difference. Of 106,756 statements of MySQL's tests, 27 differ, and in 24 of these the Go parser stops with a panic.
* **Collations, values, rows:** more than 10 million comparisons, with every character of Unicode.
* **Protocol:** the same bytes as the Go library for common commands, and nonsense from 90,000 connections without a panic.
* **The whole server** will run the tests of the Go version unchanged, over the network. That took some work first: many of these tests started the server inside their own process
  or looked at its data. Tests that only use the network would have been better from the beginning.

### Mistakes in Go that the port has found

Writing code again means reading each line of it. This alone found mistakes that tests had not:

* **Wrong results:** a long transaction could read old values and miss rows while the changes of a large transaction were being moved. Fixed in the Go version 27.1.1.
* `LIKE` with very many `%` took exponential time.
* A `SET` with 64 members in an index lost its last member.
* `2026-02-30 23:59:59.9999995` was accepted as a date.
* Large `TIME` parameters overflowed, and JSON parameters were refused.

## Observations

* **The first benchmark was wrong, in favor of Go.** The Rust kernel made a new text searcher for each row. Once that was fixed, the result was reversed.
* **The allocator matters as much as the loops.** Most parts that became much faster had allocated something for each row or value in Go. They can be written without that in Go too, but there
  it takes constant attention. In Rust, borrowing from the answer of the database is the natural way, and the compiler checks it.
* **Go keeps memory that it has used.** After many connections or a large statement the process stays large. In Rust it shrinks.
* **Changing the format at the same time** was allowed, as FunDB is experimental. It makes the comparison of the languages less clean and the result better: rows of 14 columns are 19% smaller, entries of an index
  on names 47%.
* **Generated code stays generated.** The grammar has 19,000 lines. A program translates its actions and the syntax tree from the Go source, so they have no typing mistakes and can be made again.

## Effort

Agents work on several parts at once. This is the time from the order to the report, and includes their tests and measurements:

| Part | Lines of Rust without tests | Time |
|---|---|---|
| Parser | 81,600, most of them generated | 2 h 7 min |
| Values, rows, keys, collations | 8,400 | 1 h 30 min |
| Network protocol | 4,900 | 51 min |

## To be added

The whole server against the Go version: CPU and memory for point selects, sysbench read-write and scans; then the regression suites, TPC-C, TPC-H and growth of memory over days.
The size of the program, the time to compile, and what was harder in Rust.
