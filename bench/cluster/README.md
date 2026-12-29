# TPC-C on a cluster: FunDB, Vitess, TiDB and Percona Server

Measured on 2026-12-28 and 29 with the method of our earlier
[MySQL sharding comparison](https://github.com/Percona-Lab/mysql-sharding-testing).

> The tests, measurements and this text were produced with an AI assistant and
> only spot-checked by a person. They may contain mistakes.

New orders per minute (tpmC) with 200 warehouses, about 20 GB of data:

| Client threads | 16 | 64 | 256 |
|---|---:|---:|---:|
| Percona Server, one server with 16 vCPUs | 82,005 | 129,085 | 139,349 |
| **FunDB**, 4 data nodes with 4 vCPUs each | 35,203 | 74,504 | 94,928 |
| Vitess, 4 data nodes | 29,364 | 65,739 | 89,783 |
| TiDB, 4 data nodes | 26,853 | 52,626 | 59,368 |
| Percona Server, one data node | 33,991 | 35,034 | 32,583 |

* **FunDB was the fastest of the three clusters**, by 6 to 20% over Vitess and 31 to
  60% over TiDB, and delivered 2.1 to 2.9 times as much as one data node from 64
  threads on.
* **One larger server beat every cluster.** With the same 16 vCPUs as the four data
  nodes together, and without a machine for the SQL layer, Percona Server did 1.5 to
  2.3 times as much as FunDB. A cluster pays off when data or load outgrow one
  machine, or when it has to survive losing one. This test shows neither.

## Latency and CPU

Latency of new-order transactions, and CPU time of all database processes per
transaction (of any type) with 64 threads:

| | Average ms, 16 / 64 / 256 threads | p99 ms, 16 / 64 / 256 threads | CPU ms per transaction |
|---|---:|---:|---|
| Percona Server, 16 vCPUs | 6.6 / 16.2 / 56.9 | 11.0 / 113.2 / 159.4 | 2.6 |
| FunDB | 14.8 / 27.7 / 87.4 | 23.1 / 54.5 / 209.7 | 8.1 (FunDB 4.5, FoundationDB 3.6) |
| Vitess | 19.8 / 35.5 / 102.0 | 29.4 / 75.5 / 285.2 | 8.7 (vtgate 3.7, vttablet 2.7, MySQL 2.3) |
| TiDB | 17.9 / 34.7 / 117.9 | 29.4 / 60.8 / 260.0 | 14.0 (tidb-server 7.0, TiKV 6.7, PD 0.2) |
| Percona Server, one data node | 15.8 / 61.1 / 252.2 | 31.5 / 151.0 / 805.3 | 3.0 |

With 256 threads FunDB was limited by its SQL layer (93% of 16 vCPUs, data nodes 71
to 81%), Vitess by the data nodes (92 to 95%), and TiDB by both (SQL layer 98%, data
nodes 80 to 94%).

## Two machines for the SQL layer

Shorter runs, 5 minutes each after a warm-up of 3, with a second FunDB server, vtgate
or tidb-server. It shared its machine with the load generator.

| | 1 machine, 256 threads | 2 machines, 256 threads | 2 machines, 512 threads | Failed transactions with 2, 256 / 512 threads |
|---|---:|---:|---:|---:|
| FunDB | 94,928 | 106,303 | 98,292 | 6.8% / 6.4% |
| Vitess | 89,783 | 87,919 | 92,327 | 0.02% / 0.04% |
| TiDB | 59,368 | 70,421 | 58,130 | 0.02% / 0.07% |

**FunDB's failures are its main weakness here.** Its row locks work within one FunDB
server. Two servers notice a conflict only at `COMMIT`, which then returns error 1213,
and the application has to run the transaction again. tpmC counts only transactions
that succeeded. With one FunDB server at most 0.01% failed.

## Percona Server without the binary log

FunDB and TiDB write no binary log by default. Without it Percona Server reached (same
short runs):

| | 64 threads | 256 threads |
|---|---:|---:|
| 16 vCPUs | 152,891 | 144,386 |
| One data node | 39,040 | 35,577 |

## Consistency

Before and after the runs `check.py` read all warehouses and compared orders, order
lines, stock, payments and balances: 24 checks. Every system passed all of them.
Vitess was checked before and after its runs with two vtgates only, because in the
main runs the checker failed on Vitess' limit of 10,000 rows per result. The first of
those checks already covers what the main runs left behind: no order, line, payment
total or delivery was inconsistent.

## Setup

* **Machines** (Akamai/Linode, Chicago, dedicated AMD EPYC 9845 vCPUs, local
  storage, private network): 4 data nodes with 4 vCPUs and 16 GB, one machine with 16
  vCPUs and 32 GB for the SQL layer, and one more like it for the load generator. The
  larger Percona Server ran on a machine like the last two. One system ran at a time.
* **Durability:** every system syncs each commit to disk and keeps **one copy** of the
  data. In production all of them would keep more, which costs each of them speed.
* **Load:** [go-tpc](https://github.com/pingcap/go-tpc) 1.0.13 with `go-tpc.patch`, which
  only matters for loading shards. 10 minutes of warm-up with 64 threads, then 20
  minutes with 64, 4 with 16 and 10 with 256. No think time. Default isolation
  (`REPEATABLE READ`) everywhere. Each number is one run.
* The data had grown a little during tuning before the measured runs, by different
  amounts.

What was changed from the defaults:

| System | Settings |
|---|---|
| Percona Server 9.7.4-4 | `percona-server.cnf`: buffer pool 11 GB, redo log 8 GB, `innodb_io_capacity` 5000/10000, GTIDs, more connections, prepared statements and open tables. With 16 vCPUs: buffer pool 24 GB |
| Vitess 24.0.6 | One shard of 50 warehouses per data node, on Percona Server 9.7.4-4 with the settings above. `item` is on every shard. Tablets: pools of 64 connections, transaction limit 300, transaction pool timeout 10 s. Transactions over several shards are **not atomic** in the default mode, which was used; they are in FunDB and TiDB |
| TiDB 8.5.8 | One replica, log level `warn`. Turning off execution statistics, statement summary, slow log and automatic `ANALYZE`, and turning on the instance plan cache, brought nothing, so the defaults were kept |
| FunDB `ba3868e`, FoundationDB 9.0.0 (`f47553d`) | `ssd-redwood-1`; per data node 1 log, 1 stateless and 2 storage processes with 3 GB of page cache each; 7 FoundationDB client threads (`-fdb-client-threads 7`). In short runs with 256 threads 7 did 100,000 tpmC, 10 did 95,000 and 4 did 78,000 |

Each system got only a few short tuning runs, and FunDB got the most. An expert in one
of them may get more out of it.

`main.sh` and `extra.sh` run everything, `sys.sh` starts and stops the systems.
[../results/2026-12-29-tpcc-cluster.tsv](../results/2026-12-29-tpcc-cluster.tsv) has
every run (`m1`: main, `two`: two SQL machines, `nobinlog`).
