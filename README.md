# FunDB

FunDB is a distributed database that speaks MySQL, built on the
[FoundationDB](https://github.com/apple/foundationdb) engine. Applications connect with their MySQL or MariaDB
driver. Rows, indexes and transactions live in FoundationDB, which spreads them over machines, keeps
copies and survives the loss of a machine. FunDB servers keep no data of their own: run one or many, and start and stop them freely.

FoundationDB is used as is: a submodule pinned to a commit of its `main` branch (9.0.0, `f47553d`), built from unmodified source.

> **Status: early version, not for production.** The code, tests and measurements were
> produced with an AI assistant and have not been reviewed in detail by a person,
> so they may contain mistakes. Please [report](https://github.com/Percona-Lab/FunDB/issues) what you find.

## Quick start

You need Linux x86-64 and a processor with AVX. This puts FoundationDB and FunDB with all data on one machine; there are packages for Debian and Ubuntu, and for RHEL-like systems:

```bash
apt install ./fundb_*_amd64.deb ./fundb-foundationdb_*_amd64.deb
fundb-setup single
mysql -h127.0.0.1 -uroot -p --get-server-public-key      # the password is in /etc/fundb/first-password
```

A server with 1 GB of memory is enough to start. There is also a container image. [Installing](docs/operations.md#installing) has the details, and how to set up a cluster.
If the [releases](https://github.com/Percona-Lab/FunDB/releases) have no packages yet, `packaging/build.sh` makes them after `make fdb`.

### From source

You need Docker, a C compiler and Go 1.27. Building FoundationDB took about 13 minutes on 16 cores and needs about 2 GB of memory per
parallel job; set `JOBS` to limit them.

```bash
git clone https://github.com/Percona-Lab/FunDB && cd FunDB
make fdb       # FoundationDB, in its official build image
make build     # bin/fundb
make test      # starts a temporary FoundationDB cluster by itself

scripts/cluster.sh start /tmp/fundb-data     # a local FoundationDB cluster
bin/fundb -cluster-file /tmp/fundb-data/fdb.cluster
```

The first server that uses a cluster creates the account `root`@`%`, with the password in the environment variable `FUNDB_PASSWORD` or without one. FunDB listens on
127.0.0.1:3306, and on other addresses only if that account has a password. `bin/fundb -h` lists all options.

## What works

**It follows the database you come from.** An instance behaves like [MySQL 9.7, MySQL 8.0 or MariaDB 13.1](docs/compatibility.md), also where these differ, such as in JSON,
spatial functions and types. [WordPress](docs/compatibility.md#wordpress) runs unchanged.

| | |
|---|---|
| Queries | joins, subqueries, `LATERAL`, recursive `WITH`, window functions, `JSON_TABLE`, a cost-based optimizer, large queries on all cores, [`EXPLAIN ANALYZE`](docs/operations.md#plans) |
| Tables | foreign keys, `CHECK`, generated columns, functional and descending indexes, [partitions](docs/operations.md#partitions), [compressed columns](docs/operations.md#compressed-columns); [definitions change](docs/operations.md#schema-changes) while tables are in use |
| Transactions | row locks, [all four isolation levels](docs/architecture.md#what-can-happen-at-each-level), savepoints, `SKIP LOCKED`, [XA](docs/operations.md#xa-transactions), and a [mode without waiting](docs/operations.md#row-locks) |
| Programs in the database | procedures, functions, triggers, [events](docs/operations.md#events), views, [JavaScript](docs/operations.md#javascript) |
| Search | [full text](docs/architecture.md#full-text-search), [vectors](docs/architecture.md#vector-search), [places](docs/spatial.md) with 6,380 reference systems, each with indexes that are up to date with every transaction |
| From MariaDB | [`RETURNING`, sequences, `CREATE OR REPLACE`](docs/mariadb.md) in all modes; [tables that remember what they were](docs/mariadb.md#tables-that-remember), `UUID` and `INET6`, [`sql_mode=ORACLE`](docs/mariadb.md#sql_modeoracle) with packages |
| Data in and out | [replication](docs/replication.md) from MySQL and MariaDB, and to MySQL; [`LOAD DATA`](docs/operations.md#load-data); [exports](docs/operations.md#exporting-data) to files or S3 as text, CSV, Parquet or DuckDB |
| Accounts | [users, roles and privileges](docs/operations.md#accounts) down to columns, [quotas](docs/operations.md#quotas-for-accounts) for each account |

**It adds what a distributed database can do:**

* [Several FunDB servers](docs/operations.md#high-availability) over the same data. If one dies, clients go on at another, and so do events and replication.
* [Growing and shrinking](docs/operations.md#changing-the-cluster) under load. Data moves by itself; there are no shards to define.
* [Tenants](docs/operations.md#tenants): many separate instances in one cluster, with limits for storage, connections and work.
* [Branches](docs/operations.md#snapshots-and-branches): copies of a database for development and tests that are there at once, whatever the size, and store only what is different.
* [100,000 connections](bench/scaling/README.md#many-connections) to one server that send a query every few seconds.

**And what it takes to run it:** [metrics, alarms and a Grafana dashboard](docs/operations.md#monitoring) for FunDB and FoundationDB, statistics per statement in SQL,
[memory limits](docs/operations.md#memory) that the server finds by itself, [backup to any moment](docs/operations.md#backup-and-restore), and an
[MCP server and skills for AI agents](docs/agents.md) (in Claude Code: `/plugin install fundb --marketplace Percona-Lab/FunDB`).

## What to know before you move an application

* **A transaction or query can last 5 seconds, and a transaction can write 10 MB.** These are FoundationDB's limits. [Long](docs/operations.md#long-transactions) and
  [large transactions](docs/operations.md#large-transactions) lift them if you turn them on; writes then cost more.
* **Applications have to repeat transactions that end with error 1213**, as after a deadlock in MySQL. It happens more often here.
* **Single short queries take longer than in MySQL**, because each one crosses the network: about 0.6 ms instead of 0.05 ms on one machine.
* Text is always `utf8mb4`. `latin1` and other collations are accepted and stored as one of four Unicode collations.
* Index hints have no effect. `HANDLER` and other character sets are not there. What is not supported gives an error rather than a wrong result.

The full list is in [what differs](docs/compatibility.md#what-differs-in-all-modes).

## How fast it is

| Compared with | Result |
|---|---|
| Percona Server 9.7, [sysbench on one machine](bench/README.md) | between 1/18 and 2/5 of its throughput: point selects show the largest gap, read-write transactions with many clients the smallest |
| Percona Server 9.7, [TPC-C on one machine](bench/README.md#tpc-c) | about a third of its transactions per second |
| Vitess, TiDB and OceanBase, [TPC-C on 4 data nodes](bench/cluster/README.md) | from 10% slower to 18% faster than Vitess, 21 to 48% faster than TiDB, 7 to 50% faster than OceanBase. One Percona Server with as many vCPUs as the 4 nodes was faster than all four |
| MySQL 8.4, [22 queries like TPC-H](bench/README.md#analytical-queries), 6 million rows | 23.0 s for all, MySQL 27.1 s |
| MySQL 8.4, [Star Schema Benchmark](bench/README.md#analytical-queries), 6 million rows | 10.1 s for all, MySQL 44.0 s |

In the last two, FunDB uses all 16 cores for a query and MySQL one: they compare how long a user waits, not efficiency. The linked pages have the machines, settings and commands. There are also measurements of
[growing under load and lock modes](bench/scaling/README.md), [partitions](bench/README.md#partitions) and [spatial searches](docs/spatial.md#speed).

## The test suites of MySQL and MariaDB

[test/mtr](test/mtr/README.md) runs the statements of the regression tests of MySQL 9.7.4, MySQL 8.0.46
and MariaDB 13.1.2 on FunDB, in the [mode](docs/compatibility.md) for each, and on the real server side by
side. It compares every result, error and column name.

On 2027-01-01, with 30 seconds per test:

| Suite and mode | Tests that ran | Without any difference | Statements with the same outcome, average per test | Of all statements |
|---|---:|---:|---:|---:|
| MySQL 9.7.4 in `mysql9.7` | 945 | 439 | 92.3% | 99.4% |
| MySQL 8.0.46 in `mysql8.0` | 859 | 400 | 92.5% | 99.3% |
| MariaDB 13.1.2 in `mariadb` | 1,057 | 424 | 86.2% | 95.9% |

Tests of areas FunDB does not aim at are left out: other character sets,
replication, administration and storage engines. [Its README](test/mtr/README.md) tells exactly what is skipped, how
to run it and what still differs.
[test/regression](test/regression/README.md) runs them together with FunDB's own tests, WordPress' tests and the benchmarks, and shows what got better or worse.

## Documentation

Also as a website: **[percona-lab.github.io/FunDB](https://percona-lab.github.io/FunDB/)**

| | |
|---|---|
| [Design](docs/design.md), [deployment](docs/deployment.md), [comparison](docs/compare.md) | the decisions and their price, what runs where, FunDB beside Vitess, TiDB, OceanBase, NDB Cluster, Galera and InnoDB Cluster |
| [Operations guide](docs/operations.md) | installing, options, sizing, monitoring, backup, upgrades, troubleshooting |
| [Compatibility](docs/compatibility.md), [additions from MariaDB](docs/mariadb.md), [spatial data](docs/spatial.md) | for those who move or write applications |
| [Replication](docs/replication.md) | with MySQL and MariaDB, moving to FunDB and back |
| [Architecture](docs/architecture.md), [developer guide](docs/development.md) | how it works, how to change it |
| [Release notes](docs/releases.md) | what changed in each version, and what to do before an upgrade |
| [AI agents](docs/agents.md) | the MCP server and skills |

## License

Apache License 2.0, the same as FoundationDB.

Spatial functions use [simplefeatures](https://github.com/peterstace/simplefeatures) and [geodesic](https://github.com/tidwall/geodesic) (both MIT); parts follow Boost.Geometry (Boost Software License). The table
of reference systems contains data of the EPSG Dataset, owned by IOGP, of PROJ (MIT) and of Esri (Apache 2.0): [NOTICE](internal/geo/srs/NOTICE).
`internal/js/js.wasm` is [QuickJS-ng](https://github.com/quickjs-ng/quickjs), compiled. It has the [MIT license](internal/js/wasm/LICENSE.quickjs).
