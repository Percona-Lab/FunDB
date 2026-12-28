# FunDB compared with Percona Server

Measured on 2026-12-28 with sysbench 1.0.20 on one table of 1 million rows.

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

## Where the time goes

* **Every read crosses processes.** InnoDB reads a cached row in its own
  memory. FunDB asks FoundationDB for a read version, then a storage process
  for the row. With one client a point select takes 0.61 ms instead of 0.05 ms.
* **The client side costs the most.** During `oltp_read_only` the FunDB server
  used about 9 CPU cores and all FoundationDB processes together about 3.
  FunDB's time went mostly to network calls and to handing requests between Go
  and FoundationDB's C client.
* **Ranges and writes narrow the gap.** A range of 100 rows is one request, and
  a FunDB transaction buffers its writes and sends them in one commit.
* **Conflicts are retried, not waited for.** On hot rows FunDB returned a
  deadlock error (1213) about 1,500 times in 20 seconds, for 4% of
  transactions, and sysbench ran those again. With even access it was 0.2% at
  256 threads. Percona Server had none.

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
| 256 | 164,851 | 92,100 | 1,248.19 |
| 64, hot rows | 140,969 | 178,169 | 23.85 |

The drop at 256 threads appeared in both rounds. Its cause was not investigated.

## Setup

* One virtual machine with 16 dedicated AMD EPYC Milan vCPUs and 64 GB of
  memory ran sysbench and the database together, one database at a time. The
  data fits in memory.
* Percona Server 9.7.4-4 with InnoDB. `percona-server.cnf` lists every changed
  setting: 16 GB buffer pool, 8 GB redo log, 1,000 connections, TLS and the X
  plugin off. Everything else is at its default.
* FunDB at commit `dad62b4`, FoundationDB 9.0.0 (`f47553d`) with one copy of the
  data, the `ssd-2` engine and 9 processes: 1 log, 4 storage, 4 stateless. The
  only changed FunDB settings are 4 FoundationDB client threads
  (`-fdb-client-threads 4 -fdb-client-library ...`); 8 and 12 were slower.
* Loading the 1 million rows took 10 seconds in Percona Server and 28 in FunDB.

`compare.sh` runs the comparison.
[results/2026-12-28-percona-server.tsv](results/2026-12-28-percona-server.tsv)
has every run, with CPU use and retries.
