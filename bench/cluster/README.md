# TPC-C and analytical queries on a cluster: FunDB, Vitess, TiDB, OceanBase and Percona Server

Measured on 2026-12-29 and 30 with the method of our earlier
[MySQL sharding comparison](https://github.com/Percona-Lab/mysql-sharding-testing).

> The tests, measurements and this text were produced with an AI assistant and
> only spot-checked by a person. They may contain mistakes.

New orders per minute (tpmC) with 200 warehouses, about 20 GB of data:

| Client threads | 16 | 64 | 256 |
|---|---:|---:|---:|
| Percona Server, one server with 16 vCPUs | 77,363 | 118,924 | 125,605 |
| Vitess, 4 data nodes with 4 vCPUs each | 27,610 | 62,739 | **86,581** |
| **FunDB**, 4 data nodes, second run | **32,580** | **66,128** | 81,824 |
| **FunDB**, 4 data nodes, first run | 31,691 | 63,271 | 78,554 |
| TiDB, 4 data nodes | 26,228 | 50,442 | 55,374 |
| OceanBase, 4 data nodes | 29,536 | 52,146 | 54,705 |
| Percona Server, one data node | 35,366 | 36,861 | 33,204 |

* **FunDB and Vitess are close.** FunDB was 15 to 18% faster with 16 threads and 1 to 5%
  with 64. Vitess was 6 to 10% faster with 256, where one FunDB server runs out of CPU.
  A difference of a few percent between single runs means little.
* **FunDB was faster than TiDB and OceanBase**: by 21 to 48% over TiDB, and by 7 to 50%
  over OceanBase.
* **One larger server beat every cluster**, FunDB by 1.5 to 2.4 times. It has the same 16
  vCPUs as the four data nodes together, and needs no machine for the SQL layer. A
  cluster pays off when data or load outgrow one machine, or when it has to survive
  losing one. This test shows neither.
* Only FunDB was run twice. In its first run FoundationDB was still spreading the freshly
  loaded data; the second one started 15 minutes after that had settled.

## Latency and CPU

Latency of new-order transactions, and CPU time of all database processes per
transaction (of any type) with 64 threads:

| | Average ms, 16 / 64 / 256 threads | p99 ms, 16 / 64 / 256 threads | CPU ms per transaction |
|---|---:|---:|---|
| Percona Server, 16 vCPUs | 7.0 / 17.5 / 63.3 | 11.0 / 113.2 / 176.2 | 2.8 |
| Vitess | 21.1 / 37.2 / 106.2 | 31.5 / 75.5 / 268.4 | 9.4 (vtgate 4.3, vttablet 2.8, MySQL 2.3) |
| FunDB, second run | 16.2 / 31.4 / 100.3 | 26.2 / 62.9 / 243.3 | 8.9 (FunDB 5.2, FoundationDB 3.6) |
| TiDB | 18.5 / 37.6 / 130.4 | 27.3 / 67.1 / 268.4 | 14.5 (tidb-server 7.8, TiKV 6.4, PD 0.3) |
| OceanBase | 19.6 / 44.0 / 159.0 | 41.9 / 142.6 / 838.9 | 10.2 (observer 7.0, OBProxy 3.2) |
| Percona Server, one data node | 15.2 / 58.2 / 246.0 | 29.4 / 151.0 / 805.3 | 2.8 |

What limited each system with 256 threads:

| | Machine of the SQL layer | Data nodes |
|---|---:|---:|
| FunDB, second run | **93%** | 51 to 84% |
| Vitess | 74% | **90 to 93%** |
| TiDB | **99%** | 73 to 90% |
| OceanBase | 47% | **87 to 97%** |

FoundationDB does not load its nodes evenly here: the busiest did 1.6 times the work of
the least busy one.

## Correct answers to queries over all shards

The 22 analytical queries of CH-benCHmark and 12 of our own that join, group, sort and
count across shards, on 10 warehouses. Each answer is compared with that of one Percona
Server 9.7.4-4, row by row.

| | Correct | Wrong | Error | Slowest query |
|---|---:|---:|---:|---:|
| **FunDB** | **34** | 0 | 0 | 3.7 s |
| OceanBase | **34** | 0 | 0 | 1.9 s |
| TiDB | **34** | 0 | 0 | 8.1 s |
| Vitess, OLAP mode | 28 | **1** | 4, and 1 stopped after 300 s | 260 s |
| Vitess, default (OLTP) mode | 19 | **1** | 14 | 4.3 s |

* **CH query 13 returns wrong rows on Vitess, without an error**, in both modes: 3,295
  and 10,004 rows instead of 25. It counts orders per customer in a subquery and then
  customers per count.
* Of the errors in the default mode 12 are Vitess' limit of 10,000 rows that one shard may
  return, which is a setting and was left at its default. In OLAP mode it still stopped 2
  queries. The other two errors, in both modes, are an internal planner error (`VT13001`,
  CH query 17) and window functions over several shards, which Vitess does not support.
* In CH query 8 Vitess rounded an average to 0.0423 where the others return 0.042299. It
  is counted as correct.
* All 34 finished on FunDB within FoundationDB's limit of 5 seconds at this size. They
  need not at a larger one.
* CH queries 11, 21 and 22 return no rows on this data, so they prove little.
* Times are of single runs, with the data in memory.

## Consistency

Before and after the runs `check.py` read all warehouses and compared orders, order
lines, stock, payments and balances: 24 checks. Every system passed all of them.
At most 0.05% of the transactions failed. For Percona Server on one data node the disk
ran full during the run with 256 threads, so that run and its check were repeated.

## Compared with a day earlier

The same test on 2026-12-28 and 29, on other machines of the same type, without
OceanBase:

| Client threads | 16 | 64 | 256 |
|---|---:|---:|---:|
| Percona Server, one server with 16 vCPUs | 82,005 | 129,085 | 139,349 |
| FunDB | 35,203 | 74,504 | 94,928 |
| Vitess | 29,364 | 65,739 | 89,783 |
| TiDB | 26,853 | 52,626 | 59,368 |
| Percona Server, one data node | 33,991 | 35,034 | 32,583 |

Percona Server with 16 vCPUs lost 6 to 10% and Vitess 4 to 6% without any change to
them, so these machines were probably slower. FunDB lost 7 to 14% (second run). A part of that is its own: the
features added in between (accounts and privileges, `KILL` and time limits, exact row
counts) cost about 7% more CPU time per transaction, measured separately with both
versions on one machine.

## Two machines for the SQL layer (2026-12-29)

Shorter runs, 5 minutes each after a warm-up of 3, with a second FunDB server, vtgate
or tidb-server. It shared its machine with the load generator.
The first column is from the main runs of that day.

| | 1 machine, 256 threads | 2 machines, 256 threads | 2 machines, 512 threads | Failed transactions with 2, 256 / 512 threads |
|---|---:|---:|---:|---:|
| FunDB | 94,928 | 106,303 | 98,292 | 6.8% / 6.4% |
| Vitess | 89,783 | 87,919 | 92,327 | 0.02% / 0.04% |
| TiDB | 59,368 | 70,421 | 58,130 | 0.02% / 0.07% |

**FunDB's failures are its main weakness here.** Its row locks work within one FunDB
server. Two servers notice a conflict only at `COMMIT`, which then returns error 1213,
and the application has to run the transaction again. tpmC counts only transactions
that succeeded. With one FunDB server at most 0.01% failed.

## Percona Server without the binary log (2026-12-29)

FunDB and TiDB write no binary log by default. Without it Percona Server reached (same
short runs):

| | 64 threads | 256 threads |
|---|---:|---:|
| 16 vCPUs | 152,891 | 144,386 |
| One data node | 39,040 | 35,577 |

## Setup

* **Machines** (Akamai/Linode, Chicago, dedicated AMD EPYC 9845 vCPUs, local
  storage, private network): 4 data nodes with 4 vCPUs and 16 GB, one machine with 16
  vCPUs and 32 GB for the SQL layer, and one more like it for the load generator. The
  larger Percona Server ran on a machine like the last two. One system ran at a time.
* **Durability:** every system syncs each commit to disk and keeps **one copy** of the
  data. In production all of them would keep more, which costs each of them speed.
* **Load:** [go-tpc](https://github.com/pingcap/go-tpc) 1.0.13 with `go-tpc.patch`, which
  only matters for loading shards. 5 minutes of warm-up with 64 threads, then 10
  minutes with 64, 3 with 16 and 5 with 256 (on 2026-12-28 and 29: 10, 20, 4 and
  10 minutes). No think time. Default isolation (`REPEATABLE READ`) everywhere. Each
  number is one run.
* The data had grown a little during tuning before the measured runs, by different
  amounts.

What was changed from the defaults:

| System | Settings |
|---|---|
| Percona Server 9.7.4-4 | `percona-server.cnf`: buffer pool 11 GB, redo log 8 GB, `innodb_io_capacity` 5000/10000, GTIDs, more connections, prepared statements and open tables. With 16 vCPUs: buffer pool 24 GB |
| Vitess 24.0.6 | One shard of 50 warehouses per data node, on Percona Server 9.7.4-4 with the settings above. `item` is on every shard. Tablets: pools of 64 connections, transaction limit 300, transaction pool timeout 10 s. Transactions over several shards are **not atomic** in the default mode, which was used; they are in FunDB, TiDB and OceanBase. For the query test `vschema-chq.json` lists all columns, without which Vitess refuses more queries |
| TiDB 8.5.8 | One replica, log level `warn`. Turning off execution statistics, statement summary, slow log and automatic `ANALYZE`, and turning on the instance plan cache, brought nothing, so the defaults were kept |
| OceanBase CE 4.4.2.3, OBProxy 4.4.1 | `ob.yaml`, `ob_schema.sql`, `obset.sh`. One server per data node, all in one zone, which means one copy. 13 GB of memory each, of which 2 GB for the system tenant. One tenant with 4 units of 7 CPUs and 9 GB (`cpu_count` 16), scenario `express_oltp`. 40 hash partitions by warehouse in one table group, `item` duplicated on all servers. SQL audit, performance events and trace log off, log level `ERROR`, as its own deployer does for TPC-C. OBProxy with 4 GB and no compression. `open_cursors` 5000, because the default of 50 failed 1.9% of the transactions. Tenants with 4, 7 or 14 CPUs did 58,000 to 66,000 tpmC in short runs with 256 threads, not more than usual variation |
| FunDB of 2026-12-29 (just before `ff7e04e`; the day before `ba3868e`), FoundationDB 9.0.0 (`f47553d`) | `ssd-redwood-1`; per data node 1 log, 1 stateless and 2 storage processes with 3 GB of page cache each; 7 FoundationDB client threads (`-fdb-client-threads 7`). In short runs with 256 threads 7 did 100,000 tpmC, 10 did 95,000 and 4 did 78,000 |

Each system got only a few short tuning runs, and FunDB got the most. An expert in one
of them may get more out of it.

`main.sh` and `extra.sh` run everything, `sys.sh` starts and stops the systems.
`ob.sh` and `load2.sh` set up OceanBase and load the data, `chq.sh` runs the queries.
Every run is in [2026-12-30-tpcc-cluster.tsv](../results/2026-12-30-tpcc-cluster.tsv)
(`m1`: main, `m1b`: repeated, `m2`: second run of FunDB) and
[2026-12-29-tpcc-cluster.tsv](../results/2026-12-29-tpcc-cluster.tsv) (`m1`, `two`: two
SQL machines, `nobinlog`).
