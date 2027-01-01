# Deployment

What runs where, from one machine for a test to separate machines for SQL and data. The [operations guide](operations.md#installing) has the commands.

> FunDB is an early version and not for production: these layouts are for tests that should resemble it. Written with an AI assistant and only spot-checked by a person.

| | Machines | Survives the loss of | Good for |
|---|---:|---|---|
| [One machine](#one-machine) | 1 | nothing | trying it, development |
| [Three machines](#three-machines) | 3 | 1 machine | the smallest cluster that keeps running |
| [Separate machines for SQL and data](#separate-machines-for-sql-and-data) | 5 and more | 1 machine with two copies, 2 with three | growing each part when it is short |

## One machine

<figure markdown>

![An application connects to port 3306 of fundb, which talks to one fdbserver process with one copy of the data on disk.](assets/deploy-single.svg)

<figcaption>Packages and one command set this up. There is one copy of the data, so a broken disk means a restore.</figcaption>
</figure>

Download the [packages](https://github.com/Percona-Lab/FunDB/releases), then:

```bash
apt install ./fundb_*_amd64.deb ./fundb-foundationdb_*_amd64.deb
fundb-setup single
```

## Three machines

<figure markdown>

![Applications connect through a TCP proxy to FunDB on three machines. Each machine also runs FoundationDB processes for versions, logs and storage, and a backup agent.](assets/deploy-three.svg)

<figcaption>Every machine is the same, here with 8 cores and 32 GB. Each row is on two of the three machines. Dashed lines are row locks.</figcaption>
</figure>

* **Any FunDB server answers any client**, and all of them take writes. There is no primary and no failover.
* **The proxy** only forwards connections. Let it check the health with `SHOW DATABASES`, which reads from FoundationDB. Use two proxies, or none and a list of addresses in the driver.
* **FoundationDB:** mode `double`, three coordinators, one process for each core.
* **A machine dies:** commits paused for 1.1 seconds in our test, with four machines. Connections to its FunDB server break. Data gets its second copy on the others, so leave space for it.

[Set it up](operations.md#foundationdb-on-three-machines)

## Separate machines for SQL and data

<figure markdown>

![Applications connect through proxies to four FunDB servers, which talk to six FoundationDB machines with stateless, log and storage processes.](assets/deploy-large.svg)

<figcaption>SQL and data grow separately, and under load. Nobody decides which row goes where.</figcaption>
</figure>

| What is short | You see | Add | What happens |
|---|---|---|---|
| CPU for SQL | `fundb` uses most of its machine | a FunDB server | it is ready in seconds |
| CPU or disk for data | storage processes above 80%, or little space | FoundationDB machines | data moves by itself: from 3 to 6 machines took about 3 minutes with 24 GB |

What that brought in [our tests](https://github.com/Percona-Lab/FunDB/blob/main/bench/scaling/README.md) with TPC-C, 64 clients for each FunDB server, lock mode `LOCAL`:

| FunDB servers (16 vCPUs) | Data machines (4 vCPUs) | New orders per minute | Transactions to repeat |
|---:|---:|---:|---:|
| 1 | 3 | 61,513 | 0.05% |
| 2 | 6 | 114,809 | 9.4% |
| 3 | 6 | 140,895 | 16.7% |

With the lock mode `PESSIMISTIC`, which needs `-peer-listen`, three servers reached 139,816 with 0.07% to repeat.

**To survive the loss of two machines,** use the mode `triple` with at least five data machines and five coordinators. **Keep the network short:** a small statement waits for it two or three times, so all machines
belong into one region with a low latency.

## What you can connect

<figure markdown>

![MySQL replicates into FunDB and out of it. AI agents use SQL through the MCP server. Metrics go to Prometheus, exports and backups to files or S3.](assets/deploy-around.svg)

<figcaption>One cluster serves many instances, each with its own port, accounts and databases.</figcaption>
</figure>

| Part | Used for | Guide |
|---|---|---|
| Replication from MySQL or MariaDB | moving to FunDB while the old server is in use | [Replication](replication.md#fundb-as-a-replica) |
| Replication to MySQL | a way back, or reports on a MySQL server | [Replication](replication.md#mysql-as-a-replica-of-fundb) |
| Tenants and branches | many customers, development, tests | [Tenants](operations.md#tenants), [branches](operations.md#snapshots-and-branches) |
| Prometheus and Grafana | watching FunDB and FoundationDB, alarms | [Monitoring](operations.md#monitoring) |
| Backup | any moment since the first copy, to files or S3 | [Backup](operations.md#backup-and-restore) |
| Exports | CSV, Parquet and DuckDB files | [Exporting](operations.md#exporting-data) |
| AI agents | asking and administering through an MCP server | [AI agents](agents.md) |

## Ports

| Port | Process | Who connects |
|---|---|---|
| 3306, and one for each tenant or branch that has its own | `fundb` | applications |
| of your choice, `-peer-listen` | `fundb` | other FunDB servers, for row locks |
| of your choice, `-metrics-listen` | `fundb` | Prometheus. It has no password: keep it in the private network |
| 4500 and up, one for each process | `fdbserver` | FunDB and other `fdbserver` processes only |

Whoever can reach FoundationDB can read and change everything, past all accounts of FunDB. Close these ports to everybody else, or use [TLS](operations.md#security).
