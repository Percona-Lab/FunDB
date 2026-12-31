# Replication

FunDB replicates in both directions with MySQL's own protocol:

* [**From MySQL to FunDB**](#fundb-as-a-replica): FunDB is a replica of MySQL, Percona Server or MariaDB, for example to move to FunDB
  with little downtime, or to run other queries there.
* [**From FunDB to MySQL**](#mysql-as-a-replica-of-fundb): a MySQL server is a replica of FunDB, for example as a backup that does not depend on FoundationDB, or
  as the way back.
* [**Both at once**](#both-directions-at-once): each has the other's changes, so that you can move the writes back and forth.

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

Then tell FunDB about the source, and to [copy its data](#copying-the-data). The statements are those of MySQL, and also MySQL's and MariaDB's older ones (`CHANGE MASTER TO`, `START SLAVE`):

```sql
CHANGE REPLICATION SOURCE TO SOURCE_HOST='mysql', SOURCE_USER='repl', SOURCE_PASSWORD='...',
  SOURCE_AUTO_POSITION=1, SOURCE_SSL=1, FUNDB_COPY_DATA=1;
CHANGE REPLICATION FILTER REPLICATE_DO_DB=(shop);   -- optional
START REPLICA;
SHOW REPLICA STATUS\G
```

Without GTIDs, leave out `SOURCE_AUTO_POSITION`. Several sources are
possible, each with its own name: `... FOR CHANNEL 'name'`.

**The password of the source** is stored in FoundationDB. Start all FunDB servers with `-secret-file FILE`, a file with the same content on
each of them, for example from `head -c 32 /dev/urandom`. FunDB then encrypts the password. Without the option it is stored as it
is, as in MySQL, and FunDB warns about that.

### Copying the data

With `FUNDB_COPY_DATA = 1`, the channel copies the source before it replicates: databases, tables with all their rows, views, triggers, routines and events. `CHANGE REPLICATION FILTER` says which, if not all.
It is made for large databases:

* **Several connections read at the same time**, each a piece of a few megabytes of a table, in the order of its primary key. On the other side the tables are [filled with many transactions at once](operations.md#empty-tables).
* **It adapts to the source.** FunDB begins with few connections and adds more as long as that makes it faster. It measures all the time how fast the source answers a trivial query, and uses fewer connections when that takes much longer than at the beginning.
  `FUNDB_COPY_THREADS = n` is the most it may use.
* **Nothing is locked, and there is no long transaction** that would make the source keep old versions of rows. Applications go on writing.
  Only tables without a primary key that can be used for this are locked against writes, for the moment in which a snapshot begins, and are then read in one query.
* **It goes on after a failure.** If a FunDB server dies, another one takes over. Tables that are complete are kept, others are read again. A lost connection to the source only costs the pieces that were being read.

The pieces show the tables at different times. That becomes consistent with the source's binary log: FunDB notes the position before it starts to read, and afterwards applies everything from there on to the end of the copy, in a way
in which it does not matter whether a piece had a change already. Tables that were altered meanwhile are copied once more. Until then the data has gaps and mixes different times, **so do not use the tables before `SHOW REPLICA STATUS` tells that
the copy is over**. After that, FunDB is an ordinary replica.

| `Replica_IO_State` in `SHOW REPLICA STATUS` | |
|---|---|
| `Reading the definitions of tables` | |
| `Copying tables: 12 of 40 done, 18200000 rows` | |
| `Applying what has changed while tables were copied` | |
| another one | the copy is over, and replication works as usual |

To move without replicating, wait until `Seconds_Behind_Source` is 0 with writes to the source stopped, then `STOP REPLICA; RESET REPLICA ALL`.

**What the source needs**

* `log_bin`, `binlog_format=ROW` and `binlog_row_image=FULL`. It has to keep the log for as long as the copy takes (`binlog_expire_logs_seconds`).
* More privileges for the channel's account. `SHOW_ROUTINE` does not exist in MariaDB, where the account needs `SELECT` on `mysql.proc` instead, which `*.*` contains. `LOCK TABLES` is for tables without a usable primary key only:

```sql
GRANT SELECT, SHOW VIEW, TRIGGER, EVENT, LOCK TABLES, SHOW_ROUTINE ON *.* TO repl;
```

* No prepared XA transactions when the copy begins, and none while it runs, as their changes would be missing. The copy then stops with an error.

**In FunDB**, the tables must not exist yet, and the binary log has to be off (`fundb_binlog`). Turn it on when the copy is over. Accounts are not copied. A view, trigger, routine or event that FunDB cannot create is left out, and the log of the
server says which and why. An error with a table stops the copy, and `SHOW REPLICA STATUS` has it. After you have dealt with it, `START REPLICA` goes on.

### Loading the data yourself

The data can also come from a dump, for example if FunDB cannot reach the source while it is large. `mysqldump` writes which transactions its output contains:

```sh
mysqldump -h mysql --single-transaction --source-data --databases shop > shop.sql
mysql -h fundb < shop.sql
```

Then `CHANGE REPLICATION SOURCE TO` without `FUNDB_COPY_DATA`, and with `SOURCE_LOG_FILE` and `SOURCE_LOG_POS` if the source has no GTIDs.
See [loading data](operations.md#loading-data).

### From MariaDB

Use `MASTER_USE_GTID=slave_pos`, or file and position. `gtid_slave_pos` holds the position, and `SET GLOBAL gtid_slave_pos` sets it for data that was
loaded from a backup. `COMPRESSED` columns arrive as such. Columns of the types `UUID`, `INET6` and `INET4` too.
[Geometries](spatial.md#moving-data) and MariaDB's `uca1400` collations work. Use the mode `mariadb` for a source that has geometries.

### What happens when a server dies

One FunDB server works on a channel; `Replicating_Server` in `SHOW REPLICA STATUS` tells which, and so do the [metrics](operations.md#metrics-of-replication). It reports every second. If it is silent for
6 seconds, another server takes over. A server that is stopped in an orderly way hands over at once.

The position is stored **in the same FoundationDB transaction as the changes**, and every transaction checks that its server still has
the channel. So each change is applied exactly once, even if a server is only slow, comes back later and tries to go on.

`scripts/replica-failover.sh` tests this: while `sysbench oltp_write_only` ran on MySQL with 8 threads, it killed the replicating one of three FunDB
servers with `kill -9` 8 times in 40 seconds. FunDB had all 131,625 transactions 1.7 seconds after the load ended, and all tables were equal.

### How it is applied

Transactions that arrive together go into one FoundationDB transaction, up to 1 MB. A transaction with more than 3 MB of changes is
applied in parts, so for a moment readers can see some of it.

**XA transactions** of the source are prepared in FunDB when they are there, and committed or rolled back with them, so a `XA RECOVER` after switching over shows the same ones. A transaction that was already prepared when the data was copied is not in the copy:
its `XA COMMIT` stops replication with error 1397. Finish prepared transactions before you copy, or load its rows by hand and skip the transaction. MariaDB logs a transaction with `ONE PHASE` as an ordinary one.

Statements about accounts are not applied, nor are changes in the system databases.

If a change cannot be applied, replication stops and `SHOW REPLICA STATUS` has the error. Repair the row and run `START REPLICA`, or skip
the transaction with `SET GLOBAL sql_replica_skip_counter=1` (transactions that the filter excludes do not count), or with an empty transaction after `SET gtid_next='...'`.

**Events** of the source are created here as `REPLICA_SIDE_DISABLED` and do not run: what they change on the source arrives as rows. When FunDB takes the source's place, turn them on with
`ALTER EVENT ... ENABLE`; `SELECT event_schema, event_name FROM information_schema.events WHERE status = 'REPLICA_SIDE_DISABLED'` lists them.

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

* Rows of all types, and databases, tables, indexes, foreign keys, views, triggers, procedures, functions and events.
* [Events](operations.md#events) are disabled there, as from any source. Their changes arrive as rows. An event whose time zone is `SYSTEM` arrives with `+00:00`, which is what `SYSTEM` means in FunDB.
* **Definitions are rewritten for MySQL.** FunDB logs what has changed, not the text of the statement. So `CREATE OR REPLACE TABLE`, `ALTER TABLE ... ADD COLUMN IF NOT
  EXISTS` and other [additions from MariaDB](mariadb.md) work on the replica too.
* A view, trigger or routine whose text uses such an addition, for example `RETURNING` or a sequence, is something MySQL cannot
  create, and its replication stops there. Create it with `sql_log_bin=0`.
* A function that is neither `DETERMINISTIC` nor `NO SQL` is declared `READS SQL DATA` there, because MySQL demands one of them.
* [Compressed columns](operations.md#compressed-columns) are normal columns there. Dictionaries stay in FunDB. A replica that is FunDB compresses with the same method, without a dictionary.
* Routines and libraries in [JavaScript](operations.md#javascript) come as `DO 0 /*F! CREATE ... */`, which does nothing on MySQL and creates them in another FunDB. If the replica has the language, as Percona Server with `component_js_lang` does for `LANGUAGE JS`, `SET GLOBAL fundb_binlog_javascript = ON`
  sends the statements as they are; without the language, replication would stop there. Rows that scripts have changed arrive in any case. A trigger that calls such a function cannot work on a MySQL without it, but it does not have to: row events do not run triggers.
* Columns of MariaDB's types `UUID`, `INET6` and `INET4` are text there: `CHAR(36)`, `VARCHAR(39)` and `VARCHAR(15)`. A generated column that is computed from
  one of them, or has such a type, is a normal column with the values that FunDB computed. Checks and functional indexes of this kind stay in FunDB. This also holds for a replica that is FunDB or MariaDB.
* Of [system-versioned tables](mariadb.md#tables-that-remember) the current rows arrive. Named columns for the two times are `DATETIME(6)` in UTC, invisible ones and the history stay in FunDB. A view
  with `FOR SYSTEM_TIME` stops MySQL, like others with such additions.
* The columns of a [period](mariadb.md#periods) are normal columns with a check, and `WITHOUT OVERLAPS` is a unique key of the columns and both ends.
* The functions of [`sql_mode=ORACLE`](mariadb.md#sql_modeoracle) in views, defaults, checks and generated columns, such as `||` that ignores NULL, are written with those of MySQL. `TRUNC`, `TO_NUMBER`
  and `MONTHS_BETWEEN` have no counterpart: a column with one gets the values without the expression, a check with one stays in FunDB, and a view with one stops MySQL.
* The collation `utf8mb4_uca1400_ai_ci` of the mode `mariadb` is `utf8mb4_0900_ai_ci` there, for which spaces at the end count.
* Sequences, accounts and their privileges stay in FunDB. Create the accounts on MySQL before you need it: triggers and views run as
  the account that created them.
* An [XA transaction](operations.md#xa-transactions) arrives as an ordinary one, when it is committed. What is only prepared is not in the log. If FunDB itself has replicated it from a source, the log has an empty transaction with the GTID of
  the `XA PREPARE`, and the changes with that of the `XA COMMIT`.
* Transactions that do not touch the same rows are marked so, and MySQL applies them in parallel (`replica_parallel_workers`).

MariaDB can replicate from FunDB by file and position (`MASTER_USE_GTID=no`). JSON columns stop it, as they do when it replicates from MySQL.

### Chains

With `fundb_binlog` on, FunDB also logs what it has replicated from others. Rows keep the GTIDs of their source, so in
MySQL → FunDB → MySQL the last server could go on directly with the first. Statements such as `CREATE TABLE` get a GTID of FunDB, followed by an empty
transaction with the original one. FunDB → FunDB works in the same way, between clusters or between keyspaces.

### Both directions at once

MySQL and FunDB can replicate from each other. Write to **one of them at a time**: neither checks whether the other has changed the same
row at the same moment, so writes on both sides end in different data or in a stopped replica. This holds for
MySQL's own replication, too. The benefit is that the writes can move to the other side, and back, without creating anything anew.

Starting with a MySQL server in use:

1. Make FunDB [a replica of it](#fundb-as-a-replica), with `SOURCE_AUTO_POSITION=1`, and wait until it is up to date.
2. In FunDB: `SET GLOBAL fundb_binlog = ON`. Not `COPY`, as MySQL has the data already. Create the account for replication there as well.
3. Tell MySQL that it has everything from before FunDB's log began. In FunDB:

   ```sql
   SELECT GTID_SUBTRACT(@@gtid_purged, '<@@gtid_executed of MySQL>');
   ```

   and on MySQL, with the result and the plus sign:

   ```sql
   SET GLOBAL gtid_purged='+<result>';
   ```

4. On MySQL: `CHANGE REPLICATION SOURCE TO` FunDB with `SOURCE_AUTO_POSITION=1`, then `START REPLICA`, as [above](#mysql-as-a-replica-of-fundb).

To move the writes from one side to the other:

1. Stop them, for example with `SET GLOBAL super_read_only=ON` on MySQL.
2. On the old side: `SELECT @@gtid_executed`. On the new one: `SELECT WAIT_FOR_EXECUTED_GTID_SET('...')`.
3. Point the applications to the new side.

**Nothing goes round in circles.** Every change carries the server id of the server that made it, and nobody applies changes with its own. So all
servers need different values of `server_id`; FunDB's is chosen at random, and the same for all FunDB servers of a keyspace. Rows also keep their GTID.
Only definitions, and parts of transactions above 3 MB, get a GTID of FunDB; the server they come from receives an empty transaction in their place.

`scripts/two-way-failover.sh` tests all of this: sysbench writes to one side with 8 threads while FunDB servers are killed with `kill -9`, among them the one that
applies MySQL's changes and the one that MySQL reads from. Then the writes move to the other side. Tables are created, changed and dropped
meanwhile, and a transaction of more than 3 MB is part of each round. After each round all tables have to be equal. It passed in 20 runs with
MySQL 8.4 and 9.7, `FULL` and `MINIMAL` row images and 80 killed servers. The other side was complete within 0.6 seconds in half of the rounds, and within 10 in all of them.

### What it costs

Each transaction also writes its changes to the log, in the same commit. There is no second system to agree
with and nothing to lose: a transaction and its entry are stored together or not at all.

Queries per second of sysbench with one FunDB server, one table with 1 million rows, medians of three runs of 8 seconds. `FULL` and `MINIMAL` were each
compared with runs without a log at the same time; the column "Log off" is from the first comparison:

| Test | Threads | Log off | `FULL` | `MINIMAL` |
|---|---:|---:|---:|---:|
| `oltp_insert` | 64 | 15,372 | −5.6% | −6.8% |
| | 256 | 25,281 | −10.8% | −11.8% |
| `oltp_read_write` | 64 | 42,866 | −3.2% | −2.0% |
| | 256 | 58,195 | −1.3% | −0.7% |
| `oltp_update_non_index` | 64 | 13,881 | −8.4% | −5.7% |
| | 256 | 28,063 | −16.7% | −12.5% |

Reads cost the same with and without the log. Differences of 1 to 2 points are noise.

**`SET GLOBAL binlog_row_image = MINIMAL` makes it cheaper.** Updates then log the primary key and the columns that have changed, and deletes only the key. The setting is
stored in FoundationDB and applies to all servers at once. The log then
has about half the size, and updates cost less, as the table shows. Inserts are logged in full either way.

| Bytes of log per transaction | `FULL` | `MINIMAL` |
|---|---:|---:|
| `oltp_update_non_index` | 697 | 432 |
| `oltp_update_index` | 697 | 316 |
| `oltp_delete` | 131 | 78 |
| `oltp_write_only` | 1,455 | 731 |

`FULL`, the default as in MySQL, is for those who read the log themselves: change data capture tools, or a person who wants to undo a mistake with
`mysqlbinlog`. Tables without a primary key are always logged in full. A replica needs the same primary keys and columns as FunDB, which it has if it was made as described here.

The log counts towards FoundationDB's limit of 10 MB per transaction, so the largest possible transaction is about half as large as without it. [Large transactions](operations.md#large-transactions) lift this. They are one transaction in the log, too:

* A MySQL or MariaDB replica applies it as one, and needs what MySQL needs for a transaction of this size, such as `max_binlog_cache_size` if it writes a log itself.
* A FunDB replica applies it in portions of about 3 MB, so others can see parts of it there for a while. If it stops in between, it goes on where it was.
* The events of one transaction can have up to 4 GB, a limit of the format of the log. A larger one fails with error 1197 and changes nothing.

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
