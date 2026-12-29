# Replication

FunDB replicates in both directions with MySQL's own protocol:

* [**From MySQL to FunDB**](#fundb-as-a-replica): FunDB is a replica of MySQL, Percona Server or MariaDB, for example to move to FunDB
  with little downtime, or to run other queries there.
* [**From FunDB to MySQL**](#mysql-as-a-replica-of-fundb): a MySQL server is a replica of FunDB, for example as a backup that does not depend on FoundationDB, or
  as the way back.

Neither direction depends on one FunDB server. FunDB servers keep nothing of their own, so any of them can go on where
another one ended.

## FunDB as a replica

### Setting it up

The source needs `log_bin`, `binlog_format=ROW` and, preferably, `gtid_mode=ON`. These are the defaults of MySQL 8.4 but for the last.
Create an account there:

```sql
CREATE USER repl IDENTIFIED BY '...';
GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl;
```

Load the data into FunDB, for example with `mysqldump`, whose output also says which transactions it contains:

```sh
mysqldump -h mysql --single-transaction --source-data --databases shop > shop.sql
(echo "SET GLOBAL fundb_bulk_load=ON;"; cat shop.sql) | mysql -h fundb
```

Then tell FunDB about the source. The statements are those of MySQL, and also MySQL's and MariaDB's older ones (`CHANGE MASTER TO`, `START SLAVE`):

```sql
CHANGE REPLICATION SOURCE TO SOURCE_HOST='mysql', SOURCE_USER='repl', SOURCE_PASSWORD='...',
  SOURCE_AUTO_POSITION=1, SOURCE_SSL=1;
CHANGE REPLICATION FILTER REPLICATE_DO_DB=(shop);   -- optional
START REPLICA;
SHOW REPLICA STATUS\G
```

Without GTIDs, use `SOURCE_LOG_FILE` and `SOURCE_LOG_POS` instead of `SOURCE_AUTO_POSITION`. Several sources are
possible, each with its own name: `... FOR CHANNEL 'name'`.

**The password of the source** is stored in FoundationDB. Start all FunDB servers with `-secret-file FILE`, a file with the same content on
each of them, for example from `head -c 32 /dev/urandom`. FunDB then encrypts the password. Without the option it is stored as it
is, as in MySQL, and FunDB warns about that.

### From MariaDB

Use `MASTER_USE_GTID=slave_pos`, or file and position. `gtid_slave_pos` holds the position, and `SET GLOBAL gtid_slave_pos` sets it for data that was
loaded from a backup. Columns of the types `UUID` and `INET6` stop replication with an error, as FunDB does not have them.

### What happens when a server dies

One FunDB server works on a channel; `Replicating_Server` in `SHOW REPLICA STATUS` tells which. It reports every second. If it is silent for
6 seconds, another server takes over. A server that is stopped in an orderly way hands over at once.

The position is stored **in the same FoundationDB transaction as the changes**, and every transaction checks that its server still has
the channel. So each change is applied exactly once, even if a server is only slow, comes back later and tries to go on.

`scripts/replica-failover.sh` tests this: while `sysbench oltp_write_only` ran on MySQL with 8 threads, it killed the replicating one of three FunDB
servers with `kill -9` 8 times in 40 seconds. FunDB had all 131,625 transactions 1.7 seconds after the load ended, and all tables were equal.

### How it is applied

Transactions that arrive together go into one FoundationDB transaction, up to 1 MB. A transaction larger than FoundationDB's limit is
applied in parts, so for a moment readers can see some of it.

Statements about accounts are not applied, nor are changes in the system databases.

If a change cannot be applied, replication stops and `SHOW REPLICA STATUS` has the error. Repair the row and run `START REPLICA`, or skip
the transaction with `SET GLOBAL sql_replica_skip_counter=1` (transactions that the filter excludes do not count), or with an empty transaction after `SET gtid_next='...'`.

`WAIT_FOR_EXECUTED_GTID_SET()` lets an application that has just written to MySQL read the same from FunDB.

## MySQL as a replica of FunDB

### Setting it up

In FunDB, once for all its servers:

```sql
CREATE USER repl IDENTIFIED BY '...';
GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl;
SET GLOBAL fundb_binlog = COPY;
```

On an **empty** MySQL server, version 8.4 or later, with `gtid_mode=ON` and `enforce_gtid_consistency=ON`:

```sql
CHANGE REPLICATION SOURCE TO SOURCE_HOST='fundb1', SOURCE_USER='repl', SOURCE_PASSWORD='...',
  SOURCE_AUTO_POSITION=1, SOURCE_SSL=1;
START REPLICA;
```

If FunDB itself got its data from a MySQL server with GTIDs, `SELECT @@gtid_purged` in FunDB is not empty. Then tell the new
server, before `START REPLICA`, that it will have these transactions too. Otherwise `WAIT_FOR_EXECUTED_GTID_SET` would wait for them forever:

```sql
SET GLOBAL gtid_purged='<@@gtid_purged of FunDB>';
```

That is all. There is no dump to take or load: `COPY` makes the binary log begin with everything FunDB has, as if it had
just been created. FunDB stays in use meanwhile. Do this for further replicas while the log still has its beginning, or seed them
from the first one, with its own tools, such as Percona XtraBackup or the clone plugin.

`SOURCE_SSL=1` needs FunDB servers with `-tls-cert`. MySQL 9.7 uses TLS unless you say `SOURCE_SSL=0`.

| `fundb_binlog` | Meaning |
|---|---|
| `OFF` | no binary log, the default |
| `COPY` | the log is on and still copies the data that existed; it changes to `ON` when that is complete |
| `ON` | the log is on. If you set it to that yourself, it begins with the next change, for replicas that have the data already |

The setting is stored in FoundationDB. It applies to all servers at once and stays after a restart. Turning the log on after it was off starts a new
one, and replicas of the old one stop with error 1236, because they lack what happened in between.

### Several FunDB servers

All servers have the same log, with the same files, positions and GTIDs. So a replica can go on with any other server. MySQL does so by itself if it
knows them:

```sql
CHANGE REPLICATION SOURCE TO ..., SOURCE_CONNECT_RETRY=1, SOURCE_RETRY_COUNT=3, SOURCE_CONNECTION_AUTO_FAILOVER=1;
SELECT asynchronous_connection_failover_add_source('', 'fundb1', 3306, '', 50);
SELECT asynchronous_connection_failover_add_source('', 'fundb2', 3306, '', 50);
```

A proxy or a DNS name in front of the FunDB servers does the same.

`scripts/source-failover.sh` tests it. While sysbench wrote to FunDB with 8 threads, the script killed the server that was copying the existing
data, then the server that MySQL was reading from, 8 times in 40 seconds. MySQL had all 68,653 transactions
0.1 seconds after the load ended, and all tables were equal.

### Looking after the log

| Statement | |
|---|---|
| `SHOW BINARY LOG STATUS`, `SHOW BINARY LOGS`, `SHOW REPLICAS` | as in MySQL; `SHOW REPLICAS` has those connected to the same server |
| `@@gtid_executed`, `@@gtid_purged` | as in MySQL |
| `SET GLOBAL binlog_expire_logs_seconds = 604800` | how long the log is kept, 3 days by default. It applies to all servers |
| `PURGE BINARY LOGS TO 'binlog.000012'`, `... BEFORE '2027-01-01'` | removes old files |
| `RESET BINARY LOGS AND GTIDS` | starts anew. All replicas have to be created again |
| `SET sql_log_bin = 0` | replicas do not get what this session does |

A file has up to 256 MB or one hour of changes. The log takes space in FoundationDB like any other data, with the same number of copies.

`mysqlbinlog --read-from-remote-server` reads the log, for example to find out who deleted something, or to
keep the changes since a backup elsewhere.

### What arrives on MySQL

* Rows of all types, and databases, tables, indexes, foreign keys, views, triggers, procedures and functions.
* **Definitions are rewritten for MySQL.** FunDB logs what has changed, not the text of the statement. So `CREATE OR REPLACE TABLE`, `ALTER TABLE ... ADD COLUMN IF NOT
  EXISTS` and other [additions from MariaDB](mariadb.md) work on the replica too.
* A view, trigger or routine whose text uses such an addition, for example `RETURNING` or a sequence, is something MySQL cannot
  create, and its replication stops there. Create it with `sql_log_bin=0`.
* A function that is neither `DETERMINISTIC` nor `NO SQL` is declared `READS SQL DATA` there, because MySQL demands one of them.
* Sequences, accounts and their privileges stay in FunDB. Create the accounts on MySQL before you need it: triggers and views run as
  the account that created them.
* Transactions that do not touch the same rows are marked so, and MySQL applies them in parallel (`replica_parallel_workers`).

MariaDB can replicate from FunDB by file and position (`MASTER_USE_GTID=no`). JSON columns stop it, as they do when it replicates from MySQL.

### Chains

With `fundb_binlog` on, FunDB also logs what it has replicated from others. Rows keep the GTIDs of their source, so in
MySQL → FunDB → MySQL the last server could go on directly with the first. Statements such as `CREATE TABLE` get a GTID of FunDB, followed by an empty
transaction with the original one. FunDB → FunDB works in the same way, between clusters or between keyspaces.

Do not write on both sides of a pair that replicates in both directions.

### What it costs

Each transaction also writes its changes to the log, in the same commit. There is no second system to agree
with and nothing to lose: a transaction and its entry are stored together or not at all.

Queries per second of sysbench with one FunDB server, one table with 1 million rows, medians of three runs of 8 seconds:

| Test | Threads | Log off | Log on | Difference |
|---|---:|---:|---:|---:|
| `oltp_insert` | 64 | 15,203 | 14,606 | −3.9% |
| | 256 | 26,795 | 24,306 | −9.3% |
| `oltp_read_write` | 64 | 43,588 | 41,929 | −3.8% |
| | 256 | 59,891 | 58,503 | −2.3% |
| `oltp_update_non_index` | 64 | 14,583 | 12,286 | −15.8% |
| | 256 | 28,092 | 24,418 | −13.1% |

An update costs the most, as the log holds the row before and after the change. Reads cost the same with and without the log.

The log counts towards FoundationDB's limit of 10 MB per transaction, so the largest possible transaction is about half as large as without it.

### How fast it is

FunDB, FoundationDB and MySQL on one machine, `sysbench oltp_write_only`, four tables with 100,000 rows each:

| Direction | Clients | Transactions per second | Behind when the load ended |
|---|---:|---:|---:|
| MySQL to FunDB | 16 | 6,841 | 0.08 s |
| FunDB to MySQL | 16 | 2,609 | 0.03 s |
| FunDB to MySQL | 64 | 4,663 | 0.03 s |

When FunDB has to catch up, it applies about 5,500 of these transactions per second: 215,887 of them, and the 400,000 rows loaded before,
took 39 seconds. A MySQL server that writes more than that for long leaves it behind. Single runs of 20 seconds. MySQL as the source ran with
`sync_binlog=0` and `innodb_flush_log_at_trx_commit=2`, as the replica with `replica_parallel_workers=16`.

### Moving back to MySQL

1. Stop writing to FunDB, and take `SELECT GTID_SUBTRACT(@@gtid_executed, @@gtid_purged)` there: all that the log has.
2. On MySQL: `SELECT WAIT_FOR_EXECUTED_GTID_SET('...')`, then `STOP REPLICA; RESET REPLICA ALL; SET GLOBAL read_only=OFF`.
3. Create the accounts there and point the applications to it.

How both directions work inside is described in [Architecture](architecture.md#replication); what to watch and what to do when something fails, in the
[operations guide](operations.md#replication).
