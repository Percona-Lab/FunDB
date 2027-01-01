# FunDB

A distributed database that speaks MySQL, built on unmodified [FoundationDB](https://github.com/apple/foundationdb). Applications connect with the MySQL or MariaDB driver they have. Data is spread
over machines, kept in several copies, and survives the loss of a machine.

> **Early version, not for production.** The code, tests, measurements and these pages were made with an AI assistant and only spot-checked by a person.
> They may contain mistakes. Please [report](https://github.com/Percona-Lab/FunDB/issues) what you find.

| You want to | Read |
|---|---|
| understand the idea and its price | [Design](design.md) |
| see what runs where, from one machine to many | [Deployment](deployment.md) |
| know how it differs from Vitess, TiDB, OceanBase, NDB Cluster, Galera and InnoDB Cluster | [Comparison](compare.md) |
| try it | [Quick start](https://github.com/Percona-Lab/FunDB#quick-start) |
| move an application | [Compatibility](compatibility.md), [replication](replication.md) |
| run it | [Operations guide](operations.md) |

## What you get

* **No shards to define.** FoundationDB divides the data and moves it when machines come or go.
* **Transactions over all data**, with MySQL's isolation levels, a real `SERIALIZABLE`, row locks, savepoints and XA.
* **More of MySQL than a store of rows:** foreign keys, triggers, procedures, events, full-text, vector and spatial indexes.
* **SQL servers without data.** Add one when CPU is short. If one dies, clients go on at another.
* **Tenants and branches:** many separate instances in one cluster, and copies of a database that are there at once.
* **Apache License 2.0**, as FoundationDB has.

## What it costs

* Each short statement crosses the network: about 0.6 ms instead of 0.05 ms with everything on one machine.
* A transaction lasts up to 5 seconds and writes up to 10 MB, unless you turn on [long](operations.md#long-transactions) or [large](operations.md#large-transactions) ones.
* Applications have to repeat transactions that end with error 1213, and more often than with MySQL.
* If one MySQL server with replicas is enough for you, it is faster and has decades of use behind it.
