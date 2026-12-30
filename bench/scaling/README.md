# Scaling: more servers, a growing and shrinking cluster, lock modes, tenants

Measured on 2026-12-30 with FunDB on FoundationDB 9.0.0.

> The tests, measurements and this text were produced with an AI assistant and
> only spot-checked by a person. They may contain mistakes.

* FunDB scales by adding both kinds of machines: from 1 FunDB server and 3 data machines to 3 and 6, TPC-C went from 61,500 to 140,900 tpmC.
* A cluster grows from 3 to 6 machines under full load in about 3 minutes. Throughput falls for the first two minutes, then
  settles 60 to 75% higher than before.
* Shrinking it works under load too, but takes longer, because the machines that stay have to do it all.
* Row locks shared by all FunDB servers cost 6 to 10% of the throughput of TPC-C and avoid nearly all failed transactions.

## More FunDB servers and more data machines

Each FunDB server got the same load: 64 client threads for TPC-C and `oltp_read_write`, 256 for point selects. Lock mode `LOCAL`.

| Data machines | FunDB servers | TPC-C tpmC | failed | `oltp_read_write` QPS | Point selects/s |
|---:|---:|---:|---:|---:|---:|
| 3 | 1 | 61,513 | 0.05% | 39,967 | 55,915 |
| 3 | 2 | 90,904 | 9.5% | 54,600 | 92,238 |
| 3 | 3 | 78,515 | 14.4% | 55,788 | 120,859 |
| 6 | 1 | 71,345 | 0.04% | 46,855 | 54,084 |
| 6 | 2 | 114,809 | 9.4% | 79,743 | 105,118 |
| 6 | 3 | 140,895 | 16.7% | 90,291 | 132,816 |

What limits:

* With one FunDB server and 6 data machines, it is that server: its machine is 80 to 84% busy, the data machines 50 to 70%.
* With 3 data machines and more than one FunDB server, it is the data machines, at 77 to 93%. A third FunDB server then adds
  only conflicts to TPC-C.
* The load generator was 91% busy with 768 clients that read single rows, so that last number may be too low.

"Failed" are transactions that ended with error 1213 and would have to be repeated; tpmC counts only those that succeeded. In
`LOCAL` mode, FunDB servers do not know each other's row locks. The next section shows how to avoid the failures.

## Lock modes

TPC-C, 6 data machines, 64 client threads per FunDB server, 45 seconds each. All three servers shared locks (`-peer-listen`), also when only one or two had clients.

| `fundb_lock_mode` | 1 server | 2 servers | 3 servers |
|---|---:|---:|---:|
| `PESSIMISTIC`: locks of all servers | 71,481 | 114,259 | 139,816 |
| failed | 0.08% | 0.06% | 0.07% |
| `LOCAL`: locks of the same server | 82,118 | 123,246 | 150,019 |
| failed | 0.04% | 9.7% | 16.9% |
| `OPTIMISTIC`: none | 74,788 | 120,917 | 146,235 |
| failed | 9.6% | 17.0% | 23.0% |

`PESSIMISTIC` first asked for one lock after the other and reached 53,951, 94,665 and 118,114 tpmC. Asking for the locks of a statement together,
and at the same time as reading its rows, gave 10 to 20% more. FunDB's own client layer for FoundationDB, which releases memory at once instead of leaving it to
Go's garbage collector, and pools of parsers and buffers gave another 7 to 10%, and `LOCAL` and `OPTIMISTIC` 6 to 14%.

go-tpc does not repeat failed transactions. An application that does so has their work twice, so the advantage of `PESSIMISTIC` is larger there than the table shows.

## Growing under load

TPC-C with 96 threads on three FunDB servers goes on while three data machines join the three that are there. "0" is the moment they start.

| | At full load, 96 threads | Same, new machines fetch at a limited rate | At moderate load, 24 threads |
|---|---:|---:|---:|
| tpmC before | 60,201 | 72,617 (falling to 60,000) | 41,343 |
| 0 to 30 seconds | 74,000 | 35,000 | 40,000 |
| 30 to 60 | 52,000 | 78,000 | 40,000 |
| 60 to 90 | 60,000 | 61,000 | 37,000 |
| 90 to 120 | 67,000 | 50,000 | 40,000 |
| 120 to 150 | 78,000 | 59,000 | 41,000 |
| 150 to 180 | 104,000 | 87,000 | 44,000 |
| later | 106,201 | 100,800 | 48,599 |
| slowest 5 seconds | 34,512 | 6,516 | 34,992 |
| p99 of a new order before / after | 76 / 44 ms | 67 / 46 ms | 32 / 26 ms |
| Lock mode | `LOCAL` | `LOCAL` | `PESSIMISTIC` |

* The first three machines were at their limit (98% CPU of the storage processes), which is the worst time to grow: they have to send half of their data
  to the new ones besides their work.
* All data was in its place after about 150 seconds, when throughput reached its new level. FoundationDB goes on with single small moves afterwards.
* In the second run the new machines were told to fetch 10 MB/s per storage process at most (`--knob_storage_fetch_keys_rate_limit=10`). That did not help:
  throughput was low for as long as the data moved, which took longer.

## Shrinking under load

The three machines are emptied with `exclude`, then stopped.

| | At full load, 96 threads | At moderate load, 24 threads |
|---|---:|---:|
| tpmC before | 102,599 | 47,649 |
| while data moves | 79,299, falling from 99,000 to 57,000 | 37,334 |
| slowest 5 seconds | 51,420 | 27,384 |
| after, with 3 machines | 56,931 | 40,841 |
| p99 of a new order before / meanwhile / after | 46 / 61 / 76 ms | 24 / 46 / 29 ms |
| time until the machines were empty | **675 s** | **114 s** |

