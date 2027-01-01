# FunDB beside other ways to grow MySQL

Two families: systems that **divide** the data over machines, as FunDB does, and clusters in which **every server has all of it**.

> FunDB is ours, so we are not neutral. Made with an AI assistant and only spot-checked by a person; it may contain mistakes. [How to read this page](#how-to-read-this-page)

## Which one fits?

- **One MySQL server with replicas is enough for you:** stay there. It was faster than every cluster in [our test](#speed), and it is the simplest to run.
- **You need a system that is proven in production:** not FunDB, which is an early version. Vitess, TiDB, OceanBase, NDB Cluster, Galera and InnoDB Cluster have been in production for years.
- **You want failover, and the data fits on one server:** InnoDB Cluster, Percona XtraDB Cluster or MariaDB Galera Cluster.
- **Your queries nearly always name one customer or user:** Vitess. It keeps MySQL below, and each shard is a MySQL server that you know.
- **You want reports on live data from columns:** TiDB with TiFlash, or OceanBase.
- **You want short transactions by primary key in memory, and the shortest pauses:** NDB Cluster.
- **You want to divide data without choosing shard keys, and keep triggers, procedures, full-text and spatial indexes:** FunDB is made for this. OceanBase has most of these too, and there you partition large tables yourself.
- **You want a real `SERIALIZABLE` over all data:** of the systems that divide data, we found it only in FunDB.

## Licenses

| | License | Open source | Free in production | Who develops it |
|---|---|---|---|---|
| **FunDB** | [Apache 2.0](https://github.com/Percona-Lab/FunDB/blob/main/LICENSE); FoundationDB [Apache 2.0](https://github.com/apple/foundationdb/blob/main/LICENSE) | yes | yes | Percona-Lab; FoundationDB: Apple and others |
| **Vitess** | [Apache 2.0](https://github.com/vitessio/vitess/blob/main/LICENSE) | yes, all features | yes | a project of the CNCF; most active maintainers work at PlanetScale |
| **TiDB** | [Apache 2.0](https://github.com/pingcap/tidb/blob/master/LICENSE) | yes; there is also an Enterprise Edition | yes | PingCAP |
| **OceanBase** | [Apache 2.0](https://github.com/oceanbase/oceanbase/blob/develop/LICENSE); the proxy has the [Mulan Public License 2.0](https://github.com/oceanbase/obproxy/blob/master/LICENSE) | the Community Edition. Encryption of data files, audit log and others [need the Enterprise Edition](https://oursqlpedia.org/faq/oceanbase-4.4-operations-and-editions#is-it-open-source) | yes | OceanBase |
| **MySQL NDB Cluster** | [GPL 2](https://github.com/mysql/mysql-server/blob/trunk/LICENSE) | yes; there is also a commercial edition | yes | Oracle |
| **MySQL InnoDB Cluster** | [GPL 2](https://github.com/mysql/mysql-server/blob/trunk/LICENSE) | yes; there is also a commercial edition | yes | Oracle |
| **Percona XtraDB Cluster** | [GPL 2](https://github.com/percona/percona-xtradb-cluster/blob/8.0/LICENSE) | yes | yes | Percona, with its own [fork of Galera](https://github.com/percona/galera) |
| **MariaDB Galera Cluster** | [GPL 2](https://github.com/mariadb-corporation/galera/blob/4.x/LICENSE) | yes; there is also a commercial edition | yes | MariaDB plc, MariaDB Foundation |

Our summary from January 1, 2027, and not legal advice.

## Systems that divide the data

| | FunDB | Vitess | TiDB | OceanBase | NDB Cluster |
|---|---|---|---|---|---|
| Version | 27.1.1 | 24.0.6 | 8.5.8 | 4.4 Community | 9.7.4 |
| **Structure** | | | | | |
| Below the SQL | FoundationDB | MySQL servers | TiKV | its own storage | data nodes, rows in memory |
| How data is divided | by itself | you choose a shard key for each table | by itself | you partition large tables | by itself, by primary key |
| Smallest setup that survives a machine | 3 machines | 1 primary and replicas for each shard, vtgate, VTOrc | 3 storage servers; 8 servers advised | 3 servers of 16 GB or more | 2 data nodes, 1 management node |
| A server of data is killed: pause of writes | 1.1 s | 2 to 3 s, with [three settings](https://oursqlpedia.org/faq/vitess-24-operations#failover) | 12 s | 4.5 s | 0.3 to 0.5 s; 24 s if it hangs |
| **Transactions** | | | | | |
| Commit over several shards | all or nothing | [can stay half done](https://oursqlpedia.org/faq/vitess-24-transactions#partial-commit); two-phase commit is an option | all or nothing | all or nothing | all or nothing |
| Default isolation | `REPEATABLE READ` | `REPEATABLE READ` in each shard | `REPEATABLE READ` | `READ COMMITTED` | `READ COMMITTED`, no other |
| `SERIALIZABLE` | yes | in each shard | refused | [accepted, allows write skew](https://oursqlpedia.org/faq/oceanbase-4.4-transactions-and-locks#isolation-level) | accepted, no effect |
| `SKIP LOCKED` | yes | yes | [no effect](https://oursqlpedia.org/faq/tidb-8.5-transactions-and-locks#skip-locked) | [wrong with `LIMIT`](https://oursqlpedia.org/faq/oceanbase-4.4-transactions-and-locks#skip-locked) | no effect |
| Limits of a transaction by default | 5 s, 10 MB; more [if turned on](operations.md#long-transactions) | 30 s; 10,000 rows in a result | 1 hour | 10 s for a statement, 24 hours | about 30,000 changed rows |
| `XA` | yes | no | no | yes | yes |
| **SQL** | | | | | |
| Foreign keys | yes | within a shard | yes | yes | yes, [some limits](https://oursqlpedia.org/faq/mysql-ndb-cluster-9.7#table-limits) |
| Procedures, triggers, events | yes | simple procedures without shards; no triggers, no events | no | yes | yes, on the SQL server where you create them |
| Full-text index | yes | within a shard | no | yes | no |
| Spatial types with reference systems | yes, with index | within a shard | no | yes | no |
| Vectors | type, distances, index | type | type, distances, index with TiFlash | type, distances, index | type |
| `JSON_TABLE` | yes | no | no | yes | yes |
| Window functions over several shards | yes | no | yes | yes | yes |
| 34 queries over all shards: [right, wrong, failed](#speed) | 34, 0, 0 | 28, 1, 5 | 34, 0, 0 | 34, 0, 0 | not tested |
| **Work with it** | | | | | |
| Copies in columns for reports | no; queries use all cores | no | TiFlash | yes | no |
| Many tenants | instances with limits | separate keyspaces | [resource groups](https://docs.pingcap.com/tidb/stable/tidb-resource-control-ru-groups/) limit users | instances with limits | no |
| Out to MySQL | binary log | binary log of each shard, or VStream | TiCDC | binlog service | binary log, [with preparation](https://oursqlpedia.org/faq/mysql-ndb-cluster-9.7#replicate-to-mysql) |
| Backup to any moment | yes | yes, by shard | yes | yes, by tenant | backup of a moment |

The pauses come from different tests, most on one machine with several processes, so small differences mean nothing. FunDB's is from a cluster of four machines.

## Clusters in which every server has all data

These keep InnoDB, so an application notices less of them. Space and writes are limited to what one server can take; more servers bring more reads and failover.

| | FunDB | MySQL InnoDB Cluster 9.7 | Galera: Percona XtraDB Cluster 9.7, MariaDB 12.3 |
|---|---|---|---|
| More machines bring | space, writes, reads | reads | reads |
| Servers that take writes | all | one, or all with limits | all |
| A server is killed: writes stop for | 1.1 s (data), nothing for a FunDB server | 26 to 31 s by default, 10 to 16 s with one setting | 6 s |
| Row locks are valid | everywhere | on the primary | only on the same server |
| `COMMIT` can fail with a conflict | yes, 1213 | no, with one primary | yes, 1213 |
| `ALTER TABLE` that rebuilds | goes on beside writes | often beside writes | [stops writes to all tables](https://oursqlpedia.org/faq/galera-mariadb-and-percona#schema-changes) |
| Largest transaction by default | 10 MB; more [if turned on](operations.md#large-transactions) | 150 MB | 2 GB |
| Tables without a primary key | yes | no | no in Percona XtraDB Cluster; [with care](https://oursqlpedia.org/faq/galera-mariadb-and-percona#tables-without-primary-key) in MariaDB |
| Short statements | 0.6 ms on one machine | as on one server, commits take longer | as on one server, commits take longer |

## Speed

TPC-C with 200 warehouses, about 20 GB, in new orders per minute. The distributed systems ran on four data machines with 4 vCPUs each and one machine for SQL.

| Client threads | 16 | 64 | 256 | CPU ms per transaction |
|---|---:|---:|---:|---:|
| Percona Server 9.7, one server with 16 vCPUs | 77,363 | 118,924 | 125,605 | 2.8 |
| FunDB | 32,580 | 66,128 | 81,824 | 8.9 |
| Vitess 24.0.6 | 27,610 | 62,739 | 86,581 | 9.4 |
| TiDB 8.5.8 | 26,228 | 50,442 | 55,374 | 14.5 |
| OceanBase CE 4.4.2.3 | 29,536 | 52,146 | 54,705 | 10.2 |

* **One large server beat every cluster.** A cluster pays off when data or load outgrow one machine.
* **Every system kept one copy of the data,** and wrote each commit to disk. So this compares the work they do, not setups that survive a machine.
* Measured on December 30, 2026, with FunDB as it was then, before 27.1.1. Each number is one run; the numbers of FunDB are from its second one. We know FunDB best and gave it the most tuning.
* Over the same data ran 34 analytical queries, each compared with Percona Server. The numbers of Vitess above are for its OLAP mode; in the default mode 19 were right, 1 was wrong and 14 failed, 12 of these because of its limit of 10,000 rows, which is a setting.

[All results, the hardware, every setting that differs from the defaults, and the scripts](https://github.com/Percona-Lab/FunDB/blob/main/bench/cluster/README.md)

## How to read this page

- **FunDB is ours, so we are not neutral.** Percona also makes Percona Server and Percona XtraDB Cluster. The comparison was made with an AI assistant and only spot-checked by a person. It may contain mistakes. If you know a product better, please [open an issue](https://github.com/Percona-Lab/FunDB/issues): we will correct it.
- **Most entries were tested,** in December 2026, by running the same statements on each system and on MySQL. The statements, results and sources are in OurSQL Pedia: [TiDB](https://oursqlpedia.org/study/tidb-8.5-and-mysql), [Vitess](https://oursqlpedia.org/study/vitess-24-and-mysql), [OceanBase](https://oursqlpedia.org/study/oceanbase-4.4-and-mysql), [NDB Cluster](https://oursqlpedia.org/study/ndb-cluster-and-rondb), [Galera and InnoDB Cluster](https://oursqlpedia.org/study/mysql-router-and-galera-clusters). Hardware advice, tenants and editions are from the documentation.
- **"Yes" means that it works,** not that it is equally good or complete everywhere.
