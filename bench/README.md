# FunDB compared with Percona Server

Measured on 2026-12-28 with sysbench 1.0.20: its OLTP tests on one table of 1
million rows, and [TPC-C](#tpc-c). There is also a
[comparison with Vitess and TiDB on a cluster](cluster/README.md).

> The tests, measurements and this text were produced with an AI assistant and
> only spot-checked by a person. They may contain mistakes.

FunDB reaches between 1/19 and 1/3 of Percona Server's throughput on one
machine. Point selects show the largest gap, read-write transactions the
smallest, and the gap narrows as connections are added.

| Test | Client threads | Percona Server QPS | FunDB QPS | Ratio | Percona Server p99 ms | FunDB p99 ms |
|---|---:|---:|---:|---:|---:|---:|
| `oltp_point_select` | 1 | 21,210 | 1,614 | 13.1 | 0.08 | 0.82 |
| | 16 | 368,562 | 19,789 | 18.6 | 0.07 | 2.52 |
| | 64 | 360,380 | 41,618 | 8.7 | 0.42 | 4.37 |
| | 256 | 340,684 | 64,068 | 5.3 | 2.33 | 7.99 |
| `oltp_read_only` | 1 | 15,380 | 3,602 | 4.3 | 1.31 | 7.30 |
| | 16 | 271,416 | 38,270 | 7.1 | 1.19 | 8.90 |
| | 64 | 264,400 | 59,896 | 4.4 | 6.04 | 22.48 |
| | 256 | 244,108 | 80,834 | 3.0 | 26.68 | 70.56 |
| `oltp_read_write` | 1 | 9,484 | 2,744 | 3.5 | 2.71 | 10.18 |
| | 16 | 91,896 | 28,673 | 3.2 | 4.29 | 17.02 |
| | 64 | 139,360 | 46,370 | 3.0 | 37.91 | 39.31 |
| | 256 | 164,851 | 61,611 | 2.7 | 110.94 | 131.31 |
| `oltp_read_write`, hot rows | 64 | 140,969 | 40,642 | 3.5 | 31.38 | 68.06 |

QPS counts statements; latency is per transaction, which is 1 statement in
`oltp_point_select`, 16 in `oltp_read_only` and 20 in `oltp_read_write`. Each
number is the average of two 20-second runs; QPS of the two differed by at most
4%. "Hot rows" is sysbench's default distribution, which sends most
queries to 1% of the rows; the other lines spread them evenly.

FunDB has since got row locks and much more SQL, which costs a little speed: at
commit `eceb319`, single 12-second runs with 64 threads gave 40,866, 56,461 and
42,123 QPS in the three tests, 2 to 9% less than above.

The work on MySQL's test suite cost little: on 2026-12-29 that commit and commit
`5083002` ran in turn three times on the same cluster, with 64 threads. Medians:

| Test | `eceb319` | `5083002` | Change |
|---|---:|---:|---:|
| `oltp_point_select`, QPS | 42,353 | 41,721 | -1% |
| `oltp_read_only`, QPS | 56,550 | 54,486 | -4% |
| `oltp_read_write`, QPS | 45,993 | 44,349 | -4% |
| TPC-C, 10 warehouses, TPS | 1,195 | 1,165 | -2% |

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
by default, which FunDB has no counterpart for. Without it, Percona Server's
`oltp_read_write` changes as follows:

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
| `h1` | 1,170 | 6,967 |
| `h2` | 72 | 62 |
| `h3` | 804 | 1,148 |
| `h4` | 953 | 281 |
| `h5` | 605 | 905 |
| `h6` | 1,029 | 2,034 |
| `h7` | 649 | 1,831 |
| `h8` | 815 | 1,193 |
| `h9` | 2,658 | 1,923 |
| `h10` | 698 | 793 |
| `h11` | 232 | 100 |
| `h12` | 1,337 | 1,374 |
| `h13` | 823 | 2,994 |
| `h14` | 879 | 300 |
| `h15` | 955 | 593 |
| `h16` | 421 | 182 |
| `h17` | 785 | 1,330 |
| `h18` | 3,838 | 1,476 |
| `h19` | 96 | 82 |
| `h20` | 1,524 | 217 |
| `h21` | 2,416 | 1,089 |
| `h22` | 333 | 95 |
| **Total** | **23,091** | **26,968** |

Star Schema Benchmark:

| Query | FunDB ms | MySQL ms |
|---|---:|---:|
| `q1.1` | 1,086 | 1,145 |
| `q1.2` | 896 | 98 |
| `q1.3` | 186 | 18 |
| `q2.1` | 1,229 | 5,271 |
| `q2.2` | 262 | 5,681 |
| `q2.3` | 66 | 5,066 |
| `q3.1` | 1,293 | 5,204 |
| `q3.2` | 1,126 | 874 |
| `q3.3` | 223 | 10,918 |
| `q3.4` | 248 | 155 |
| `q4.1` | 1,314 | 5,244 |
| `q4.2` | 1,327 | 4,151 |
| `q4.3` | 1,199 | 786 |
| **Total** | **10,454** | **44,611** |

* **Cores decide what fits into 5 seconds.** An earlier version finished 21 of the 22
  TPC-H-like queries at this size with 16 cores and 11 with one (`GOMAXPROCS=1`).
* **MySQL is faster where a few rows are enough** (`h4`, `h14`, `h20`, `q1.2`): it finds
  them in its own memory, FunDB asks another process.
* **`h18` is close to the limit.** It groups all 6 million rows and joins them again. With many more
  rows it would not finish on this machine.
* With a tenth of the data FunDB took 2.5 s for the 22 queries and MySQL 2.1 s; 1.1 s and 2.1 s for
  the Star Schema Benchmark. All numbers are in
  [results/2026-12-29-analytical.tsv](results/2026-12-29-analytical.tsv).

Settings: the machine described under [Setup](#setup). FoundationDB with 6 storage, 4 stateless and 1
log process, `ssd-redwood-1`, one copy; FunDB with `-fdb-client-threads 4`. MySQL 8.4 with
`innodb_buffer_pool_size=16G`, `innodb_redo_log_capacity=4G` and without a binary log.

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

## Setup

* One virtual machine with 16 dedicated AMD EPYC Milan vCPUs and 64 GB of
  memory ran sysbench and the database together, one database at a time. The
  data fits in memory.
* Percona Server 9.7.4-4 with InnoDB. `percona-server.cnf` lists every changed
  setting: 16 GB buffer pool, 8 GB redo log, 1,000 connections, TLS and the X
  plugin off. Everything else is at its default.
* FunDB at commit `dad62b4` (TPC-C: `746eb82`), FoundationDB 9.0.0 (`f47553d`)
  with one copy of the data, the `ssd-2` engine and 9 processes: 1 log, 4 storage, 4 stateless. The
  only changed FunDB settings are 4 FoundationDB client threads
  (`-fdb-client-threads 4 -fdb-client-library ...`); 8 and 12 were slower.
* Loading the 1 million rows took 10 seconds in Percona Server and 28 in FunDB.

`compare.sh` runs the comparison.
[results/2026-12-28-percona-server.tsv](results/2026-12-28-percona-server.tsv)
and [results/2026-12-28-tpcc.tsv](results/2026-12-28-tpcc.tsv) have every run,
with CPU use and retries.
