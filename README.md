# FunDB

FunDB is an experimental MySQL-compatible database built on the
[FoundationDB](https://github.com/apple/foundationdb) engine. Clients connect
with the MySQL protocol; rows, indexes and transactions live in FoundationDB.
FunDB servers keep no data of their own, so you can run several against one cluster.

FoundationDB is used as is: it is a submodule pinned to a commit of its `main`
branch (9.0.0, `f47553d`), built from unmodified source.

> **Status: early version, not for production.** Its goal so far is to run
> sysbench's OLTP tests. The code, tests and measurements were produced with an
> AI assistant and have not been reviewed in detail by a person, so they may
> contain mistakes. Please report what you find.

## What works

* The sysbench 1.0 OLTP tests: `prepare` with secondary indexes,
  `oltp_point_select`, `oltp_read_only`, `oltp_read_write`, `oltp_write_only`,
  `oltp_update_index`, `oltp_update_non_index`, `oltp_insert`, `cleanup`
* `SELECT` on one table with `ORDER BY`, `DISTINCT` and `LIMIT`, or with
  `COUNT`, `SUM`, `MIN` and `MAX` over the whole result
* `INSERT`, `UPDATE` and `DELETE` on one table
* `WHERE` with comparisons on integer columns joined by `AND`; conditions on
  the primary key decide which rows are read
* Transactions (`REPEATABLE READ` and `SERIALIZABLE`), `AUTO_INCREMENT`,
  unique and non-unique secondary indexes, and index creation while the table
  is being written
* Integer types, `CHAR` and `VARCHAR`, with strict SQL mode checks. Text is
  Unicode only (utf8mb4) and is sorted and compared exactly as MySQL's default
  collation, `utf8mb4_0900_ai_ci`, does.
* Text protocol and prepared statements

Not yet: joins, `GROUP BY`, `AVG`, `IN`/`OR`, conditions or keys on text, other
data types, `ALTER TABLE`, use of secondary indexes for reads, privileges
beyond one user. Anything unsupported returns an error rather
than a wrong result.

FoundationDB resolves conflicts at commit instead of waiting for locks:
applications should retry error 1213, as they would after a MySQL deadlock.
A transaction can last 5 seconds and write 10 MB at most. See
[docs/design.md](docs/design.md) for how it all works.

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

## License

Apache License 2.0, the same as FoundationDB.
