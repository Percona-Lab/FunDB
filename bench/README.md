# FunDB compared with Percona Server

Measured on 2026-12-28 and 29 with sysbench 1.0.20: its OLTP tests on one table of 1
million rows, and [TPC-C](#tpc-c). There is also a
[comparison with Vitess and TiDB on a cluster](cluster/README.md), and measurements
of [several servers, growing under load, tenants and 100,000 connections](scaling/README.md).

> The tests, measurements and this text were produced with an AI assistant and
> only spot-checked by a person. They may contain mistakes.

FunDB reaches between 1/18 and 2/5 of Percona Server's throughput on one
machine. Point selects show the largest gap, read-write transactions the
smallest, and the gap narrows as connections are added.

| Test | Client threads | Percona Server QPS | FunDB QPS | Ratio | Percona Server p99 ms | FunDB p99 ms |
|---|---:|---:|---:|---:|---:|---:|
| `oltp_point_select` | 1 | 21,109 | 1,582 | 13.3 | 0.07 | 0.84 |
| | 16 | 357,284 | 19,512 | 18.3 | 0.07 | 2.54 |
| | 64 | 346,568 | 41,086 | 8.4 | 0.53 | 4.57 |
| | 256 | 328,600 | 63,942 | 5.1 | 2.83 | 8.82 |
| `oltp_read_only` | 1 | 15,412 | 3,574 | 4.3 | 1.22 | 7.37 |
| | 16 | 267,784 | 39,389 | 6.8 | 1.19 | 9.48 |
| | 64 | 256,046 | 61,331 | 4.2 | 6.85 | 23.52 |
| | 256 | 236,528 | 81,530 | 2.9 | 30.26 | 70.55 |
| `oltp_read_write` | 1 | 9,400 | 2,672 | 3.5 | 2.67 | 13.89 |
| | 16 | 93,704 | 27,137 | 3.5 | 4.29 | 42.23 |
| | 64 | 140,006 | 45,060 | 3.1 | 25.74 | 60.14 |
| | 256 | 162,002 | 61,196 | 2.6 | 117.97 | 136.17 |
| `oltp_read_write`, hot rows | 64 | 140,377 | 44,653 | 3.1 | 21.30 | 49.66 |

QPS counts statements; latency is per transaction, which is 1 statement in
`oltp_point_select`, 16 in `oltp_read_only` and 20 in `oltp_read_write`. Each
number is the average of two 20-second runs on 2026-12-29; QPS of the two differed by at most
5%, and by 8% for FunDB's `oltp_read_only` with one client. "Hot rows" is sysbench's default distribution, which sends most
queries to 1% of the rows; the other lines spread them evenly.

### FunDB from day to day

FunDB is as fast as in the [first comparison](results/2026-12-28-percona-server.tsv) on 2026-12-28, within 6% in each line, although it has got row
locks and much more SQL since. On hot rows it is 10% faster. The p99 latency of
`oltp_read_write` with even access is worse: 42 instead of 17 ms with 16 clients, 60 instead of 39 with 64. The storage engine is another one now
(see [Setup](#setup)), as well as FunDB itself; which of the two causes it was not tested. On the way there FunDB was slower at times. At
commit `eceb319`, single 12-second runs with 64 threads gave 40,866, 56,461 and
42,123 QPS in the three tests, 2 to 9% less than in the first comparison.

The work on MySQL's test suite cost little: on 2026-12-29 that commit and commit
`5083002` ran in turn three times on the same cluster, with 64 threads. Medians:

| Test | `eceb319` | `5083002` | Change |
|---|---:|---:|---:|
| `oltp_point_select`, QPS | 42,353 | 41,721 | -1% |
| `oltp_read_only`, QPS | 56,550 | 54,486 | -4% |
| `oltp_read_write`, QPS | 45,993 | 44,349 | -4% |
| TPC-C, 10 warehouses, TPS | 1,195 | 1,165 | -2% |

Accounts, the optimizer and parallel queries came next. Commits `5083002` and `5c9658a`, compared in the same way:

| Test | `5083002` | `5c9658a` | Change |
|---|---:|---:|---:|
| `oltp_point_select`, QPS | 40,945 | 40,804 | 0% |
| `oltp_read_only`, QPS | 53,416 | 53,989 | +1% |
| `oltp_read_write`, QPS | 44,671 | 43,941 | -2% |
| TPC-C, 10 warehouses, TPS | 1,139 | 1,125 | -1% |

These differences are within what the runs of one version differ among themselves,
but 64 threads leave some CPU idle, which hid what the steps cost together. At 256 threads
FunDB had lost 18%: conditions such as `BETWEEN` were evaluated again for each row of a range that
already implied them, and each time took new memory. That was fixed on the same day. Three
versions in turn on the same cluster, medians of three 8-second runs:

| Test | Client threads | 2026-12-28, `43cba52` | Before the fix, `eaf4667` | With it | Change since 2026-12-28 |
|---|---:|---:|---:|---:|---:|
| `oltp_point_select`, QPS | 256 | 65,517 | 63,519 | 63,874 | -3% |
| `oltp_read_only`, QPS | 64 | 56,512 | 51,375 | 56,438 | 0% |
| `oltp_read_only`, QPS | 256 | 81,053 | 70,176 | 78,541 | -3% |
| `oltp_read_write`, QPS | 64 | 48,411 | 43,806 | 47,404 | -2% |
| `oltp_read_write`, QPS | 256 | 66,284 | 57,242 | 62,502 | -6% |

(The numbers at 256 threads for the first and last version of the two transactional tests are from a second
round, after some more savings.) The rest is mostly the price of row locks: in `oltp_read_write` at 256
threads sysbench had to repeat 46 to 80 transactions per run on 2026-12-28, and none since. `bench/ab.sh COMMIT` makes this
comparison for any older commit.

## Where the time goes

* **Starting a transaction costs more than a read.** A point select is a
  transaction of its own: it needs a read version and then the row. The queries of
  `oltp_read_only` share one read version, which is why FunDB runs more of them per
  second although they do more work.
* **Every read crosses processes.** InnoDB reads a cached row in its own
  memory. FunDB asks FoundationDB for a read version, then a storage process
  for the row. With one client a point select takes 0.61 ms instead of 0.05 ms.
* **The client side costs the most.** During `oltp_read_only` the FunDB server
  used about 9 CPU cores and all FoundationDB processes together about 3.
  FunDB's time went mostly to network calls and to handing requests between Go
  and FoundationDB's C client.
* **Ranges and writes narrow the gap.** A range of 100 rows is one request, and
  a FunDB transaction buffers its writes and sends them in one commit.
* **Hot rows cost retries.** In these runs FunDB returned a deadlock error (1213)
  on hot rows about 1,500 times in 20 seconds, for 4% of transactions, and
  sysbench ran those again. With even access it was 0.2% at 256 threads. Percona
  Server had none. FunDB has since got row locks that writers wait for: a later
  single run on hot rows had no errors, 40,809 QPS and a p99 of 42.6 ms.

A single machine is InnoDB's best case. FoundationDB is built to spread data
and load over many machines, which this test does not show.

## Durability and the binary log

Both systems sync every commit to disk. Percona Server also writes a binary log
by default. FunDB has one too, off by default; [what it costs](../docs/replication.md#what-it-costs)
is measured separately. Without the binary log, Percona Server's
`oltp_read_write` changes as follows (measured on 2026-12-28):

| Client threads | QPS, binary log on | QPS, binary log off | p99 ms, off |
|---:|---:|---:|---:|
| 1 | 9,484 | 11,678 | 2.43 |
| 16 | 91,896 | 136,242 | 4.53 |
| 64 | 139,360 | 178,310 | 22.90 |
| 256 | 164,851 | 74,421 and 109,780 | 1,248.19 |
| 64, hot rows | 140,969 | 178,169 | 23.85 |

At 256 threads both rounds were slower without the binary log, and far apart from
each other. The cause was not investigated.

## TPC-C

[sysbench-tpcc](https://github.com/Percona-Lab/sysbench-tpcc) with 10 warehouses
in one set of tables, without foreign keys or stored procedures, for 30 seconds:

| Client threads | Percona Server TPS | FunDB TPS | Ratio | Percona Server p99 ms | FunDB p99 ms |
|---:|---:|---:|---:|---:|---:|
| 1 | 313 | 99 | 3.2 | 9.73 | 25.06 |
| 16 | 2,825 | 908 | 3.1 | 20.20 | 54.83 |
| 64 | 4,164 | 1,197 | 3.5 | 88.36 | 255.65 |

TPS counts transactions of all five types. Each number is the average of two
runs, whose TPS differed by at most 3%. About 0.4% of transactions failed in both
systems, which is mostly the 1% of new orders that TPC-C rolls back on purpose.

Afterwards the data met TPC-C's consistency conditions in both systems, and also
in FunDB after a run through two FunDB servers at once. One condition compares
all orders with all order lines. It takes FunDB about 2 seconds with 10
warehouses, so it will hit FoundationDB's limit of 5 seconds per transaction with
more data.

### What counters without conflicts would gain

Every payment adds to the totals of its warehouse and district, so payments of one warehouse wait for each other. FoundationDB
can add to a number without a conflict, and FunDB could use that for columns that are declared as counters. To see
what it could gain at most, the two updates were replaced by reads of the same rows. TPS, medians of three runs of 15 seconds with
64 clients on 2026-12-29:

| | As it is | Without the two updates | Failed transactions, as it is | Without the two updates |
|---|---:|---:|---:|---:|
| One FunDB server | 866 | 909 | 59 | 63 |
| Two FunDB servers, 32 clients each | 777 | 824 | 4,272 | 953 |

The gain is 5 to 6%, no more than the runs differ among themselves: these took 852 to 901 and 890 to 1,112 TPS with one server. The order numbers of
the districts remain as places where transactions meet, and those have to be read. What does change
is the number of conflicts between servers, which is 4 times lower.

## Analytical queries

Measured on 2026-12-29 with `bench/queries`: median of 3 runs of each query, one at a time,
data in memory, tables with secondary indexes on the columns that joins use. The largest table has
6 million rows (scale 1).

```bash
bench/small.sh h ch ssb ds                       # small data, all suites
go build -o bin/queries ./bench/queries
bin/queries -suite ssb -db ssb -load -scale 1 -mysql 'root@tcp(127.0.0.1:3307)/'
```

The queries and data are like those of TPC-H and the Star Schema Benchmark, but made by this
program, so the numbers are not official results and cannot be compared with any. FunDB
used many cores for a query and MySQL, as always, one.

TPC-H-like:

| Query | FunDB ms | MySQL ms |
|---|---:|---:|
| `h1` | 1,143 | 7,072 |
| `h2` | 64 | 65 |
| `h3` | 781 | 1,129 |
| `h4` | 906 | 281 |
| `h5` | 576 | 893 |
| `h6` | 1,015 | 2,007 |
| `h7` | 655 | 1,826 |
| `h8` | 796 | 1,182 |
| `h9` | 2,914 | 1,942 |
| `h10` | 652 | 852 |
| `h11` | 208 | 102 |
| `h12` | 1,248 | 1,433 |
| `h13` | 752 | 2,927 |
| `h14` | 834 | 299 |
| `h15` | 940 | 602 |
| `h16` | 401 | 184 |
| `h17` | 812 | 1,354 |
| `h18` | 3,953 | 1,483 |
| `h19` | 95 | 84 |
| `h20` | 1,434 | 213 |
| `h21` | 2,495 | 1,076 |
| `h22` | 329 | 96 |
| **Total** | **23,005** | **27,104** |

Star Schema Benchmark:

| Query | FunDB ms | MySQL ms |
|---|---:|---:|
| `q1.1` | 998 | 1,142 |
| `q1.2` | 862 | 100 |
| `q1.3` | 180 | 19 |
| `q2.1` | 1,163 | 5,122 |
| `q2.2` | 245 | 5,598 |
| `q2.3` | 62 | 5,001 |
| `q3.1` | 1,249 | 5,122 |
| `q3.2` | 1,088 | 857 |
| `q3.3` | 221 | 10,755 |
| `q3.4` | 228 | 153 |
| `q4.1` | 1,318 | 5,272 |
| `q4.2` | 1,324 | 4,080 |
| `q4.3` | 1,182 | 761 |
| **Total** | **10,118** | **43,982** |

* **Cores decide what fits into 5 seconds.** An earlier version finished 21 of the 22
  TPC-H-like queries at this size with 16 cores and 11 with one (`GOMAXPROCS=1`).
* **MySQL is faster where a few rows are enough** (`h4`, `h14`, `h20`, `q1.2`): it finds
  them in its own memory, FunDB asks another process.
* **`h18` is close to the limit.** It groups all 6 million rows and joins them again. With many more
  rows it would not finish on this machine.
* With a tenth of the data FunDB took 2.4 s for the 22 queries and MySQL 2.1 s; 1.1 s and 2.1 s for
  the Star Schema Benchmark. All numbers are in
  [results/2026-12-29-analytical.tsv](results/2026-12-29-analytical.tsv).

Settings: the machine described under [Setup](#setup). FoundationDB with 6 storage, 4 stateless and 1
log process, `ssd-redwood-1`, one copy; FunDB with `-fdb-client-threads 4`. MySQL 8.4 with
`innodb_buffer_pool_size=16G`, `innodb_redo_log_capacity=4G` and without a binary log.

The 103 queries of TPC-DS, counting variants, were tried on a small data set: 99 give MySQL's answer, 2 finish only on FunDB within 10 seconds, and 2 use `FULL OUTER JOIN`.

## CH-benCHmark

It runs TPC-C's transactions and 22 analytical queries on the same tables at the same time. Measured on 2026-12-29 with go-tpc:
10 warehouses, 16 clients for the transactions, and 0, 1 or 4 streams that run the queries one after the other, for 60 seconds.
FunDB began each setup with the same fresh data.

| | Query streams | tpmC | Queries completed |
|---|---:|---:|---:|
| One FunDB server | 1 | 22,497 | 36 |
| One FunDB server | 4 | 13,061 | 35 |
| Two FunDB servers, one for the queries | 1 | 21,282 | 47 |
| Two FunDB servers, one for the queries | 4 | 17,527 | 30 |
| Percona Server | 0 | 90,987 | |
| Percona Server | 1 | 92,953 | |
| Percona Server | 4 | 82,637 | |

* **FunDB alone reaches 35,000 to 41,000 tpmC**, so one stream takes about 40% of it. One query of FunDB uses all cores of the machine, which FoundationDB
  and the transactions need too. One of Percona Server uses one core.
* **A second FunDB server for the queries helps** when there are several of them. Both servers were on the same machine here, with the second at
  `nice 10`; on a machine of its own it would take nothing away from the first but FoundationDB's time.
* Each stream had at most one query that did not complete: the one it was running at the end.

Single runs of 60 seconds each. Settings: those under [Setup](#setup), with the `ssd-redwood-1` engine and `STORAGE_CACHE=4`, which gives each FoundationDB
storage process 4 GiB of cache. `bench/ch.sh` runs it.

## HammerDB

HammerDB 6 runs its transactions as stored procedures in the database. TPROC-C with 50 warehouses, 1 minute to warm up and 2 minutes measured, on 2026-12-29, in
new orders per minute (NOPM):

| Virtual users | FunDB, driver `mysql` | FunDB, driver `maria` | Percona Server, driver `mysql` |
|---:|---:|---:|---:|
| 1 | 2,848 | 4,297 | 17,232 |
| 16 | 25,884 | 38,343 | 158,190 |
| 64 | 35,762 | 54,530 | 182,776 |

* The driver `maria` uses `UPDATE ... RETURNING` and passes whole orders as JSON, which saves reads. FunDB knows [both](../docs/mariadb.md#hammerdb).
* The two columns of FunDB are also two versions: in between, FunDB got the fix for ranges described [above](#fundb-compared-with-percona-server). So not all of the difference is
  the driver's.

TPROC-H, 22 queries at scale 1 with one virtual user, two runs: FunDB 23 and 25 seconds, Percona Server 29 and 29 seconds. FunDB used many
cores for a query, Percona Server one.

Settings: as for CH-benCHmark. FunDB loads the data with `fundb_bulk_load=ON`. `bench/hammerdb/hammerdb.sh` runs it.

## FoundationDB storage engines

FunDB's data is stored by FoundationDB, which offers several engines. `ssd-2` is
based on SQLite's B-tree, `ssd-redwood-1` is FoundationDB's newer one. Averages of
two 30-second runs, all through FunDB:

| Test | Client threads | `ssd-2` QPS | `ssd-redwood-1` QPS | Difference | `ssd-2` p99 ms | `ssd-redwood-1` p99 ms |
|---|---:|---:|---:|---:|---:|---:|
| 1M rows, `oltp_point_select` | 64 | 40,614 | 39,869 | -2% | 4.4 | 4.5 |
| 1M rows, `oltp_read_only` | 64 | 56,080 | 57,863 | +3% | 25.1 | 24.2 |
| 1M rows, `oltp_read_write` | 64 | 43,287 | 44,664 | +3% | 44.2 | 38.9 |
| TPC-C, 10 warehouses | 16 | 22,892 | 25,552 | +12% | 63.3 | 57.9 |
| TPC-C, 10 warehouses | 64 | 31,726 | 34,198 | +8% | 279.8 | 242.2 |
| 48M rows, `oltp_point_select` | 64 | 34,634 | 37,013 | +7% | 4.6 | 4.3 |
| 48M rows, `oltp_read_only` | 64 | 42,934 | 48,418 | +13% | 38.6 | 34.4 |
| 48M rows, `oltp_read_write` | 64 | 31,505 | 37,437 | +19% | 73.2 | 60.5 |

| Loading | `ssd-2` seconds | `ssd-redwood-1` seconds | `ssd-2` GB written | `ssd-redwood-1` GB written | `ssd-2` GB on disk | `ssd-redwood-1` GB on disk |
|---|---:|---:|---:|---:|---:|---:|
| 1M rows | 32 | 31 | 5.4 | 1.7 | 1.3 | 1.8 |
| TPC-C, 10 warehouses | 98 | 76 | 16.7 | 6.0 | 2.5 | 5.2 |
| 48M rows | 1,722 | 802 | 473 | 276 | 19.0 | 21.2 |

`ssd-redwood-1` was faster in every test but one, where the difference is within
the 6% between its two runs. It took more disk space. The table of 48 million rows
is larger than FoundationDB's cache of 2 GB per storage process. FoundationDB calls
the engine production-ready since version 7.1 and says that it needs a maintainer.
It is now the default of `scripts/cluster.sh` for new clusters; the comparisons with Percona Server
above used `ssd-2`. `engines.sh` runs this comparison, with FunDB at commit
`746eb82`; every run is in
[results/2026-12-28-engines.tsv](results/2026-12-28-engines.tsv).

## Partitions

Measured on 2026-12-31 on a machine with 16 cores **that ran other work at the same time**. So the times and the throughput
vary a lot from run to run, by a factor of two for writes. The processor time of the FunDB server per query is steadier: 5% to 10%.

sysbench on 200,000 rows, 8 client threads, medians of five runs in random order. `RANGE` divides the ids, up to 400,000, into
equal ranges, the last one open; `HASH` spreads them over all partitions:

| Processor time per query in µs | no partitions | `RANGE` 1 | 16 | 256 | `HASH` 1 | 16 | 256 |
|---|---:|---:|---:|---:|---:|---:|---:|
| `oltp_point_select` | 179 | 181 | 172 | 182 | 174 | 185 | 180 |
| ranges of 100 rows (`oltp_read_only --point-selects=0`) | 352 | 359 | 357 | 495 | 358 | 648 | 2,421 |
| `oltp_update_index` | 376 | 370 | 372 | 373 | 396 | 361 | 383 |
| `oltp_insert` | 409 | 410 | 413 | 403 | 406 | 432 | 424 |

* Point selects and writes cost the same with and without partitions: the differences are within those between runs.
* A range of ids is in one or two `RANGE` partitions, but in all partitions by `HASH`. With 256 of them such a query takes 7 times the
  work, and 54 ms instead of 6 for the four queries of a transaction. MySQL too must read all partitions then.
  `HASH` and `KEY` suit lookups.
* A table without partitions is not slower than before FunDB had them: 12 pairs of runs of the old and the new version on the same table
  gave ratios of processor time between 0.99 and 1.01 in the four tests.

3 million rows of two years, 25 partitions by month, 127,000 rows in a month. Medians of seven runs for the queries, with the 19 ms that
starting the client took:

| | ms |
|---|---:|
| Sum over a month, which reads 1 of 25 partitions | 176 |
| The same, no partitions | 1,511 |
| The same, no partitions, but an index on the date | 1,413 |
| The same with a condition on `DATE_FORMAT(at, ...)`, which reads all partitions | 1,463 |
| One customer by a secondary index: 25 partitions | 31 |
| ... no partitions | 16 |
| ... and only one month | 14 |
| `ORDER BY customer DESC LIMIT 10` by the index: 25 partitions merged | 28 |
| ... no partitions | 13 |
| `DROP PARTITION` of a month, 5 times | 21 to 54 |
| `TRUNCATE PARTITION` of a month, 3 times | 21 to 38 |
| `EXCHANGE PARTITION` with a table: out, and in `WITHOUT VALIDATION` | 57, 36 and 19 |
| `EXCHANGE PARTITION`, a month comes in and its rows are checked | 610 |
| `DELETE` of a month, 10,000 rows at once | 16,589 |
| `REORGANIZE PARTITION`, a month in two | 7,056 |
| `ALTER TABLE ... PARTITION BY` for all 3 million rows | 254,679 |

Dropping a month is hundreds of times faster than deleting its rows, and only clears some ranges of keys, however many rows there are. Reading a whole table takes the same
processor time with 25 partitions, with one and with none (1.2 million rows, 10 runs each).

`partitions.sh layouts` and `partitions.sh months` run this, with storage engine `ssd-redwood-1`.
[results/2026-12-31-partitions.tsv](results/2026-12-31-partitions.tsv) has every run of the first table.

## Spatial data

Searches for places on FunDB, MySQL 9.7 and MariaDB 12.3 are [in the guide to spatial data](../docs/spatial.md#speed). `spatial/compare.sh` runs them.

## MariaDB's types and versioned tables

Measured on 2026-12-31 with 200,000 rows and 16 threads, in 5 rounds that took the tables in turn. Other programs used the machine at the same time, so QPS varied
by a factor of up to 3 between rounds. The table therefore has the median of the ratios within a round, and the CPU time of the FunDB server per statement, which is steadier.

| Statement | `UUID` key against `CHAR(36)`: QPS | CPU | against `BINARY(16)`: QPS | CPU |
|---|---:|---:|---:|---:|
| select a row by its key | 1.00 | 1.00 | 1.03 | 1.01 |
| `SELECT id ... WHERE k = ? LIMIT 100` with an index on `k` | 8.1 | 0.19 | 7.2 | 0.19 |
| update a row | 1.02 | 1.01 | 1.07 | 0.99 |
| insert a row with `UUID_v7()` | 1.01 | 0.99 | 0.91 | 0.95 |

The index alone answers the second query for `UUID` keys, as it does for numbers. `CHAR` and `BINARY` keys are not kept in it as they were written, so FunDB reads the rows.

| Statement | versioned table against a plain one: QPS | CPU |
|---|---:|---:|
| select a row by its key | 1.03 | 1.00 |
| sum over 100 rows by key | 0.92 | 1.03 |
| 100 rows through an index | 1.01 | 1.02 |
| update an indexed column | 0.88 | 1.03 |
| update another column | 1.00 | 1.03 |
| insert a row | 0.77 | 1.30 |

The versioned table had 5 past versions of each row before the test. The differences for 100 rows and for inserts were there in every round; those for updates are
smaller than what varied.

Statements without these features cost the same as in the version before them (commit `96afcc8`): CPU between 1.00 and 1.02 for selects, updates, a procedure and a function with loops, in the same rounds.
`mariadb-types.lua` has the statements, and every run is in [results/2026-12-31-mariadb-types.tsv](results/2026-12-31-mariadb-types.tsv): port (17403 is the old version, 17404 the new one, 17405 the new one in `mariadb` mode), table, statement, QPS, average and p99 latency in ms, microseconds of CPU.

## More client threads for FoundationDB

```bash
bench/sysbench.sh prepare                         # 4 tables of 1M rows
bench/sysbench.sh run oltp_point_select 64 60     # threads, seconds
bench/sysbench.sh cleanup
```

Results of `oltp_point_select` on 2026-12-28, 30 seconds per line, no errors:

| Client threads | QPS, default settings | p99 ms | QPS, 6 FoundationDB client threads | p99 ms |
|---:|---:|---:|---:|---:|
| 1 | 1,758 | 0.80 | 1,576 | 0.87 |
| 16 | 13,992 | 4.41 | 18,768 | 2.14 |
| 64 | 23,798 | 5.77 | 39,270 | 4.74 |
| 256 | 29,590 | 10.46 | 64,105 | 9.06 |

One virtual
machine (16 dedicated AMD EPYC Milan vCPUs, 64 GB) ran sysbench 1.0.20, FunDB
and FoundationDB together. The cluster had 9 processes (1 log, 4 storage,
4 stateless), one copy of the data and the `ssd-2` engine;
`scripts/cluster.sh` sets up the same with `ssd-redwood-1`, which was
[faster in most tests](#foundationdb-storage-engines). The data (4 tables of 1M rows, uniform access)
fits in memory. The right-hand columns add only
`-fdb-client-threads 6 -fdb-client-library build/fdb/dist/lib/libfdb_c.so`.

## Running TPC-C

[bench/tpcc.sh](tpcc.sh) runs [sysbench-tpcc](https://github.com/Percona-Lab/sysbench-tpcc):

```bash
export SYSBENCH_TPCC=/path/to/sysbench-tpcc SCALE=10   # warehouses
bench/tpcc.sh prepare
bench/tpcc.sh run 16 60        # threads, seconds
bench/tpcc.sh check            # TPC-C's consistency conditions
```

It also runs go-tpc and [tpcc-mysql](https://github.com/Percona-Lab/tpcc-mysql).
tpcc-mysql needs a fix of its own: it writes 25 bytes into a client buffer of 24
(set `MAX_ITEM_LEN` in `tpc.h` to 25).

## Setup

* One virtual machine with 16 dedicated AMD EPYC Milan vCPUs and 64 GB of
  memory ran sysbench and the database together, one database at a time. The
  data fits in memory.
* Percona Server 9.7.4-4 with InnoDB. `percona-server.cnf` lists every changed
  setting: 16 GB buffer pool, 8 GB redo log, 1,000 connections, TLS and the X
  plugin off. Everything else is at its default.
* FunDB at commit `4c2b2c8` (TPC-C: `746eb82`), FoundationDB 9.0.0 (`f47553d`)
  with one copy of the data and 9 processes: 1 log, 4 storage, 4 stateless. The engine is `ssd-redwood-1` with 4 GiB of cache for each
  storage process (`STORAGE_CACHE=4`); on 2026-12-28, including TPC-C, it was `ssd-2` with 2 GiB. The
  only changed FunDB settings are 4 FoundationDB client threads
  (`-fdb-client-threads 4 -fdb-client-library ...`); 8 and 12 were slower.
* Loading the 1 million rows took 10 seconds in Percona Server and 28 in FunDB.

`compare.sh` runs the comparison.
[results/2026-12-29-percona-server.tsv](results/2026-12-29-percona-server.tsv)
and [results/2026-12-28-tpcc.tsv](results/2026-12-28-tpcc.tsv) have every run,
with CPU use and retries.
