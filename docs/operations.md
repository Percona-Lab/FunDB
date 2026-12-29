# FunDB operations guide

How to install, run, watch, back up and repair FunDB with its FoundationDB cluster.

> **FunDB is an early version and not for production.** This guide is for tests and
> evaluations that should resemble production. The text was written with an AI assistant and only
> spot-checked by a person. The commands for installing, backup, restore and failures were run on 2026-12-29 on one
> machine whose processes stood for several.

**Contents:**
[What runs where](#what-runs-where) ·
[Installing](#installing) ·
[Options](#options-of-fundb) ·
[Settings](#settings-with-an-effect) ·
[Sizing](#sizing-and-tuning) ·
[High availability](#high-availability) ·
[Changing the cluster](#changing-the-cluster) ·
[Monitoring](#monitoring) ·
[Backup](#backup-and-restore) ·
[Loading data](#loading-data) ·
[Schema changes](#schema-changes) ·
[Upgrades](#upgrades) ·
[Security](#security) ·
[Troubleshooting](#troubleshooting)

## What runs where

| Process | How many | State | Port |
|---|---|---|---|
| `fundb` | any number, at least 2 for availability | none | 3306, MySQL protocol |
| `fdbserver` | one per CPU core | data, logs | 4500 and up, FoundationDB's protocol |
| `fdbmonitor` | one per machine | none | starts and restarts `fdbserver` |
| `backup_agent` | one or more, if you make backups | none | |

FoundationDB does everything that has to do with storage. Its
[administration guide](https://apple.github.io/foundationdb/administration.html) is the reference;
here is what you need for FunDB. All data in FoundationDB is found with the **cluster file**, `fdb.cluster`, which names the
coordinators. FunDB, the servers and the tools each have a copy and **update it themselves** when coordinators change, so the
file and its directory must be writable for them.

A usual layout is FunDB on the machines of the applications or next to the FoundationDB processes. FunDB needs a
network with a low latency to FoundationDB: a small statement waits two or three times in a row.

## Installing

FunDB needs FoundationDB 9.0, from the source it was built with. `make fdb` and `make build` give all programs; copy them to the machines:

| From | To |
|---|---|
| `bin/fundb` | `/usr/local/bin/fundb` |
| `build/fdb/dist/lib/libfdb_c.so` | `/usr/local/lib/`, then run `ldconfig` |
| `build/fdb/dist/bin/*` | `/usr/local/bin/` |

### FoundationDB on three machines

On each machine, `/etc/foundationdb/foundationdb.conf`, here for 8 cores:

```ini
[fdbmonitor]
user = foundationdb
group = foundationdb

[general]
cluster-file = /etc/foundationdb/fdb.cluster
restart-delay = 60

[fdbserver]
command = /usr/local/bin/fdbserver
public-address = auto:$ID
listen-address = public
datadir = /var/lib/foundationdb/data/$ID
logdir = /var/log/foundationdb

[fdbserver.4500]
class = transaction
[fdbserver.4501]
class = stateless
[fdbserver.4502]
class = stateless
[fdbserver.4503]
class = storage
[fdbserver.4504]
class = storage
[fdbserver.4505]
class = storage
[fdbserver.4506]
class = storage

[backup_agent]
command = /usr/local/bin/backup_agent
logdir = /var/log/foundationdb
[backup_agent.1]
```

The same `/etc/foundationdb/fdb.cluster` on all machines, with a random id of your own before the `@`:

```
fundb:k3Jf82LmQz@10.0.0.1:4500,10.0.0.2:4500,10.0.0.3:4500
```

Start `fdbmonitor` everywhere, for example as a service with
`ExecStart=/usr/local/bin/fdbmonitor --conffile /etc/foundationdb/foundationdb.conf --lockfile /run/fdbmonitor.pid`,
and then create the database **once**, on one machine:

```bash
fdbcli --exec 'configure new double ssd-redwood-1'
fdbcli --exec 'status'
```

* `double` keeps two copies on different machines, `triple` three. `single` is for tests only.
* `ssd-redwood-1` was faster than `ssd-2` in most of [our tests](../bench/README.md#foundationdb-storage-engines).
* `configure new` is for an empty cluster. Never run it to repair one.

### FunDB

`/etc/systemd/system/fundb.service`:

```ini
[Unit]
Description=FunDB
After=network-online.target
Wants=network-online.target

[Service]
User=fundb
EnvironmentFile=/etc/fundb/env
ExecStart=/usr/local/bin/fundb -listen 0.0.0.0:3306 -cluster-file /var/lib/fundb/fdb.cluster \
  -tls-cert /etc/fundb/server.pem -tls-key /etc/fundb/server.key \
  -fdb-client-threads 4 -fdb-client-library /usr/local/lib/libfdb_c.so
Restart=on-failure
LimitNOFILE=65536
StateDirectory=fundb

[Install]
WantedBy=multi-user.target
```

`/etc/fundb/env`, readable only by root, holds the first administrator's password: `FUNDB_PASSWORD=...`. The
first server of a keyspace creates `root`@`%` with it; afterwards the variable has no effect and can go. Copy the
cluster file to `/var/lib/fundb/fdb.cluster` and give it and the directory to the user `fundb`.

```bash
systemctl enable --now fundb
mysql -h 10.0.0.1 -uroot -p --get-server-public-key -e 'SELECT VERSION(); SHOW DATABASES'
```

Install the same on every machine that is to run FunDB. No server is special, and nothing has to be told of the
others. Then create accounts for applications; they need not and should not use `root`:

```sql
CREATE DATABASE shop;
CREATE USER shop@'10.0.%' IDENTIFIED BY '...';
GRANT ALL ON shop.* TO shop@'10.0.%';
```

## Options of `fundb`

| Option | Default | Meaning |
|---|---|---|
| `-listen` | `127.0.0.1:3306` | address for clients. On others than the local machine FunDB starts only if the administrator has a password |
| `-cluster-file` | `$FDB_CLUSTER_FILE`, `./fdb.cluster`, `/etc/foundationdb/fdb.cluster` | how to find FoundationDB |
| `-keyspace` | `fundb` | name that separates several independent FunDB databases in one cluster |
| `-memory` | 60% of the machine's memory, or of what the control group allows | bytes that all statements may use together |
| `-fdb-client-threads` | 1 | network threads of FoundationDB's client. More than one need the next option |
| `-fdb-client-library` | | path of `libfdb_c.so`, which is loaded once per thread |
| `-tls-cert`, `-tls-key` | | PEM files. They enable TLS 1.2 and higher; clients may still connect without, unless their account has `REQUIRE SSL` |
| `-auth-plugin` | `caching_sha2_password` | for new accounts; or `mysql_native_password` for old clients |
| `-user` | `root` | administrator that is created when there are no accounts yet |
| `-reset-password` | | gives `-user` the password in `FUNDB_PASSWORD` and all it takes to log in |
| `-secret-file` | | file with a secret, the same for all servers of a keyspace. It encrypts the stored passwords of [replication](replication.md) sources |
| `-debug-listen` | off | address for Go's profiler. It has no password, so use 127.0.0.1 only |

| Environment | Meaning |
|---|---|
| `FUNDB_PASSWORD` | password for the first start and for `-reset-password` |
| `GOGC`, `GOMEMLIMIT` | Go's garbage collector. FunDB sets 400 and the value of `-memory` if they are not set |

FunDB logs to standard error, so systemd's journal has it. `SIGTERM` ends the server at once: open transactions are rolled back,
and clients have to connect again.

## Settings with an effect

FunDB accepts most of MySQL's system variables, because clients set them. These do something:

| Variable | Effect |
|---|---|
| `transaction_isolation`, `autocommit`, `transaction_read_only`, `completion_type` | as in MySQL |
| `innodb_lock_wait_timeout` | seconds to wait for a row lock, 50 by default |
| `max_execution_time` | milliseconds until a `SELECT` is ended |
| `fundb_bulk_load` | commits a transaction in parts when it gets near FoundationDB's limits, see [below](#loading-data) |
| `max_statement_time` | the same in seconds, for all statements |
| `fundb_parallel_workers` | global: how many workers one query may use, 0 for as many as there are CPU cores |
| `fundb_binlog`, `binlog_expire_logs_seconds`, `binlog_row_image` | global, for all servers and lasting: the [binary log](replication.md#mysql-as-a-replica-of-fundb) |
| `sql_log_bin` | `0`: replicas do not get what the session does |
| `sql_mode`, `time_zone`, `foreign_key_checks`, `group_concat_max_len`, `cte_max_recursion_depth`, `sql_select_limit`, `div_precision_increment`, `sql_generate_invisible_primary_key` and other settings of the language | as in MySQL |

Those about buffers, caches, the optimizer and logs keep what you set and change nothing. **This includes `max_connections` and
`wait_timeout`**: FunDB limits neither the number of connections nor how long they are idle. Limit them in the application's pool or a proxy.

`SET GLOBAL` applies to new sessions of the same server and is gone when that ends. There is no configuration file with
variables. `SET PERSIST` is not supported.

## Sizing and tuning

**Client threads.** The network thread of FoundationDB's client is the first bottleneck. With one thread a server reached 30,000 point
selects per second, with six 64,000 ([measurements](../README.md#sysbench)). 4 threads are a good start for a server on 16 cores. The
threads also carry the reads of large queries. If one of `fundb`'s threads uses 100% of a core in `top -H`, add some.

**Memory.** Rows, hash tables and sorted results of all running queries have to fit into `-memory`. Reduce it if FunDB shares
the machine with FoundationDB, whose processes take up to 8 GB each and 4 GB as a rule. A statement that would exceed it
fails with error 3170, and the server goes on.

**Cores.** Large queries use all cores of one FunDB server. For long queries, one large server is better than several small ones; for many
small transactions, several servers work as well.

**Transactions and large queries together.** One query can take all cores, so transactions get slower while it runs. Run
the large queries through a FunDB server of their own, on another machine or at least with `nice`: it sees the same data, at once. If they
have to share a server, `SET GLOBAL fundb_parallel_workers = 4` keeps cores free, and `max_statement_time` ends what takes
too long. When there is much to do, large queries take turns by themselves. [CH-benCHmark](../bench/README.md#ch-benchmark) shows what to expect.

**Cache.** FoundationDB's storage processes keep recently used data in memory, 2 GiB each by default. Give them more with `cache-memory`, together with a higher `memory`, if the
machine has it. For test clusters of `scripts/cluster.sh` that is `STORAGE_CACHE=4`.

**FoundationDB processes.** Each uses one core at most. `fdbcli --exec 'status details'` shows the CPU of all; a class whose processes are
above 80% needs more of them. Add `storage` for reads and data, `transaction` for commits, `stateless` for the number of transactions, then set
their numbers with `configure logs=N commit_proxies=N grv_proxies=N`. Logs should have a disk of their own if commits matter.

**Disk.** Plan about twice the size of keys and values per copy, plus room to grow. Values for real tables come from
`fdbcli --exec status` ("Sum of key-value sizes", "Disk space used"). FoundationDB stops writes when a disk is nearly full.

**Tables.** What matters is described in [Sharding](architecture.md#sharding): keys that only grow send all inserts to one place, and
rows that everyone updates serialize the transactions. Indexes that a query can use are more important than in MySQL, because there is no buffer pool in the server
and queries have 5 seconds. Drop those that nobody uses: each is one more write per row.

## High availability

**FunDB servers** are interchangeable. Put a TCP proxy such as HAProxy in front of them, or give the application a list of addresses. When a
server ends, its connections break and its transactions are rolled back; other servers are not affected, and there is no failover
or recovery to wait for. Applications have to reconnect and repeat the transaction.

Transactions that change the same rows work best through the same server, because row locks are per server. So prefer
"first server, the others as backup" to spreading connections evenly if you see many errors 1213.

**A health check** should read from FoundationDB. `SELECT 1` does not. Use `SHOW DATABASES`, or read a small table.

**FoundationDB** replaces failed processes by itself. What it survives depends on the mode:

| Mode | Machines, at least | Survives | Coordinators |
|---|---:|---|---:|
| `single` | 1 | nothing | 1 |
| `double` | 3 | 1 machine | 3 |
| `triple` | 5 | 2 machines | 5 |

It copies the data of a lost machine to the others at once, so there must be space for that. The machines should differ
in power and network. If several virtual machines run on one host, tell FoundationDB with `locality-machineid` in the configuration.

A cluster also needs more than half of its coordinators. In a test with `double`, four machines and two FunDB servers that
inserted without pause, one machine was killed: inserts paused once for 1.1 seconds, and none failed.

**Two sites.** FoundationDB can work across data centers (`three_datacenter`, or regions) or copy one cluster to another with `fdbdr`. We have not
tested FunDB with either. FunDB can also [replicate](replication.md) to a FunDB in another cluster, or to a MySQL server.

## Changing the cluster

| Task | How |
|---|---|
| Add a machine | copy `foundationdb.conf` and the current `fdb.cluster`, start `fdbmonitor`. Data moves there by itself |
| Remove one | `fdbcli --exec 'exclude 10.0.0.2'`, which waits until its data is elsewhere; then stop it |
| Take it back | `fdbcli --exec 'include 10.0.0.2'` |
| Change coordinators | `fdbcli --exec 'coordinators 10.0.0.1:4500 10.0.0.3:4500 10.0.0.4:4500'`, or `coordinators auto` |
| Change copies | `fdbcli --exec 'configure triple'` |
| Change the storage engine | `configure storage_migration_type=gradual ssd-redwood-1`; read FoundationDB's documentation first |

All of this works while FunDB runs. Move coordinators away from a machine before you remove it.

## Monitoring

`SHOW GLOBAL STATUS` counts since the start of the server it runs on; add up those of all servers. `Com_select`, `Com_commit` and
the like, `Questions`, `Connections`, `Threads_connected`, `Threads_running` and `Uptime` mean what they do in MySQL.
Three are FunDB's own: `Fundb_conflicts` (statements that failed with error 1213), `Fundb_lock_timeouts`
(error 1205) and `Fundb_retries` (statements that ran again by themselves after a conflict). There is no slow query log and no
`performance_schema`. What else to watch:

| What | Where | Alarm |
|---|---|---|
| Is the database available? | `fdbcli --exec 'status minimal'`; `client.database_status.available` in `status json` | not available |
| Copies | "Replication health", "Fault Tolerance" in `status` | not healthy; 0 machines |
| Free disk | "Operating space" in `status` | below 20% |
| Load | CPU per process in `status details`; `cluster.qos` | above 80%; a `performance_limited_by` other than `workload` |
| Conflicts | "Conflict rate" in `status` | rises compared with commits |
| Backup | `fdbbackup status` | not running, or "restorable" is too old |
| FunDB | port 3306 with the health check above; memory and threads of the process | |
| Errors | FunDB's log: `panic`; FoundationDB's: `Severity="40"` | any |
| Replication from others | `SHOW REPLICA STATUS` on any server | `Last_SQL_Error` or `Last_IO_Error` is not empty; `Seconds_Behind_Source` grows |
| Replicas | `SHOW REPLICA STATUS` on them; `SHOW REPLICAS` here | as above. A replica must not be away for longer than `binlog_expire_logs_seconds` |
| Statements | `SHOW FULL PROCESSLIST` on each server | long `Time` |

`fdbcli --exec 'status json'` has everything in a form for programs, and
[FoundationDB lists](https://apple.github.io/foundationdb/monitored-metrics.html) which values matter.

Lines in FunDB's log:

| Text | Meaning |
|---|---|
| `ready for connections` | started; the line has address, keyspace and version |
| `connection rejected` | failed login or handshake, with the client's address |
| `replicating` | this server has taken a channel; the line has its name and source |
| `replication is interrupted`, `replication stopped` | the connection failed, FunDB tries again; or an error that somebody has to look at |
| `copying the existing data to the binary log`, `the binary log has all data` | begin and end of `fundb_binlog = COPY` |
| `panic while executing a statement` | a bug. The statement failed, the server goes on. Please report it with the stack |
| `temporary tables were not removed`, `locks on names were not released` | FoundationDB was not available when a session ended |
| `fundb stopped` | with the reason |

Row counts and sizes in `SHOW TABLE STATUS` and `information_schema.tables` are estimates by FoundationDB. They are cheap and
good for trends; small tables can show 0 bytes of index.

## Backup and restore

FoundationDB's own backup copies the whole cluster, consistently and while it is in use, and can restore any moment
since the first copy was complete. FunDB needs nothing extra: rows, definitions and accounts are all in FoundationDB.

`backup_agent` processes do the work. `foundationdb.conf` above starts one on each machine. **All agents need the same
destination**: a network file system mounted in the same place everywhere, or
[S3-compatible storage](https://apple.github.io/foundationdb/backups.html#backup-urls) with a `blobstore://` address, which we have not tested.

```sh
fdbbackup start    -C /etc/foundationdb/fdb.cluster -z -d file:///backup/fundb   # -z: continue with every change
fdbbackup status   -C /etc/foundationdb/fdb.cluster
fdbbackup abort    -C /etc/foundationdb/fdb.cluster                              # stop
fdbbackup describe -C /etc/foundationdb/fdb.cluster --version-timestamps \
    -d file:///backup/fundb/backup-2026-12-29-15-51-48.795161
```

* `start` creates a directory `backup-<date>` in the destination.
* `status` says "is restorable but continuing" once the first copy is complete. "Last complete version" is the latest moment that
  can be restored. It is some seconds behind. Watch that it advances.
* `describe` shows `Restorable: true` and the first and last moment.
* `abort` ends a continuous backup at once; what it has written can still be restored. `discontinue` did not
  end one within a minute in our test: it lets the current copy run to its end, and by default a copy is spread over 10 days.
* Changes accumulate. `fdbbackup expire` deletes old ones; see [its documentation](https://apple.github.io/foundationdb/backups.html).
  We have not tested it.

### Restoring

Restore into **another, empty cluster** if you can. The damaged one stays as it is, and you can compare.

```sh
fdbrestore start --dest-cluster-file /etc/foundationdb/new.cluster \
    -r file:///backup/fundb/backup-2026-12-29-15-51-48.795161 \
    --timestamp 2026/12/29.15:52:04+0000 --orig-cluster-file /etc/foundationdb/fdb.cluster -w
```

1. Create the cluster (`configure new ...`) and start at least one `backup_agent` for it.
2. **Do not start FunDB yet.** It writes its first administrator, and `fdbrestore` refuses a cluster that is not empty.
3. Run `fdbrestore`. Without `--timestamp` and `--orig-cluster-file` it restores the latest moment.
4. Start FunDB with the new cluster file. Accounts and passwords are those of the backup.

A time means **the beginning of that second**, and FoundationDB derives it from a clock it writes down every 10 seconds. A row that was
inserted in the same second was missing in our test. Choose a time a few seconds after the last change you want and
before the mistake, then check the data. The original cluster must be running to translate a time.

To restore into the cluster itself, stop every FunDB server, then empty the cluster. **This deletes everything in it**, so make sure first that
the backup can be restored elsewhere:

```sh
fdbcli -C /etc/foundationdb/fdb.cluster --exec 'writemode on; clearrange "" \xff'
```

In the test, a table was backed up, some rows were deleted and its database dropped; the restore brought back all 32,001 rows, and
the index and `AUTO_INCREMENT` worked.

### A MySQL server as a backup

A [MySQL replica of FunDB](replication.md#mysql-as-a-replica-of-fundb) has all data within moments, in another system with its own tools, such as Percona XtraBackup.
It also follows every mistake, so it does not replace a backup of an earlier state.

### Logical dumps

`mysqldump` works for small databases and to move data to or from MySQL. The options are in the
[README](../README.md#wordpress). Each table is read by queries of its own, which have 5 seconds, so large
tables fail; and the dump is consistent only if nobody writes. For a consistent backup use FoundationDB's.

### Test it

A backup that was never restored is a hope. Restore into another cluster regularly, start a FunDB there, and compare row counts.

## Replication

[Replication](replication.md) has the statements to set it up. This is about running it.

### Before you start

| | MySQL to FunDB | FunDB to MySQL |
|---|---|---|
| Network | **every** FunDB server must reach the source, as any of them may take over | the replica must reach every FunDB server, or a proxy in front |
| Versions tested | MySQL 8.4 and 9.7, MariaDB 12.3 | MySQL 8.4 and 9.7; MariaDB 12.3 by position |
| Source | `binlog_format=ROW`, `gtid_mode=ON` recommended. Keep its log for longer than your longest outage (`binlog_expire_logs_seconds`) | `SET GLOBAL fundb_binlog = COPY` |
| Replica | all FunDB servers with the same `-secret-file` | empty, `gtid_mode=ON`, and room for all data |
| Encryption | `SOURCE_SSL=1`; `SOURCE_SSL_CA` is read once and stored, so only the server you are connected to needs the file | FunDB with `-tls-cert`, `SOURCE_SSL=1` |
| Space | nothing extra | the log, for `binlog_expire_logs_seconds` (3 days), times the number of copies |

Two FunDB servers are enough for either direction to survive the loss of one.

### Daily work

| Task | How |
|---|---|
| Is the replica up to date? | `SHOW REPLICA STATUS` on it: both threads `Yes`, `Seconds_Behind_Source` small |
| Which FunDB server replicates? | `Replicating_Server` in the same output, the same on all servers |
| Move that work elsewhere | stop that server with `SIGTERM`; another takes over within about a second |
| Restart or upgrade FunDB servers | one after the other; nothing to do for replication |
| How large is the log? | add up `SHOW BINARY LOGS` |
| Free its space | `PURGE BINARY LOGS TO 'binlog.000123'`, after a look at `Source_Log_File` on **all** replicas |
| Pause a replica | `STOP REPLICA`, `START REPLICA`. For longer than the log is kept, it has to be created anew |
| Add a replica later | from an existing replica, with its tools. Or `fundb_binlog = OFF`, then `COPY`: that ends all existing replicas |
| Make the log smaller | `SET GLOBAL binlog_row_image = MINIMAL`, unless you need old values in it; see [costs](replication.md#what-it-costs) |
| Check that data is equal | stop writing for a moment, wait until the replica is up to date, compare `COUNT(*)` and checksums of ranges of the primary key |

### When something fails

| What you see | Reason | What to do |
|---|---|---|
| **FunDB as the replica** | | |
| `Replica_IO_Running: Connecting` | the source cannot be reached, or rejects the login; `Last_IO_Error` says why | repair it. FunDB tries again every `SOURCE_CONNECT_RETRY` seconds |
| `Waiting for a server to take over` | the server that did it is gone | wait 6 seconds. If it stays, no FunDB server is running with a connection to FoundationDB |
| `Last_SQL_Errno` 1062 or 1032 | the row exists already, or is missing: somebody wrote to FunDB directly | repair the row, then `START REPLICA` |
| error 1236 | the source has purged what FunDB needs | load the data again |
| an error about a type or statement | FunDB lacks it | change it on the source, or leave the table out with `CHANGE REPLICATION FILTER`, or skip the transaction |
| the password cannot be read | this server has another `-secret-file` | give all servers the same one |
| **MySQL as the replica** | | |
| error 1236, "purged required binary logs" | it was away for too long, or the log was turned off in between | create the replica again |
| error 1236, "more GTIDs than the source" | `RESET BINARY LOGS AND GTIDS`, or another FunDB | create the replica again |
| "SSL is required but the server doesn't support it" | FunDB has no certificate | `-tls-cert`, or `SOURCE_SSL=0` in a trusted network |
| it stops at a `CREATE VIEW`, `TRIGGER`, `PROCEDURE` or `FUNCTION` | the text uses something only FunDB or MariaDB knows | on the replica skip it: `SET gtid_next='<the GTID>'; BEGIN; COMMIT; SET gtid_next=AUTOMATIC; START REPLICA` |
| changes are missing, without an error | the replica has the `server_id` of the server that made them | give every server its own |
| duplicate or missing rows | somebody wrote to the replica | set `super_read_only=ON` there; create it again |
| it falls behind | it applies less than FunDB writes | more `replica_parallel_workers`; `innodb_flush_log_at_trx_commit=2` and `sync_binlog=0` if it may lose the last second when it crashes |
| `@@fundb_binlog` stays `COPY` | see the servers' logs for "copying" | it goes on by itself on another server |

A restored FoundationDB backup is older than its MySQL replicas. Turn the log off and create the replicas again.

### Switching over

**From MySQL to FunDB:** stop writing to MySQL (`SET GLOBAL super_read_only=ON`), take `@@gtid_executed` there, run
`SELECT WAIT_FOR_EXECUTED_GTID_SET('...', 60)` in FunDB until it returns 0, then `STOP REPLICA; RESET REPLICA ALL`, and point the applications to FunDB. To
keep a way back, turn on `fundb_binlog = COPY` before and let an empty MySQL server follow.

**From FunDB to MySQL:** see [Moving back](replication.md#moving-back-to-mysql). If FunDB is lost at once, the replica has everything up to its
last `Executed_Gtid_Set`; replication is asynchronous, so the last moments can be missing.

## Loading data

FunDB has no `LOAD DATA`. Load with `INSERT` statements of many rows each:

* 100 to 1,000 rows per statement, below 1 MB, and several connections at once. This is where most of the speed comes from.
* Load in the order of the primary key only if you use one connection. With several, let each load another range of keys.
* `SET fundb_bulk_load = ON` lets a session run transactions larger than 10 MB or longer than 5 seconds, such as those of a dump:
  FunDB then commits in parts. `ROLLBACK` undoes only the last part, so use it for loading, not for the application. `SET GLOBAL fundb_bulk_load = ON` does the same for
  programs that you cannot change; set it back afterwards.
* Create secondary indexes after loading large tables. `CREATE INDEX` works in small transactions and has no size limit.
* A dump from MySQL can be read by the `mysql` client. `ENGINE=InnoDB` is accepted. Make it with `--skip-add-locks`.

## Schema changes

| Change | Duration | Effect on others |
|---|---|---|
| `CREATE`, `DROP`, `TRUNCATE`, `RENAME TABLE` | milliseconds, whatever the size | writing transactions that use the table fail with 1213; single statements repeat themselves |
| Add, drop, rename or move a column | milliseconds | the same |
| `CREATE INDEX`, `ADD KEY` | grows with the table | none; reading and writing go on |
| Change a type so that stored rows no longer fit | at most 8 MB of rows, in one transaction | the same as for `CREATE` |

To change the type of a large table: add a new column, fill it with `UPDATE` in portions by primary key, then drop the old one and rename.
In the same way create a table with another primary key and copy portions. Large `UPDATE` and `DELETE` need portions as well, because each statement is
one transaction:

```sql
DELETE FROM events WHERE id BETWEEN 1 AND 10000;   -- then the next range
```

If a server stops during `CREATE INDEX`, `SHOW CREATE TABLE` shows the index as being built. It is not used by queries but
is written to. Drop it and create it again.

## Upgrades

**FunDB.** Replace the program and restart one server after another. Applications see broken connections, as with any restart. Read the
commit messages first: as long as FunDB is experimental, a new version may need data to be loaded again. Do not change
table definitions while old and new servers run together.

**FoundationDB.** All servers of a cluster change their version together, and clients have to fit:

1. Make a backup.
2. Build FunDB with the new FoundationDB, which also gives a new `libfdb_c.so`.
3. Copy the new programs to all machines, without restarting.
4. Restart all FoundationDB processes at once: `fdbcli --exec 'kill; kill all'`. `fdbmonitor` starts the new version, which takes seconds.
5. Restart the FunDB servers with the new version.

FunDB is down between 4 and 5. FoundationDB's
[multi-version client](https://apple.github.io/foundationdb/api-general.html#multi-version-client) can avoid that; we have not tried it with FunDB.

## Security

* **Protect FoundationDB's ports.** It has no users: whoever reaches port 4500 and up can read and change everything, including
  accounts. Let only FunDB, the other FoundationDB processes and the tools connect, with a firewall or a private network.
* FoundationDB can encrypt its connections and check certificates in both directions, see its
  [documentation](https://apple.github.io/foundationdb/tls.html). The client library in FunDB takes the certificates from the variables `FDB_TLS_CERTIFICATE_FILE`,
  `FDB_TLS_KEY_FILE` and `FDB_TLS_CA_FILE`. We have not tested this with FunDB.
* Encrypt the connections of clients with `-tls-cert` and `-tls-key`, and demand it with `ALTER USER ... REQUIRE SSL`.
* Backups contain everything, including password hashes, and are not encrypted unless you give `fdbbackup` an `--encryption-key-file` (not tested).
* `caching_sha2_password` is safer than `mysql_native_password`. A server stores only hashes.
* FunDB does not lock accounts after failed logins and does not limit connections. A firewall or proxy has to do that.
* `-debug-listen` has no password. Keep it on 127.0.0.1.
* Forgotten password: start another server with `-listen 127.0.0.1:3399 -reset-password` and the new password in `FUNDB_PASSWORD`, then stop it. The others learn
  the change at once and need no restart.

## Troubleshooting

### Errors

| Error | Meaning | What to do |
|---|---|---|
| 1213, "Deadlock found" | another transaction changed what this one relied on, or two waited for each other | run the transaction again. Frequent? See below |
| 1213, "exceeded FoundationDB's 5 second limit" | the transaction or query took too long | shorter transactions; an index; more cores |
| 1205 | a row lock was not free within `innodb_lock_wait_timeout`, or FoundationDB did not answer for 30 seconds | find who holds it, see below; look at `fdbcli --exec status` |
| 1105, "FoundationDB error code 1031" | FoundationDB did not answer for 30 seconds, for example while logging in | is the cluster up? `fdbcli --exec status` |
| 2061, "Authentication requires secure connection" | the client will not send a password without encryption | set up TLS, or give the client `--get-server-public-key` |
| 1180, "Lost contact during COMMIT" | the network or a process failed at the worst moment; the change may or may not be there | read and decide. Do not repeat blindly |
| 1197, "exceeds FoundationDB's 10 MB limit" | too much written in one transaction | portions, or `fundb_bulk_load` for loading |
| 3170 | the statement needs more memory than there is | fewer rows, an index for the order; more `-memory` |
| 1235, "doesn't yet support" | FunDB lacks this | the text names it |
| 1205, "being copied to the binary log" | the table cannot be rewritten before `SET GLOBAL fundb_binlog = COPY` is done with it | wait until `@@fundb_binlog` is `ON` |
| "Internal error; see the server log" | a bug | report it with the stack in the log |

### Symptoms

**Many errors 1213.** Do the transactions change the same rows? Through one FunDB server they wait for each other instead of failing. Do they read
ranges `FOR UPDATE`? Anything new in such a range is a conflict. Do they last long? Every second adds conflicts.

**Statements wait for locks.** `SHOW PROCESSLIST` lists connections, but not who holds a lock. Look for connections with the command
`Sleep` that belong to an application that forgot to commit: a transaction keeps its row locks until it ends, even when it is older than 5
seconds and can no longer succeed. `KILL id` releases them. It must run on the server that has the connection.

**A query is slow or takes more than 5 seconds.** `EXPLAIN` it. `type` `ALL` for a large table with a selective condition calls for an index. Is
`rows` far from the truth? `ANALYZE TABLE` takes a new sample. "Using parallel workers" is missing although the query is large? A stored function, `FOR UPDATE` or
a user variable prevents it. `FORCE INDEX` and other hints are accepted but have no effect, except `STRAIGHT_JOIN`, which fixes the order of joins. If it reads most of a very large table by design, no setting helps: keep a table with totals.

**Everything is slow.** `fdbcli --exec status` first. "Moving data" after a failure or a large load is normal and passes. Look at the CPU of the processes, then at the
threads of `fundb`.

**FunDB does not start or hangs at the start.** It waits for FoundationDB. Try `fdbcli -C FILE --exec status` with the same cluster file. Is the file
the current one? Are the coordinators reachable from this machine?

**"The database is unavailable".** More than half of the coordinators or too many copies are gone. Start the missing processes; their data is still there. Do not run
`configure new`, and do not delete data directories.

**`SHOW TABLES` lacks tables that exist.** Is it the right `-keyspace`? The account may also lack privileges for them.

**Space is not freed.** `DROP TABLE` and `DELETE` free it for new data; files shrink slowly. If a server was killed while sessions had
temporary tables, their rows stay behind. They do no harm but take space.

**Is a table consistent?** `CHECK TABLE` does not read it, it only tells whether it exists. An index is written in the same transaction as its row, so they
can differ only through a bug. If you suspect one, drop the index and create it again, and report what you saw.