At full load, the machines that stay soon have no CPU left for fetching data, and the more they take over the less there is. So the same move took six times as long.

Adding or removing machines interrupts commits for a moment, because FoundationDB arranges its processes anew. In each of these runs about one transaction per
client connection ended with error 1180, which says that the outcome of its `COMMIT` is not known.

## Schema changes under load

sysbench `oltp_read_write` with 96 threads on three FunDB servers and 6 data machines reads and writes 8 tables of 1 million rows. One of
the tables is changed meanwhile.

| | Takes | sysbench before | Meanwhile | p95 before / meanwhile |
|---|---:|---:|---:|---:|
| `ALTER TABLE ... MODIFY k BIGINT`, was `INT` | at once | 73,000 QPS | 73,000 QPS | 34 / 34 ms |
| `CREATE INDEX ... (c(20))` | 15 s | 72,000 QPS | 51,000 to 55,000 QPS | 35 / 66 ms |
| `ALTER TABLE ... MODIFY k VARCHAR(20)`, was `INT`: writes all rows anew | 42 s | 69,000 QPS | 46,000 to 50,000 QPS | 37 / 73 ms |

Statements on the table go on all the time. When the rewritten table took the place of the old one, 115 transactions ended with error 1213, and about 60 at each of the start and end of the index. sysbench repeats them.

## Many connections

One FunDB server (16 vCPUs, 32 GB) with connections that each read one row by its key every 5 seconds. On the side, sysbench runs with 64 more connections.

| Connections with little load | Their queries/s | p50 ms | p99 ms | p99.9 ms | FunDB's memory | FunDB's CPU cores | `oltp_point_select` beside them, QPS | `oltp_read_write` beside them, QPS |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 | | | | | 0.2 GB | 0 | 29,466 | 49,602 |
| 10,000 | 2,000 | 1.6 | 3 | 4 | 1.0 GB | 1.3 | 27,710 | 47,101 |
| 20,000 | 4,000 | 1.7 | 2 | 5 | 1.5 GB | 2.5 | 27,498 | 44,853 |
| 50,000 | 10,000 | 1.9 | 3 | 8 | 2.9 GB | 5.7 | 25,866 | 36,618 |
| 100,000 | 20,000 | 2.3 | 10 to 92 | 16 to 150 | 3.8 GB | 9.5 | 20,433 | 22,162 |

* No connection was refused and no query failed. 100,000 connections from two machines were open after 10 seconds.
* Latency and memory are from before sysbench starts. Latencies are per 10 seconds, the worst of these with up to 50,000 connections and the range with
  100,000. With sysbench beside 100,000 connections all processors were busy; one window then had a p95 of 447 ms.
* An open connection costs about 35 KB of memory and no CPU time. The processors are busy with the queries: about 0.5 ms for each that comes alone. At
  100,000 connections they are what is left for others.
* Before this test, FunDB used 120 KB for each connection and several times that in garbage. It took 28 GB for 50,000 connections, and was killed for lack of
  memory when sysbench started. `conns.sh` is the test.

## Tenants

Two tenants on 3 data machines, each with 2 sysbench tables of 200,000 rows, `oltp_read_write`: a quiet one with 16 threads and a noisy one with 256.

| | Quiet tenant, QPS | p95 ms | Noisy tenant, QPS |
|---|---:|---:|---:|
| alone | 20,754 | 18 | |
| both in one FunDB process | 8,244 | 67 | 41,880 |
| in processes on two machines | 9,929 | 59 | 52,048 |

Processes of their own help little here, because both tenants still share the data machines, which were the bottleneck. A limit on what a tenant
may ask for protects the others in both places. The same tenants in one process, with 6 data machines:

| | Quiet tenant, QPS | p95 ms | Noisy tenant, QPS |
|---|---:|---:|---:|
| alone | 21,559 | 18 | |
| both, no limit | 6,437 | 83 | 53,424 |
| noisy one with a limit of 3,000 request units per second | 17,569 | 38 | 11,000 after the first 10 seconds |

With the limit, the noisy tenant used 3,107 units per second. For the first 10 seconds it got more, from what it had saved up; a tenant could save 5 seconds' worth then, now it is 15 minutes unless `BURST_SECONDS` says less.

**Idle tenants** are cheap: with 100 more of them, one FunDB process used 0.2 instead of 0.02 CPU cores and 862 instead of 220 MB of memory, and FoundationDB
got 2 small transactions per second for each.

## Setup

* **Machines** (Akamai/Linode, Chicago, dedicated AMD EPYC 9845 vCPUs, local storage, private network): 6 data nodes with 4 vCPUs and 16 GB; three with 16 vCPUs and
  32 GB for FunDB; one with 8 vCPUs and 16 GB for the load.
* **FoundationDB:** two copies of all data (`double`), `ssd-redwood-1`, on each data node one process each of the classes `log` and `stateless` and two of `storage` with
  `cache-memory` 3 GiB. No other settings were changed, except in the second run of growing.
* **FunDB:** `-fdb-client-threads 7`, `-fdb-client-library`, and `-peer-listen` for the lock modes. The binary log was off.
* **Data:** TPC-C with 100 warehouses (go-tpc 1.0.13) and 8 sysbench tables with 1 million rows each: 7 to 9 GB per data machine with 3 of them. It grew during
  the tests, as TPC-C adds orders.
* Each number is one run. Where a run was repeated, results differed by 1 to 2%.

`fdb.sh` starts FoundationDB on the nodes, `sql.sh` FunDB, `matrix.sh` measures the first table and `locks.sh` the second, `move.sh` grows and shrinks, `ddl.sh` changes tables, `tenants.sh`
is about tenants. They expect host names as in `~/.ssh/config` and the password in `.pw`.
