# Release notes

What changed in each release of FunDB, newest first, for people and for AI agents. The number tells when a release was made: `27.1.5` is the fifth of January 2027.

**To upgrade,** find your version with `SELECT VERSION()` or `fundb -version`, and read *Before you upgrade* of every release after it, up to the one you install. The [operations guide](operations.md#upgrades) has the steps.

Each release has the same parts, and leaves out those with nothing to say:

| Part | What is in it |
|---|---|
| Before you upgrade | always there: does the format of the data change, can servers be replaced one after another, can you go back, and what to do |
| New | what you can do now, and how to turn it on |
| Changed | what behaves differently without your doing |
| Fixed | what went wrong, by what you would have seen |
| Security | fixed weaknesses, and libraries with such fixes |
| Known problems | what we know and have not solved |
| Made with | the versions of FoundationDB and of what matters for security |

An AI agent that is connected to FunDB reads the notes up to the version of its server with the tool `documentation`, page `releases`, section `27.1.1`. Those of later releases are in
[this file on GitHub](https://github.com/Percona-Lab/FunDB/blob/main/docs/releases.md).

## 27.1.1 (2027-01-01)

The first release with a number. FunDB is experimental and not for production.

### Before you upgrade

| | |
|---|---|
| Format of the data | changed, see below |
| Replace servers one after another | no: stop all of them, then start the new ones |
| Go back | only with a [backup](operations.md#backup-and-restore) from before |

This is for those who have run a build from the source. Such builds say `FunDB-0.1.0`.

* **Large values, commit `e0ac208`.** [Large values](operations.md#large-values) in rows over 8 kB are stored apart from their row. New servers read older rows. Older servers report a corrupt row for new ones.
* **Indexes, commit `4ba6088`.** New indexes also store texts and [included columns](operations.md#covering-indexes). Older servers do not maintain these copies: after one has changed a row, queries that read only the index can return an
  old value, without an error. If that may have happened, run `ALTER TABLE ... FORCE` for tables that the new servers have created or indexed. Older indexes work as before; the same statement gives them the texts.
* **FoundationDB has to be built again** with `make fdb`, to get the OpenSSL below. Its version and the format of its data stay the same.

### New

Everything, as this is the first release. The [front page](../README.md#what-works) lists what works, and [what differs](compatibility.md#what-differs-in-all-modes) what does not. In short:

* **The SQL of MySQL 9.7, MySQL 8.0 or MariaDB 13.1**, by [mode](compatibility.md): `SET GLOBAL fundb_compatibility = 'mariadb'`.
* **Several servers over the same data**, [growing under load](operations.md#changing-the-cluster), [tenants](operations.md#tenants), and [branches](operations.md#snapshots-and-branches) for tests: `CREATE BRANCH`.
* **Ways to move in and out:** [replication](replication.md) in both directions, a channel that begins with a copy of the source, fast [loads](operations.md#load-data), and [exports](operations.md#exporting-data).
* **Packages** for Debian, Ubuntu and RHEL-like systems, and a container image: [installing](operations.md#installing). `fundb-setup single` sets up a machine.
* **Metrics, a dashboard, an [MCP server and skills](agents.md)** for AI agents.
* **Faster queries** where many rows are looked up by key: joins, `LEFT JOIN`, and `LIMIT` over an index. Small transactions of few connections also wait less. The database of a real web application needs 22% less time per day; [what we found](performance.md).
* **Schema changes with thousands of tables** take a third of the time or less: a cluster with 5,000 tables needed 105 ms for a `CREATE TABLE` and now 33 ms. Definitions that did not change are not decoded again.
* **Indexes on empty tables** are added in one transaction instead of several, which takes about 40% less time. Migrations of frameworks add many.

### Fixed

* **Long transactions could read old values or miss rows** while the changes of a large transaction were being moved to their place. It needed both `fundb_long_transactions` and [large transactions](operations.md#large-transactions), which are off by default, and was rare.
* `SELECT ... FOR UPDATE` fails with error 1792 in a read-only transaction, as in MySQL. It used to run.
* A parameter that a client sends as `DATE` stays a date: `CAST(? AS CHAR)` gave `2025-09-19 00:00:00.000000` instead of `2025-09-19`.
* An `INSERT` can leave out an `ENUM` column that is `NOT NULL` and has no default: it gets the first member, as in MySQL. It used to fail with error 1364.
* `SHOW CREATE TABLE` lists foreign keys by name, as MySQL does.
* If the global `sql_mode` has `NO_BACKSLASH_ESCAPES`, clients are told when they connect, so that they quote texts in the right way.
* `LIMIT ?` in prepared statements works with clients that send numbers as the server asks for them, such as new versions of node-mysql2.
* Clients can turn several statements per query on and off while connected (`COM_SET_OPTION`), as Rails does to load fixtures and Diesel for migrations.
* `KILL` also ends a connection whose client has not sent the whole file for `LOAD DATA LOCAL`. It used to stay until the client went on.
* Transactions that insert the same key of a unique index at the same time wait for each other, as in MySQL: the second gets error 1062
  at its `INSERT`. It used to get error 1213 at `COMMIT`.
* **FoundationDB's log process did not start** where `fundb-setup single` was used on a machine with at least 4 cores and about 4 to 11 GB. The storage process did the work of both, so writes were slower; no data is at risk. `ps -C fdbserver -o args` shows
  two processes if all is well. To repair it, run `fundb-setup write -force`, which also keeps the old file, then `systemctl restart fundb`.

### Security

* **OpenSSL 3.5.10 in FoundationDB's programs and client library**, instead of the 1.1.1m of FoundationDB's build image. 1.1.1 gets no public security fixes any more; 3.5 gets them until April 2030. It is used for TLS between FoundationDB's processes and for backups to S3.
  FunDB's own connections with clients use the TLS of Go.
* **FoundationDB is built without gRPC**, a control interface that is off unless an address ends in `:grpc`. FunDB does not use it.

### Known problems

* **`mysqldump --all-databases` writes an empty dump and reports success**: FunDB does not list the database `mysql`, and `mysqldump` then writes no database at all. Name the databases instead: `mysqldump --databases shop blog`. That
  works, see [logical dumps](operations.md#logical-dumps). Dumps that you made with `--all-databases` have no data: make them again.
* **MySQL's driver for Java, Connector/J, cannot connect**: `Unknown system variable 'performance_schema'`. Use MariaDB's driver, MariaDB Connector/J, with an address that begins with `jdbc:mariadb://`.
* A transaction or query ends after 5 seconds and can write 10 MB, unless [long](operations.md#long-transactions) and [large transactions](operations.md#large-transactions) are turned on.
* Schema changes do not wait for each other. With thousands of tables and several clients that change definitions at the same time, some take seconds and a few fail with error 1213: repeat those.
* More is in [what differs](compatibility.md#what-differs-in-all-modes).

### Made with

FoundationDB 9.0.0, commit `f47553d`, unchanged; OpenSSL 3.5.10; Go 1.27.5.
