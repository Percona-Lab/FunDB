# Performance findings

What we have learned about where FunDB's time goes, with the numbers, the machine they are from and how to measure again.
Each new workload should add to this list, or show that something on it is wrong.

> This text, like FunDB's code, was written with an AI assistant and only spot-checked by a
> person. It may contain mistakes; the code decides.

**The aim:** FunDB should need little administration. It measures and adapts; people decide about behaviour, such as
[whether statements wait for locks](operations.md), not about sizes of batches. So each entry says how the number in
the code came about, and [the last section](#numbers-in-the-code) lists those that are fixed today and what could be measured instead.

**Contents:**
[How to look](#how-to-look) ·
[Where a small statement's time goes](#where-a-small-statements-time-goes) ·
[Versions and commits](#versions-and-commits) ·
[Rows by key](#rows-by-key) ·
[Ranges](#ranges) ·
[Plans](#plans) ·
[What FoundationDB could do better](#what-foundationdb-could-do-better) ·
[Ideas not built](#ideas-not-built) ·
[Numbers in the code](#numbers-in-the-code)

## How to look

First tell a bad plan from slow execution. They need different work, and the sum of a workload hides which one it is.

1. Weigh each query by how often it runs: what counts is the time added per day, not the worst ratio.
2. `EXPLAIN ANALYZE` shows the lookups and range requests of each step. Multiply them with the
   [costs](architecture.md#what-things-cost). If the time is near that, the plan does what it can and the execution is what is left.
   If another plan would have a much smaller sum, it is a plan problem.
3. Compare estimated with real rows. A wrong estimate matters only if it changes the plan.
4. Measure FoundationDB alone with [`bench/foundationdb`](../bench/foundationdb/run.sh). It uses the C library without FunDB.

**The workload behind most of these findings** is a real web application: 3,903 statements, 250 different forms with their frequencies, a
database that fits in memory. Machine A is a virtual one with 4 dedicated cores and 8 GB where FunDB, FoundationDB (one storage and one
log process) and MySQL run together, so there is no network; only one server works at a time. Of the time that this workload takes longer on
FunDB than on MySQL, about 2% came from plans that were wrong. The rest is execution, in about equal parts queries with up to 20 rows, where waits
count, and those with more, where the work per row counts.

**Where it stands.** Weighted by how often its statements run, one day of this workload takes MySQL 312 s. FunDB took 815 s before the work that
this page describes and takes 632 s after it, so about twice as long as MySQL instead of 2.6 times. Of 973 statements that were measured
with both versions in turns, 74 became more than 20% faster and none clearly slower.

## Where a small statement's time goes

"No network" does not mean no distance. InnoDB reads a row in its own memory in about a microsecond. FunDB sends a request to
another process, over a socket, through two event loops. One point select on machine A, 650 µs for the client:

| Part | µs |
|---|---:|
| Client to FunDB and back, measured with a `SELECT 1` | 172 |
| Waiting for FoundationDB: read version, then the row | 335 |
| Parsing, planning, the transaction, waking up goroutines | 140 |

Both requests are on their way before the first answer is there. Each needs the other process to wake up, which on a virtual machine costs more than the work itself:
about half of the 340 µs of processor time in the client's network thread are system calls. So a small statement can not get near InnoDB's time on one machine, and
the distance does not grow with a real network as much as one would expect.

## Versions and commits

**FoundationDB's client holds a request for a read version back** for up to half the time that the last answers took, in case others follow. One connection pays that each time and gains nothing.
FunDB turns it off (`grv_batch_timeout`). With many connections the batches are useful, so FunDB makes its own: if 8 transactions begin within the time that
one answer takes, the next ones share a version. None gets a version that was asked for before it began. This adapts by itself: it
measures the time of an answer and the rate of transactions.

sysbench `oltp_point_select`, machine A, queries per second:

| Connections | As it comes | Not held back | Not held back and shared |
|---:|---:|---:|---:|
| 1 | 1,492 | 1,844 | 1,817 |
| 64 | 15,400 | 13,500 | 14,600 |
| 256 | 16,400 | 12,400 | 17,100 |

Limits of 2 and 24 instead of 8 were the same or worse.

On a machine with 16 cores and 4 client threads the same holds: 12,200 became 14,200 with 8 connections, 50,500 became 46,400 with 64, and with 256 both had 74,000 to 76,000. So the
middle loses 6 to 8%, for which there is no cure yet: a limit of 32 there gave 47,400. FoundationDB's library has this setting only for the whole process.

**The commit proxy waits half a millisecond** before it commits if nothing else is going on (`commit_transaction_batch_interval_from_idle`).
`fundb-setup` and the image set it to 0: updates from one connection went from 458 to 632 per second, and 16 and 64 connections did not get slower.
A cluster that was set up by other means keeps FoundationDB's default.

## Rows by key

A row that is looked up costs 7 to 11 µs in the C library alone, when many are asked for at once, and 13 µs in FunDB (17 before). One thread does this, so it does not get faster with cores unless there are
[more client threads](../bench/README.md#more-client-threads-for-foundationdb).
InnoDB needs about 1 µs. This is the largest remaining gap for queries that look up hundreds of rows, and no plan avoids it if the rows are all over the table. What helps:

* **[Covering indexes](operations.md#covering-indexes)**: a row from a range costs less than 1 µs.
* **Asking early.** Rows are requested while the ones before them are processed, in a window of 128 that is refilled when half of it is used. A query with a `LIMIT` begins with as many rows as it wants, then four times as many, and so on.
  Before, each 128 rows were waited for before the next were asked for.
* **Reading the table once** if lookups have cost as much as that would, now also for `LEFT JOIN` and with `LIMIT`. And the reverse: a planned hash join looks rows up if fewer come than expected.
  A join that is nearly done by the planner's estimate does not change any more; without this rule, joins of several hundred rows took up to half as long again.

| Query (machine A) | Before | After |
|---|---:|---:|
| Join that looks up several thousand rows through an index | 83 ms | 31 ms |
| `LEFT JOIN` with a wrong estimate | 126 ms | 31 ms |
| Ten rows of a sorted index, with their rows | 3.3 ms | 1.9 ms |

## Ranges

* **The first step of a range was too small.** The C library's iterator mode begins with 4 kB and grows slowly: 69 kB took 7 round trips. FunDB now asks for about 31 kB in its second request,
  and then for as much as possible.
* **Large reads push small ones aside.** FoundationDB's client has one thread, and the storage server one for each process. We tried to ask for the next part of a range as soon as one
  arrives, instead of after its rows were used. Scans on an idle machine A took 1 to 7% less time. But in a test with 12 scans and joins beside large updates, small transactions fell by a third
  (3,500 to 2,300 in the same time). So FunDB does not do it. With a network between the servers the gain may be larger: measure again there.
* **Scans are as fast as FoundationDB sends.** The C library alone reads 150 to 250 MB/s of small rows with one request at a time and up to 500 MB/s with eight. Less work per row in FunDB lowered its
  processor time but not the time of a scan.
* **Recently rewritten ranges are slow.** See below: 10 to 20 times slower if the keys were cleared and written again within about 5 seconds. **Wait some seconds after a load before you measure anything**, or the numbers are wrong.

## Plans

| Finding | State |
|---|---|
| `LEFT JOIN`s and queries with `LIMIT` could not change to reading a table once | Fixed |
| `created > now() - INTERVAL 7 DAY` computed the right side for each row | Fixed: constant expressions with the time are computed once per execution |
| A view with a `UNION` joined with one row of a unique key is read whole | Open: the row is known before the plan is made, its values could go into the view |
| Skewed values in a correlated `NOT EXISTS`: 2 rows expected, 1,281 came | Open: needs the frequent values of the column |
| One lookup per row of the outer table, where neither a better index nor a smaller table exists | Not a plan problem, see [rows by key](#rows-by-key) |

## What FoundationDB could do better

Version 9.0. FunDB uses FoundationDB without changes, so these are for its developers. [`bench/foundationdb/run.sh`](../bench/foundationdb/run.sh) shows all of them without FunDB.

1. **Ranges that were cleared and written again** (`run.sh rewrite`, [#15047](https://github.com/apple/foundationdb/issues/15047)). As long as the changes are only in the storage server's memory, about 5 seconds, each row has a cleared gap behind it, and `readRange` in
   `storageserver.cpp` asks the storage engine for the keys between two gaps, which is one seek for each row. Reading 250,000 rows with 8 requests at once: 0.3 µs per row if they were only written over, 2.7 to 9 µs if they were cleared first.
2. **Reads keep changes from getting to the disk** (the same test, [#15048](https://github.com/apple/foundationdb/issues/15048)). While those reads keep the storage server's only thread busy, the changes stay in memory: the durability lag grew from 5 to 19 seconds in 20 seconds. So the reads stay slow for as long as there are enough of them.
3. **A read version that nobody else asks for** waits for company, [see above](#versions-and-commits), [#15049](https://github.com/apple/foundationdb/issues/15049).
4. **A commit from idle** waits half a millisecond, likewise, in the same report.

What it means for FunDB: whoever scans rows that were just deleted also pays for each gap. `TRUNCATE` and `DROP` are no problem, because a new table gets new keys. `DELETE` of many rows and `INSERT` of the same keys is the case to avoid just before a scan.

## Ideas not built

* **Reading only the definitions that changed.** After each schema change, every server reads the definitions of all tables again. It decodes only those that
  differ, but with 5,000 tables the reading alone takes most of the 30 ms that a `CREATE TABLE` needs, instead of 10. A list of changes, each under a key with its commit version, would
  tell a server which ones to read.
* **Dense keys as ranges.** If a join looks up ids that are close together, a range that also returns some others is cheaper than single rows, up to about a dozen for one. The
  statistics know the density of the keys.
* **`getMappedRange`** lets the storage server follow an index to the rows, one round trip instead of two. It needs index entries in FoundationDB's tuple format, and FunDB's are not.
* **A cache of rows in FunDB.** It would be the only way to InnoDB's time for hot rows, but it has to ask FoundationDB whether they are still right, which is one round trip for each transaction.

## Numbers in the code

Fixed today. Each was the best or within noise of the best on the machines named above, which is not a proof for others.

| Number | Where | Is | Could follow from |
|---|---|---|---|
| `crowd` = 8 | `store/together.go` | transactions within one answer's time before they share versions | whether the client's network thread is busy |
| `inFlight` = 128 | `sql/path.go` | rows asked for ahead | latency times the rate at which rows are used |
| `joinBatch` = 512 | `sql/run.go` | rows that a join takes in at once | the same |
| `together` = 512 bytes | `fdb/future.go` | up to which key and value share an allocation | nothing, it is about Go |
| second request for 31 kB | `fdb/range.go` | size of a range's second part | latency times throughput of ranges, both can be measured while it runs |
| no reading ahead in ranges | `fdb/range.go` | the next part is asked for when the rows are used up | the wait for a part, against how busy the client's thread and the storage servers are |
| `worthWaiting` = 4 round trips | `sql/optimize.go` | what a plan that can change to reading once has to save | the measured round trip |
| `costTrip` = 300 µs, `costPoint` = 11, `costRow` = 0.8 and others | `sql/optimize.go` | [costs of the optimizer](architecture.md#what-things-cost) | measured on the cluster in use. With a network between them a round trip is longer and a row by key the same, which moves the point where a scan is cheaper |

The costs matter most: they decide plans, and they were measured on machines without a network.
