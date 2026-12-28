# FunDB

FunDB is an experimental MySQL-compatible database built on the
[FoundationDB](https://github.com/apple/foundationdb) engine. Clients connect
with the MySQL protocol; rows, indexes and transactions live in FoundationDB.
FunDB servers keep no data of their own, so you can run several against one cluster.

FoundationDB is used as is: it is a submodule pinned to a commit of its `main`
branch (9.0.0, `f47553d`), built from unmodified source.

> **Status: early version, not for production.** Its goal so far is to run
> sysbench's OLTP tests and TPC-C. The code, tests and measurements were produced with an
> AI assistant and have not been reviewed in detail by a person, so they may
> contain mistakes. Please report what you find.

## What works

* The sysbench 1.0 OLTP tests: `prepare` with secondary indexes,
  `oltp_point_select`, `oltp_read_only`, `oltp_read_write`, `oltp_write_only`,
  `oltp_update_index`, `oltp_update_non_index`, `oltp_insert`, `cleanup`
* TPC-C without stored procedures, [in three implementations](#tpc-c), including
  their consistency checks
* `SELECT` with inner, left and right joins, `GROUP BY`, `HAVING`, `DISTINCT`,
  `ORDER BY`, `LIMIT`, aggregate functions, derived tables, and scalar, `IN` and
  `EXISTS` subqueries, using primary and secondary indexes
* `INSERT ... VALUES`, `INSERT ... SELECT`, and `UPDATE` and `DELETE` on one table
* Transactions (`REPEATABLE READ` and `SERIALIZABLE`) with row locks,
  `SELECT ... FOR UPDATE [NOWAIT]` and deadlock detection
* `AUTO_INCREMENT`, unique and non-unique secondary indexes, and index creation
  while the table is being written
* Integers, `DECIMAL`, `CHAR`, `VARCHAR`, `TEXT`, `DATETIME` and `TIMESTAMP`, with
  strict SQL mode checks. Text is Unicode only (utf8mb4) and is sorted and
  compared exactly as MySQL's default collation, `utf8mb4_0900_ai_ci`, does.
* Text protocol and prepared statements

Not yet: foreign keys, `ALTER TABLE`, `REPLACE`, `INSERT IGNORE`,
`ON DUPLICATE KEY UPDATE`, `UNION`, `LIKE`, window functions, savepoints,
`READ COMMITTED`, `SKIP LOCKED`, other data types and collations, privileges
beyond one user. Anything unsupported returns an error rather than a wrong
result.

Differences that applications notice:

* A transaction can last 5 seconds and write 10 MB at most, which are
  FoundationDB's limits. A single long query is bound by the 5 seconds too.
* `SET fundb_bulk_load = ON` lets a session load more than that in one
  transaction: FunDB then commits it in parts, so `ROLLBACK` undoes only the
  last part.
* Row locks work within one FunDB server. Between servers, and for ranges of
  rows, a conflict shows up as error 1213 at `COMMIT`; applications should run
  the transaction again, as they would after a MySQL deadlock.

See [docs/design.md](docs/design.md) for how it all works.

## Build and run

You need Linux x86-64, Docker, a C compiler and Go 1.27. Building FoundationDB
took about 13 minutes on 16 cores and needs about 2 GB of memory per parallel
job; set `JOBS` to limit them.

```bash
git clone https://github.com/Percona-Lab/FunDB && cd FunDB
make fdb       # FoundationDB, in its official build image
make build     # bin/fundb
make test      # starts a temporary FoundationDB cluster by itself
               # MYSQL_DSN='user:password@tcp(host:3306)/' also compares query
               # results with that MySQL server, in a temporary database

scripts/cluster.sh start /tmp/fundb-data     # a local FoundationDB cluster
bin/fundb -cluster-file /tmp/fundb-data/fdb.cluster
mysql -h127.0.0.1 -uroot
```

FunDB listens on 127.0.0.1:3306 with user `root` and no password. To listen on
other addresses, set `FUNDB_PASSWORD`. `bin/fundb -h` lists all options.

## sysbench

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

In a [comparison with Percona Server 9.7](bench/README.md) on one machine and a
table of 1M rows, FunDB reached about a third of its throughput in
`oltp_read_write` and between 1/19 and 1/5 in `oltp_point_select`.

Read the table as a first baseline, not as FoundationDB's limits. One virtual
machine (16 dedicated AMD EPYC Milan vCPUs, 64 GB) ran sysbench 1.0.20, FunDB
and FoundationDB together. The cluster had 9 processes (1 log, 4 storage,
4 stateless), one copy of the data and the `ssd-2` engine, as
`scripts/cluster.sh` sets up. The data (4 tables of 1M rows, uniform access)
fits in memory. The right-hand columns add only
`-fdb-client-threads 6 -fdb-client-library build/fdb/dist/lib/libfdb_c.so`.

## TPC-C

[bench/tpcc.sh](bench/tpcc.sh) runs [sysbench-tpcc](https://github.com/Percona-Lab/sysbench-tpcc):

```bash
export SYSBENCH_TPCC=/path/to/sysbench-tpcc SCALE=10   # warehouses
bench/tpcc.sh prepare
bench/tpcc.sh run 16 60        # threads, seconds
bench/tpcc.sh check            # TPC-C's consistency conditions
```

@@TPCC@@

## License

Apache License 2.0, the same as FoundationDB.
