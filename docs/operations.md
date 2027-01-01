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
[Small servers](#small-servers) ·
[High availability](#high-availability) ·
[Changing the cluster](#changing-the-cluster) ·
[Long transactions](#long-transactions) ·
[Monitoring](#monitoring) ·
[Backup](#backup-and-restore) ·
[Loading data](#loading-data) ·
[Exporting data](#exporting-data) ·
[Covering indexes](#covering-indexes) ·
[Large values](#large-values) ·
[Events](#events) ·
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

FunDB needs FoundationDB 9.0, from the source it was built with. Compiling that takes hours on a small machine, so there are packages and a container image with both.

**What they need:** Linux on x86-64 with glibc 2.34 or later (Debian 12, Ubuntu 22.04, RHEL, Rocky or Alma Linux 9, or later ones), a processor with AVX, and [1 GB of memory](#small-servers). All processors for servers since 2011 have AVX, but
a virtual machine can hide it. Then the programs end with `Illegal instruction`; give the machine another CPU model, such as `host`. There are no packages for ARM: the scripts would make them on an ARM machine, but FoundationDB has to be compiled there, and nobody has tried.

If the [releases](https://github.com/Percona-Lab/FunDB/releases) have no packages yet, make them from the source: `make fdb`, once, then `packaging/build.sh`. They are in `build/packages`, and the image is `fundb:VERSION`.

### Packages

`fundb` has the server, `fundb-foundationdb` has FoundationDB and `fundb-setup`. The second one takes the place of FoundationDB's own packages and cannot be installed together with them.

```bash
apt install ./fundb_*_amd64.deb ./fundb-foundationdb_*_amd64.deb        # Debian, Ubuntu
dnf install ./fundb-*.x86_64.rpm                                        # RHEL, Rocky, Alma
fundb-setup single                                                      # FunDB with all its data on this machine
mysql -h 127.0.0.1 -u root -p --get-server-public-key                   # the password is in /etc/fundb/first-password
```

Nothing starts before `fundb-setup single`, because machines of a cluster need [another setup](#foundationdb-on-three-machines). It does what follows, and doing it again changes nothing:

1. writes `/etc/foundationdb/foundationdb.conf` for the memory and the cores of the machine, unless there is one, and a cluster file;
2. starts the service `foundationdb`, and creates the database with one copy of the data, unless there is one. **One copy means that the data is lost with the disk**, so make [backups](#backup-and-restore);
3. starts the service `fundb`. It listens on 127.0.0.1:3306 and on the [socket](#unix-socket) `/run/fundb/fundb.sock`. For other machines change `/etc/fundb/fundb.env`, and use [TLS](#security).

| Path | Is |
|---|---|
| `/etc/fundb/fundb.env` | the options of `fundb` |
| `/etc/fundb/first-password` | the random password that `root` got at the first start, readable only by the system's root. Change it with `ALTER USER`, then delete the file |
| `/etc/foundationdb/foundationdb.conf`, `fdb.cluster` | FoundationDB's processes, and where its coordinators are |
| `/var/lib/foundationdb/data`, `/var/log/foundationdb` | the data, FoundationDB's logs |
| `/var/lib/fundb/fdb.cluster` | FunDB's copy of the cluster file, which it keeps up to date |
| `journalctl -u fundb` | FunDB's log |

Install a new version in the same way. It keeps all of this and restarts both services if they run, so connections break; see [Upgrades](#upgrades). Removing the packages, also with `apt purge`, never deletes data, cluster file or
`foundationdb.conf`; after another installation and `fundb-setup single` everything is there again.

The `.tar.gz` has the same programs, for other systems. They find `libfdb_c.so` next to them, wherever you unpack it; the systemd units in it expect them in `/usr`.

### Container

```bash
echo 'FUNDB_PASSWORD=...' > .env                # of root, for the first start
docker compose -f packaging/container/compose.yaml up -d
```

The [compose file](../packaging/container/compose.yaml) starts one container with FoundationDB and FunDB, keeps the data in a volume, and opens port 3306 for this machine only. Without compose:

```bash
docker run -d --name fundb --restart unless-stopped -e FUNDB_PASSWORD=... -p 127.0.0.1:3306:3306 \
  -v fundb-data:/var/lib/foundationdb --memory 2g --memory-swap 2g --cpus 2 ghcr.io/percona-lab/fundb
```

* Both divide what the container may have, at each start: after a change of `--memory` a new container with the same volume fits again. If you change `foundationdb.conf` in the volume yourself, set `KEEP_CONFIGURATION=1`.
* Options of FunDB go after `single` or into `FUNDB_OPTIONS`.
* If one of the two processes ends, the container ends, so it needs a restart policy.
* It does not run as root. A directory of the machine in place of the volume has to belong to user 10001.
* For a new version take the new image and start a container with the same volume.
* For a cluster, `fundb-container foundationdb -address ADDRESS -without-fundb` and `fundb-container fundb` run one half each. They need the network of the machine (`--network host`). We have not tested a cluster of containers.

### By hand

`make fdb` and `make build` give all programs; copy them to the machines:

| From | To |
|---|---|
| `bin/fundb` | `/usr/local/bin/fundb` |
| `build/fdb/dist/lib/libfdb_c.so` | `/usr/local/lib/`, then run `ldconfig` |
| `build/fdb/dist/bin/*` | `/usr/local/bin/` |

### FoundationDB on three machines

This is for programs that were copied by hand. With the packages, they are in `/usr/sbin` and `/usr/bin`, users, directories and services exist, and `fundb-setup show -address 10.0.0.1 -without-fundb` prints a configuration to start from.

On each machine, `/etc/foundationdb/foundationdb.conf`, here for 8 cores and 32 GB:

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
| `-listen` | `127.0.0.1:3306` | address for clients. On others than the local machine FunDB starts only if the administrator has a password. Empty (`-listen ''`) for the socket only |
| `-socket` | off | path of a [Unix socket](#unix-socket) for clients on the same machine |
| `-socket-mode` | `0777` | permissions of the socket |
| `-require-secure-transport` | off | refuse clients that use neither TLS nor the socket (error 3159). The same as `SET GLOBAL require_secure_transport = ON`, but it lasts |
| `-cluster-file` | `$FDB_CLUSTER_FILE`, `./fdb.cluster`, `/etc/foundationdb/fdb.cluster` | how to find FoundationDB |
| `-keyspace` | `fundb` | name that separates several independent FunDB databases in one cluster |
| `-memory` | 60% of the memory of the machine or container, or 80% of what is available at the start if that is less, or what FoundationDB leaves on the same machine | bytes that the server may use. A statement fails before the server needs more, see [memory](#memory) |
| `-transaction-memory` | half of `-memory` | bytes that the changes of one transaction may need |
| `-fdb-client-threads` | 1 | network threads of FoundationDB's client. More than one need the next option |
| `-fdb-client-library` | | path of `libfdb_c.so`, which is loaded once per thread |
| `-tls-cert`, `-tls-key` | | PEM files. They enable TLS 1.2 and higher; clients may still connect without, unless their account has `REQUIRE SSL` |
| `-compatibility` | as stored, at first `mysql9.7` | sets the [compatibility mode](compatibility.md) of the instance: `mysql9.7`, `mysql8.0` or `mariadb` |
| `-auth-plugin` | `caching_sha2_password`, in `mariadb` mode `mysql_native_password` | for new accounts; or `mysql_native_password` for old clients |
| `-user` | `root` | administrator that is created when there are no accounts yet |
| `-reset-password` | | gives `-user` the password in `FUNDB_PASSWORD` and all it takes to log in |
| `-load-directory` | | directory with files for [`LOAD DATA`](#load-data) without `LOCAL` and of [`INTO OUTFILE`](#exporting-data) |
| `-duckdb-library` | where the system finds it | path of `libduckdb.so`, 1.2 or later, for [`FORMAT DUCKDB`](#exporting-data) |
| `-spool-directory` | the system's for temporary files | where DuckDB files are made. Tenants can export in this format only if the option is given |
| `-tenant-storage-hosts` | none | hosts of [S3 storage](#s3-storage) to which tenants can export, separated by commas. `*` stands for anything, as in `s3.*.amazonaws.com` |
| `-secret-file` | | file with a secret, the same for all servers of a keyspace. It encrypts the stored passwords of [replication](replication.md) sources and the secret keys of [S3 storage](#s3-storage) |
| `-peer-listen` | off | address for the other servers of the keyspace, to share row locks. Needed for [`PESSIMISTIC`](#row-locks). Use an address of the private network and allow only FunDB servers to connect: messages are not encrypted |
| `-peer-address` | that of `-peer-listen` | how the others reach it, if that differs, as in containers |
| `-tenants` | | [tenants](#tenants) to serve besides the instance itself: `all`, or names separated by commas |
| `-events` | on | the server takes part in executing [events](#events). `-events=false` leaves them to others |
| `-metrics-listen` | off | address for `http://.../metrics` and `/metrics/foundationdb`, for [Prometheus](#prometheus). It has no password, so use an address of the private network |
| `-mcp-listen`, `-mcp-allow-writes` | off | [AI agents](agents.md) work with the database at this address |
| `-slow-log` | off | log statements that take longer than this, such as `500ms`; the same as `slow_query_log = ON` and `long_query_time`, but it lasts |
| `-debug-listen` | off | address for Go's profiler. It has no password, so use 127.0.0.1 only |

### Unix socket

```bash
fundb -socket /run/fundb/fundb.sock ...
mysql -S /run/fundb/fundb.sock -uroot -p
```

It works beside the network or, with `-listen ''`, instead of it, and as in MySQL:

* Clients come from `localhost`. Accounts `...@localhost` and `...@'%'` fit, `...@'127.0.0.1'` does not. `SHOW PROCESSLIST` has `localhost` without a port.
* A socket counts as secure: `caching_sha2_password` needs neither TLS nor a public key, and `require_secure_transport` lets it pass. Accounts with `REQUIRE SSL` still need TLS.
* Limits and quotas for connections are the same as for the network.
* Everybody on the machine may connect and then needs an account and its password, as over `127.0.0.1`. `-socket-mode 0660` leaves out all but the user and group of the server.
* `@@socket` has the path, `@@port` and `@@skip_networking` tell about the network.

**Programs that connect to `localhost`** mean the socket, and look for it where their MySQL client was told: often `/var/run/mysqld/mysqld.sock`, `/run/mysqld/mysqld.sock` or `/tmp/mysql.sock`. Give FunDB
that path, or tell the program: in PHP with `mysqli.default_socket` and `pdo_mysql.default_socket`, in WordPress with `DB_HOST` set to `localhost:/run/fundb/fundb.sock`, for `mysql` with `socket=` in `~/.my.cnf`. Clients of MariaDB 11.4 or later expect TLS on a socket, too; without `-tls-cert` they need `--skip-ssl-verify-server-cert`.

A [tenant](#tenants) with a port has a socket of its own with the port at the end of the name, such as `/run/fundb/fundb.sock.3401`. Users of tenants without a port use the socket of the instance.

The file goes when the server ends. If the server was killed, the next one replaces it. It never replaces a socket on which somebody still listens, or a file that is no socket, but does not start.
Next to it is a file `.lock`, which keeps two servers from starting with the same path. The directory must exist, and the server must be able to write to it.

| Environment | Meaning |
|---|---|
| `FUNDB_PASSWORD` | password for the first start and for `-reset-password` |
| `GOGC`, `GOMEMLIMIT` | Go's garbage collector. If they are not set, FunDB adjusts it all the time: garbage takes about 1% of `-memory`, or as much as 50 to 400% of the heap in use allow |

FunDB logs to standard error, so systemd's journal has it. `SIGTERM` ends the server at once: open transactions are rolled back,
and clients have to connect again. If FoundationDB does not answer, it takes 6 seconds, as the server first tries to hand over what it was working on.

## Settings with an effect

FunDB accepts most of MySQL's system variables, because clients set them. These do something:

| Variable | Effect |
|---|---|
| `transaction_isolation`, `autocommit`, `transaction_read_only`, `completion_type` | as in MySQL |
| `innodb_snapshot_isolation` | `ON` in `mariadb` mode: at `REPEATABLE READ`, a transaction cannot change rows that others have changed since it began to read (error 1020). [What can happen at each level](architecture.md#what-can-happen-at-each-level) |
| `innodb_lock_wait_timeout` | seconds to wait for a row lock, 50 by default |
| `fundb_compatibility` | global, for all servers and lasting: the [compatibility mode](compatibility.md) |
| `fundb_lock_mode` | `PESSIMISTIC` (default), `LOCAL` or `OPTIMISTIC`: which transactions a statement waits for, see [row locks](#row-locks) |
| `max_execution_time` | milliseconds until a `SELECT` is ended; the hint `/*+ MAX_EXECUTION_TIME(n) */` sets it for one statement |
| `slow_query_log`, `long_query_time` | log statements that take longer than so many seconds, see [below](#slow-statements). `Slow_queries` counts them in any case |
| `fundb_bulk_load` | commits a transaction in parts when it gets near FoundationDB's limits, see [below](#loading-data) |
| `fundb_fast_load` | `ON` by default: [empty tables](#empty-tables) are filled with many transactions at once |
| `fundb_load_commit` | when `LOAD DATA` commits: `OFF` (default) for once at the end, see [LOAD DATA](#load-data) |
| `fundb_long_transactions` | global, for all servers and lasting: `ON` lets transactions and queries last longer than 5 seconds, `OFF` by default. [Long transactions](#long-transactions) |
| `fundb_long_transactions_max_history` | global, for all servers and lasting: bytes of old values that are kept for them at most, 10 GB by default |
| `fundb_large_transactions` | global, for all servers and lasting: `ON` lets a transaction change more than 10 MB, `OFF` by default. [Large transactions](#large-transactions) |
| `fundb_large_transactions_max_size` | global, for all servers and lasting: how many bytes, 0 (default) for as many as memory allows |
| `xa_detach_on_prepare` | `ON` by default, as in MySQL: a session can go on with other work after `XA PREPARE`. Not in `mariadb` mode |
| `fundb_max_prepared_transactions` | global: how many [XA transactions](#xa-transactions) can be prepared at a time, 10,000 by default |
| `js_lang.max_mem_size`, `js_lang.max_console_log_size` | global: bytes that a context of [JavaScript](#javascript) may have, 8 MB by default, and lines of its console, 1 MB by default |
| `fundb_binlog_javascript` | global: `ON` puts routines in JavaScript into the binary log as they are, for [replicas](replication.md#what-arrives-on-mysql) that have the language |
| `fundb_memory`, `fundb_transaction_memory` | read only: what [`-memory` and `-transaction-memory`](#memory) are on this server |
| `fundb_index_texts` | `ON` by default: new indexes hold the texts of their columns, see [covering indexes](#covering-indexes) |
| `local_infile` | global: allows `LOAD DATA LOCAL` |
| `innodb_compressed_columns_zip_level`, `innodb_compressed_columns_threshold`, `fundb_compressed_columns_zstd_level` | global: how [compressed columns](#compressed-columns) are stored |
| `fundb_vector_recall` | which part of the nearest rows a [vector search](architecture.md#vector-search) should find, 0.95 by default. 1 finds all, but takes longer |
| `max_points_in_geometry` | how many points per circle `ST_Buffer_Strategy` allows, 65,536 by default |
| `max_statement_time` | the same in seconds, for all statements that read or change tables, and for a `CALL` as a whole |
| `event_scheduler` | global, for all servers and lasting: `ON` executes [events](#events). `ON` by default, `OFF` in `mariadb` mode and in branches |
| `fundb_parallel_workers` | global: how many workers one query may use, 0 for as many as there are CPU cores |
| `fundb_binlog`, `binlog_expire_logs_seconds`, `binlog_row_image` | global, for all servers and lasting: the [binary log](replication.md#mysql-as-a-replica-of-fundb) |
| `sql_log_bin` | `0`: replicas do not get what the session does |
| `sql_mode`, `time_zone`, `foreign_key_checks`, `group_concat_max_len`, `cte_max_recursion_depth`, `sql_select_limit`, `div_precision_increment`, `sql_generate_invisible_primary_key` and other settings of the language | as in MySQL |

Those about buffers, caches, the optimizer and logs keep what you set and change nothing. **This includes `max_connections` and
`wait_timeout`**: FunDB limits neither the number of connections nor how long they are idle, see [below](#sizing-and-tuning).

`SET GLOBAL` applies to new sessions of the same server and is gone when that ends. There is no configuration file with
variables. `SET PERSIST` is not supported.

## Sizing and tuning

**Client threads.** The network thread of FoundationDB's client is the first bottleneck. With one thread a server reached 30,000 point
selects per second, with six 64,000 ([measurements](../bench/README.md#more-client-threads-for-foundationdb)). 4 threads are a good start for a server on 16 cores. The
threads also carry the reads of large queries. If one of `fundb`'s threads uses 100% of a core in `top -H`, add some.

**Connections.** One server was tested with [100,000 connections](../bench/scaling/README.md#many-connections) that sent a query every 5 seconds each. A connection takes about
35 KB of memory, and CPU time only for its queries. What the system needs:

* As many open files as connections, and some hundred more: `LimitNOFILE=200000` in the systemd unit, or `ulimit -n`. Without that, clients wait to be accepted
  and the log says `too many open files`.
* One client machine can open about 28,000 connections to one address and port with Linux's defaults. `sysctl net.ipv4.ip_local_port_range="1100 65000"`
  allows 64,000. This concerns proxies above all.
* If many clients connect at the same moment, as after a restart, raise `net.core.somaxconn` and `net.ipv4.tcp_max_syn_backlog` to 16384.

**Memory.** If FunDB shares the machine with FoundationDB, whose processes take 4 GB each as a rule and up to 8, it takes only what they leave. With less than about 8 GB in total, FoundationDB needs [other settings](#small-servers). [What counts and what happens at the limit](#memory).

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

### Small servers

FunDB and FoundationDB run together on a machine with **1 GB of memory and one core**, if FoundationDB gets other settings than its defaults. These are for 4 GB or more for each `fdbserver`: on a machine with 2 GB and 2 cores, the system
ended FoundationDB three times in one of our tests, because it had no memory left. No data was lost, but everything waited.

`fundb-setup single` and the container image choose the settings [when they are installed](#installing). `fundb-setup show` prints them for any machine:

```bash
fundb-setup show                          # for this one
fundb-setup show -memory 2048 -cores 2    # MiB
fundb-setup write -force                  # after the machine has changed; keeps a copy of the old file
systemctl restart fundb                   # it takes what FoundationDB leaves
```

`fdbmonitor` notices the new file and restarts the processes.

**What differs from the defaults**, for one process of FoundationDB that does everything:

| Setting | Default | 1 GB | 2 GB | 4 GB, 2 cores | Is |
|---|---:|---:|---:|---:|---|
| `memory` | 8 GiB | 540 MiB | 1164 MiB | 2412 MiB | where `fdbserver` ends itself, to be started again by `fdbmonitor`. It should never get there |
| `cache-memory` | 2 GiB | 67 MiB | 205 MiB | 530 MiB | cache for data that was read. Write it for each process, also for one that only has the log: `fdbserver` does not start if `memory` is less than its cache would be |
| `knob_commit_transaction_batch_interval_from_idle` | 0.5 ms | 0 | 0 | 0 | how long a commit waits for others if nothing else goes on. With 0 one connection made a third more updates per second, and many were not slower, so `fundb-setup` sets it on machines of any size |
| `knob_target_bytes_per_storage_server` and ten more | 1 GB | 146 MB | 446 MB | default | how much of what was written may be in memory, because it is not in the data files yet. When it gets near that, FoundationDB slows down the writers |
| FunDB's memory, without an option | 60% of the machine | 300 MB | 650 MB | 1.3 GB | what the others leave, see [Memory](#memory) |
| processes | | 1 | 1 | 1 | with 4 cores and 4 GB it is one for data and one for the log, which wrote about a third more in our test; with 2 cores that was no gain |

The system keeps 128 MB and a sixteenth of the machine. The other ten settings follow from the queue; `fundb-setup show` prints them all. They are FoundationDB's internal ones, tested with exactly the version that belongs to FunDB, so write the file again after an upgrade.
The storage engine is `ssd-redwood-1` as everywhere: `ssd-2` was slower and took more memory. A swap file is no replacement for these settings; we have tested without any.

**What to expect.** The container image on 12/31/2026 with one container for both programs, limited to these cores and this memory, no swap. sysbench ran outside, with 4 tables of 250,000 rows, 16 connections (32 for writes and inserts), 20 seconds each.
Data was on a disk in memory, so real disks can be slower; the last column had one that did 3,000 operations and 125 MB per second. Other tests ran on the same machine, so take the numbers as a rough guide.

| | 1 core, 1 GB | 1 core, 2 GB | 2 cores, 2 GB | 2 cores, 4 GB | 1 core, 1 GB, slow disk |
|---|---:|---:|---:|---:|---:|
| loading the tables, 1 million rows with an index each | 108 s | 49 s | 34 s | 30 s | 107 s |
| point selects per second | 6,300 | 5,900 | 9,300 | 9,200 | 3,100 |
| `oltp_read_only`, queries per second | 6,000 | 7,000 | 11,900 | 11,700 | 3,000 |
| `oltp_read_write`, queries per second | 4,700 | 5,300 | 9,600 | 8,700 | 2,600 |
| `oltp_write_only`, queries per second | 5,600 | 6,200 | 11,500 | 10,700 | 3,500 |
| inserts per second | 3,600 | 3,200 | 5,100 | 5,100 | 1,700 |
| `LOAD DATA`, 1.5 million rows, 230 MB, one index | 150 s | 73 s | 56 s | 55 s | 153 s |
| ready after a restart, or after `kill -9` | 3 s | 3 s | 3 s | 3 s | 3 s |

In each of them, nothing was ended by the system. On the machines with 2 and 4 GB and the one with the slow disk, 90 seconds of writes by 32 connections together with a `LOAD DATA` of 1.5 million rows, sorting, grouping, joining and dumps followed, all at once, then a restart, and a `kill -9` of everything: all loaded rows were there. The highest use of memory was 0.64 GB of 1 GB, 1.2 to 1.5 GB of 2 GB, and 1.8 GB of 4 GB; the rest is for the system.

**Where the limits are:**

* **Large queries.** With 1 GB, FunDB has about 300 MB. Sorting 250,000 rows of 60 bytes failed with error 3170 in one of two runs, while grouping and joining tables of this size worked. New connections may get error 1041 for a moment then. The server goes on.
* **Loading much.** FoundationDB keeps each change in memory for 5 seconds, at about 1 kB for each row and each index entry, whatever its size. So a queue of 100 MB lets through about 20,000 rows and index entries per second in the long run, and one of 300 MB nearly as much as the default did here.
  Use `LOAD DATA ... COMMIT EVERY`, and expect statements beside it to wait longer.
* **The 5 seconds** of FoundationDB for a query are reached earlier with less CPU. While everything ran at once, a dump of 1.5 million rows failed most of the time.
* **Disk.** FoundationDB took about 3 GB when about 0.5 GB of rows and index entries were loaded, as it keeps old pages for a while, and its logs take up to 100 MB for each process. It stops writing when less than 5% of the disk is free. Have at least 10 GB.

**Too small** is a machine with less than about 750 MB, and `fundb-setup` says so: the queue would be so short that writing nearly stops. If you see any of the following, give the machine more memory, or move FunDB or FoundationDB to another one:

* `Out of memory` in the kernel's log, or `exited` in the log of `fdbmonitor` (`journalctl -u foundationdb`);
* the warning `FoundationDB's processes may need more memory than this machine has for them` in FunDB's log at the start: they run with the defaults, or with settings for a larger machine;
* `fdbcli --exec status` reports `storage_server_write_queue_size` as what limits the performance, while the CPU has little to do: writing waits for the short queue.

`status` always warns that 4 GB per process are recommended. With these settings you can ignore that.
## High availability

**FunDB servers** are interchangeable. Put a TCP proxy such as HAProxy in front of them, or give the application a list of addresses. When a
server ends, its connections break and its transactions are rolled back; other servers are not affected, and there is no failover
or recovery to wait for. Applications have to reconnect and repeat the transaction.

Several servers also do more work than one. Spread connections evenly over them, and choose how they [lock rows](#row-locks).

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

## Row locks

`fundb_lock_mode` chooses which transactions wait for each other when they change the same rows: `SET GLOBAL` for new sessions of a server,
`SET SESSION` for one session. Results are correct in all modes. What differs is who waits, and who gets error 1213 and has to repeat the transaction.

| Mode | Waits for transactions | Good for |
|---|---|---|
| `PESSIMISTIC`, the default | of all servers with `-peer-listen`; without that option, of the same server | applications written for InnoDB, which expect to wait and seldom repeat |
| `LOCAL` | of the same server | several servers, if transactions on the same rows use the same one or the application repeats what fails |
| `OPTIMISTIC` | none | applications that repeat what fails, and rows that are rarely changed by two at the same time |

TPC-C, where every order changes one of ten rows per warehouse, on 6 data machines ([details](../bench/scaling/README.md#lock-modes)):

| FunDB servers, client threads | `PESSIMISTIC` | `LOCAL` | `OPTIMISTIC` |
|---|---:|---:|---:|
| 1, 64 | 71,481 tpmC, 0.08% failed | 82,118, 0.04% | 74,788, 9.6% |
| 2, 128 | 114,259, 0.06% | 123,246, 9.7% | 120,917, 17.0% |
| 3, 192 | 139,816, 0.07% | 150,019, 16.9% | 146,235, 23.0% |

So with several servers, start all of them with `-peer-listen`. It costs 7 to 13% of the throughput when load is highest, and nothing for reads without locks.
All servers of a keyspace should have the option: one without it does not see the locks of the others.

Even with `PESSIMISTIC`, applications have to be ready for error 1213, as with InnoDB. There are no locks on ranges, so a row that appears in a range which another
transaction has read `FOR UPDATE` still is a conflict.

## Long transactions

Transactions and queries end after 5 seconds, because FoundationDB forgets old versions. For most applications that is enough. For reports, dumps and long transactions you can lift this limit:

```sql
SET GLOBAL fundb_long_transactions = ON;                        -- for all servers, and lasting
SET GLOBAL fundb_long_transactions_max_history = 50000000000;   -- bytes, 10 GB by default
```

From then on, FunDB keeps old values itself; [how](architecture.md#long-transactions). It needs a few seconds until servers know, and a transaction that began before is still bound by the 5 seconds.
Each tenant has the setting for itself, a [branch](#snapshots-and-branches) cannot have it.

**What it costs.** Every write also stores the value that was there before, for at least a minute, and longer as long as a transaction needs it. Measured on one machine with 16 cores and all
processes on it, 64 connections, 4 tables of 250,000 rows (TPC-C: 10 warehouses, 32 connections):

| | Off | On | |
|---|---|---|---|
| point selects per second | 51,200 | 50,300 | -2% |
| `oltp_read_only`, queries per second | 64,200 | 62,300 | -3% |
| `oltp_read_write`, queries per second | 46,000 | 39,300 | -15% |
| `oltp_write_only`, queries per second | 43,100 | 31,100 | -28% |
| inserts per second | 15,600 | 11,400 | -27% |
| updates of an indexed column per second | 15,900 | 11,000 | -30% |
| TPC-C, tpmC | 45,500 | 38,800 | -15% |

So leave it off if nothing needs it. You can also turn it on for the night with the reports; a transaction can use it as soon as the history goes back to its start.

**What it does not change.** A transaction can still write 10 MB at most, and the old values are part of that, so fewer rows fit. [Large transactions](#large-transactions) lift this too. Others wait for the row locks of a long transaction until it ends, and the longer it
takes, the more likely is a [conflict](#symptoms) at the end. Transactions that only read, and queries, conflict with nobody.

* Reads of an old transaction are slower, because each also looks for old values: a single row by one read per minute that has passed since the start. In a test with 32 connections that update, reading
  a row took 0.6 ms at the start and 1.3 ms after 80 seconds, and a sum over 385,000 rows 89 and 130 ms.
* If somebody alters a table, transactions that began before get error 1412 when they use it, as with InnoDB.
* `INSERT ... SELECT` at `READ COMMITTED` does not mind if others change the rows it reads, as in InnoDB. At `REPEATABLE READ`, which makes sure that they are current, a copy of a busy table ends in a conflict.
* If the history gets larger than the limit, the oldest part goes, and transactions that need it end with error 1213, "needs older data than there is". The log has a warning.

```sql
SHOW GLOBAL STATUS LIKE 'Fundb_long%';   -- bytes of history, how far it goes back, age of the oldest transaction that lasts
```

The bytes are an estimate by FoundationDB, and come on top of the size of the database, multiplied by the number of copies.

## Memory

A server has a limit for its memory. If you do not set `-memory`, it is 60% of what the machine or the container has, or 80% of what is available when the server starts if that is less. If FoundationDB's processes run on the same machine, it is at most what they may need according to their settings and what the system needs leave, but at least a fifth of the machine; a warning in the log says when that does not fit. The log says at the start what it is, and so does `SELECT @@fundb_memory`.
**When memory gets short, single statements or transactions fail, not the server.**

What counts is the whole process, with FoundationDB's client and other libraries. It consists of:

| | Needs |
|---|---|
| Results of queries, dumps, exports | little, whatever their size: rows go to the client while they are read, and a slow client slows the reading down |
| Sorting, `GROUP BY`, `DISTINCT`, `UNION`, window functions, hash joins, derived tables, a cursor | the rows, groups or hash tables |
| Open transactions | their changes and locks, see [large transactions](#large-transactions) |
| Each connection | about 35 KB |
| [JavaScript](#javascript) | from 1.3 MB per session that runs scripts, up to `js_lang.max_mem_size`. All contexts together get half of the server's memory at most |

Nothing goes to disk, so a query that needs more than there is fails. It often helps to give it less to keep: `ORDER BY` with a `LIMIT` keeps only the first rows, `GROUP_CONCAT` only as much as `group_concat_max_len` lets through, and with an index in the order of `ORDER BY` or `GROUP BY` nothing has to be sorted.

A table can be many times larger than the memory and still be dumped in one consistent state. With `-memory 400000000`, each of these read a table of 4 GB with 4 million rows and [long transactions](#long-transactions) on, and the process never used more than 313 MB:
`mysqldump --single-transaction` (21 s), `SELECT * ... INTO OUTFILE` (10 s), `SELECT *` in a transaction with a consistent snapshot (24 s), in descending order (26 s), and with a client that was slow to read (68 s). They ran at the same time on one machine with 16 cores, 12/2026.

At the limit:

1. From 90% on, statements that collect more and more rows wait, except the one that has most. When it is done, there is room for the next.
2. If that does not help, the server ends the statement that needs most, with error 3170. If it is an idle client whose open transaction needs most, it ends the connection, which rolls the transaction back. Then it looks again.
3. Until there is memory again, new connections get error 1041.

Apart from that, the changes of one transaction may take half of `-memory` at most, or what `-transaction-memory` says. One that needs more fails with error 1197.

`fundb_memory_bytes{part="statements"}` and `fundb_memory_limit_bytes` in the [metrics](#prometheus), the panel "Memory for statements" of the [dashboard](#dashboard-for-grafana), and `SHOW GLOBAL STATUS LIKE 'Fundb_memory%'` show how close a server is, and how many statements have failed for it.
The limit is watched ten times a second, and a statement that is about to keep more waits for the result, so the process can be above it for a moment: in tests with a limit of 400 MB by up to a tenth as a rule, and more with single values of tens of MB. Leave some memory free, as the default does. [Tenants](#tenants) in one process share its limit.

## Large transactions

A transaction can change 10 MB, including keys and index entries, because FoundationDB commits no more at once. If you cannot divide a larger one, because all of it has to appear at the same moment, lift the limit:

```sql
SET GLOBAL fundb_long_transactions = ON;     -- needed for it, see above for what it costs
SET GLOBAL fundb_large_transactions = ON;    -- for all servers, and lasting
```

Nothing changes for transactions below 10 MB. Larger ones commit in several steps, but others see all of their changes at one moment or none, also if a server dies; [how](architecture.md#large-transactions). This goes for all statements, also for `LOAD DATA`,
which then takes larger files as one transaction. Each [tenant](#tenants) has the setting for itself.

Measured on one machine with 16 cores and all processes on it, rows of 1 kB and one secondary index:

| One transaction | Time until it has committed |
|---|---|
| `INSERT` of 100,000 rows, 105 MB | 3.3 s |
| `UPDATE` of a column in all of them, 105 MB | 4.7 s |
| `INSERT` of 450,000 rows, 470 MB | 21 s |

Next to it, 16 connections ran sysbench's read-write mix on other tables. Their throughput fell from about 1,300 transactions per second to 200 to 500 for about 4 seconds, while the changes were stored, and was 500 to 1,150 for the next 20 seconds, while they were moved.

**What to know:**

* **Memory.** Changes are in the memory of the server until the commit. The server needs about 3 to 4 times their size, and at least 1 to 2 kB for each row: 730 MB more for an `INSERT` of 210 MB, 2.3 GB for 840 MB, 1.6 GB for a million rows of 60 bytes.
  One transaction may use half of the server's [memory](#memory) at most, or it fails with error 1197 and changes nothing. `fundb_large_transactions_max_size` sets a limit in bytes of changes in addition. For loading many GB, [`COMMIT EVERY`](#load-data) is the better way.
* **Others on the same tables** can read all the time. They can write, too, except for a moment during the commit: who wants to commit something to these tables then waits, and may get error 1213 afterwards, as after any conflict. The rows
  that the transaction has changed are locked until it ends, as usual.
* **Two large ones** on the same table at the same time: the second fails with error 1213, even if they change different rows.
* **After the commit** the changes are moved to their usual place in the background. Reading these tables takes a bit longer until then. `ALTER TABLE` and other DDL on them, `CREATE SNAPSHOT`, `CREATE BRANCH` and turning on the binary log wait for it and speed it up.
* **Space.** Until the history is cleared, about a minute later, a large `UPDATE` needs about twice the size of its changes in addition. Let `fundb_long_transactions_max_history` be larger than that.

* **With the [binary log](replication.md#what-it-costs)** the events are stored in addition, so the commit takes longer and needs about a third more memory. [Replicas](replication.md#what-it-costs) get it as one transaction.
* **`FULLTEXT` and `VECTOR` indexes** make the changes larger: there is an entry for each word of a row, and each vector gets its cluster during the commit.

**Where the 10 MB stay:** for temporary tables, in branches, and for tables whose existing rows are still being copied to the binary log. Error 1197 then says why.

```sql
SHOW GLOBAL STATUS LIKE 'Fundb_large%';   -- how many, failed ones, bytes, what is still being moved
```

## XA transactions

An XA transaction is one part of a transaction over several databases, for example FunDB and MySQL, or two tenants. A coordinator, usually a part of the application server, has each database prepare its part. Only when all have
promised that they can, it tells them to commit.

```sql
XA START 'order-4711', 'stock', 1;       -- global part, name of the branch, number of the format
UPDATE stock SET n = n - 1 WHERE id = 7;
XA END 'order-4711', 'stock', 1;
XA PREPARE 'order-4711', 'stock', 1;     -- from here on it survives everything
XA COMMIT 'order-4711', 'stock', 1;      -- in any session, on any server, at any time
```

Statements, states and errors are those of MySQL 9.7. After `XA PREPARE` the transaction is stored in FoundationDB. It survives the end of its session, of all FunDB servers and of the cluster, for days or months. It keeps its row locks: others who want to change these rows wait,
on all servers and in every [`fundb_lock_mode`](#row-locks), and get error 1205 after `innodb_lock_wait_timeout`. Ordinary reads see the rows as they were, and do not wait. [How it works](architecture.md#prepared-xa-transactions).

For the program that coordinates:

* **`XA PREPARE` can fail** with error 1613 or 1614, because somebody else has changed what the transaction relies on, or because it took too long. It has been rolled back then, and the whole transaction has to be repeated.
* **When the connection breaks during `XA PREPARE`**, or it fails with error 1180, the outcome is not known. `XA RECOVER` lists what is prepared, for all servers together. Decide to roll back, and repeat `XA ROLLBACK` until it succeeds or says 1397, as with MySQL.
* **Transactions in several databases can wait for each other** without any of them seeing the deadlock. Only `innodb_lock_wait_timeout` ends this, so give the sessions a small one.
* Until `XA PREPARE` the limits are those of other transactions: 5 seconds and 10 MB, unless [long](#long-transactions) and [large](#large-transactions) transactions are on. After it there is no limit of time.
* `XA RECOVER` needs the privilege `XA_RECOVER_ADMIN`, as in MySQL. `FORMAT='SQL'` shows XIDs as the other statements take them, as in MariaDB, and `CONVERT XID` shows them in hexadecimal. Everybody who knows the XID can finish the transaction.

### Forgotten ones

A prepared transaction whose coordinator is gone keeps its locks for ever, and holds up `ALTER TABLE` and `DROP TABLE` for its tables, which fail with error 1205 after `lock_wait_timeout`. Watch for it:

```sql
SELECT xid, user, prepared, age_seconds, tables, `rows`, bytes FROM information_schema.fundb_prepared_transactions ORDER BY prepared;
```

`fundb_prepared_oldest_seconds` tells the same to [Prometheus](#prometheus), `Fundb_prepared_oldest_seconds` is a status variable, and `health_check` for [AI agents](agents.md) warns after 10 minutes. What to do:

1. Start the coordinator again. It knows from its log how each transaction ends, and finishes them.
2. If it will not come back, look whether the other databases have committed their parts of the same transaction (the first part of the XID). If one has, `XA COMMIT`; if none has and all have it still prepared, or do not know it, `XA ROLLBACK`. The XID in the list can be pasted: `XA ROLLBACK X'6f72',X'',1`.

### Limits and side effects

| What | How it is |
|---|---|
| Number of prepared transactions | `fundb_max_prepared_transactions`, 10,000 by default, 0 for any. Their locks may need an eighth of a server's memory, because each server has all of them. The next `XA PREPARE` fails with error 1401 and is rolled back |
| More than 20,000 changed rows | locks also cover the gaps between neighbouring rows |
| A transaction that has only read | keeps its locks from `FOR UPDATE` and `SERIALIZABLE` until its end. MySQL lets go of them |
| `DROP TENANT` | refused with error 1210 while the tenant has prepared transactions |
| [Snapshots and branches](#snapshots-and-branches), dumps | are without what is prepared, but not committed |
| [Backups](#backup-and-restore) | contain them. After restoring, finish or roll back what `XA RECOVER` lists |
| `SET GLOBAL fundb_binlog = ON` or `COPY` | waits until none is prepared |
| Others | pay nothing if XA is not in use. The first `XA START` of an instance switches it on for all servers, which takes some milliseconds and has transactions repeat that are about to commit. While it is on, each commit also names the rows it changes a second time, for small rows about a third less fits into the 10 MB of a transaction. After 10 minutes without XA it is off again |

## JavaScript

Stored functions and procedures can be written in JavaScript (ECMAScript 2025):

```sql
CREATE FUNCTION slug(s VARCHAR(200)) RETURNS VARCHAR(200) DETERMINISTIC LANGUAGE JS AS $$
  return s.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().replace(/[^a-z0-9]+/g, '-');
$$;
SELECT slug('Crème brûlée, à la carte');    -- creme-brulee-a-la-carte
```

There are two forms, because Percona Server and MySQL Enterprise differ in how values are converted and in the texts of errors. Take the one that you know, or that your routines come from. They work in every [mode](compatibility.md).

| | `LANGUAGE JS`, as in Percona Server 9.7 | `LANGUAGE JAVASCRIPT`, as in MySQL Enterprise 9.7 |
|---|---|---|
| `DATE`, `DATETIME`, `TIMESTAMP` | text | `Date` |
| `BINARY`, `BLOB` | `DataView` | `Uint8Array` |
| `BIGINT` | a number, or a `BigInt` if a number is not exact | a number, or text if a number is not exact |
| `DECIMAL` | text | text |
| `JSON` | the object | the object |
| `VECTOR`, `SET` | `DataView`, text | `Float32Array`, `Set` |
| `NULL` | `null` | `null` |
| `await` | no, unless the routine has libraries | yes |
| Error of a script | 6000, `Error: ...` | 6113, `JavaScript> Error: ...` |

`OUT` and `INOUT` parameters are variables that the script sets. A string is a body too: `AS 'return a + 1'`. Bodies between `$$`, or between `$name$`, can contain quotes; clients send them only if they know them, as `mysql` 9 does.

**Rights:** Creating and changing routines in JavaScript, and libraries, needs `CREATE_JS_ROUTINE` as well as `CREATE ROUTINE`; `GRANT CREATE_JS_ROUTINE ON *.* TO ...`. Using them needs `EXECUTE`. A script runs with the rights of its definer or its caller, by `SQL SECURITY`, and has no access to files, the network or the server's process.

**Mark functions `DETERMINISTIC` if they are.** Then a query calls them on all cores. The planner measures how long calls take, and uses more cores when that is worth it.

### SQL in procedures

A procedure, in either form, can run statements in the transaction of its caller:

```sql
CREATE PROCEDURE archive(IN days INT, OUT moved INT) LANGUAGE JAVASCRIPT AS $$
  const old = session.runSql('SELECT id FROM orders WHERE created < NOW() - INTERVAL ? DAY FOR UPDATE', [days]).fetchAll();
  const insert = session.prepare('INSERT INTO orders_old SELECT * FROM orders WHERE id = ?');
  for (const row of old) insert.bind(row.id).execute();
  insert.deallocate();
  moved = old.length;
$$;
```

| | |
|---|---|
| `session.runSql(text, values, options)`, `session.sql(text, options).execute()`, `session.prepare(text)` with `bind`, `execute`, `deallocate` | statements |
| `getColumns()`, `getColumnNames()`, `fetchOne()`, `fetchAll()`, `nextResult()`, `getAffectedItemsCount()`, `getAutoIncrementValue()`, `getWarnings()` | results |
| `startTransaction()`, `commit()`, `rollback()`, `setSavepoint()`, `rollbackTo()`, `releaseSavepoint()` | transactions |
| `session.name` | the user variable `@name` |
| `session.getSchema(name)`, `getDefaultSchema()`, `getTable()`, `getFunction()`, `getProcedure()` | tables, and routines as functions of JavaScript |
| option `passResultToClient: true` | sends the rows to the client, as a `SELECT` in a procedure does |
| `new mysql.SqlError(state, text, number)` | an error for the caller, which a `HANDLER` can catch. A failed statement throws one with `errno` and `sqlState` |

A function cannot run statements; it gets an error that says so. It can be called in triggers and views like one in SQL, but not in generated columns, defaults, `CHECK` and functional indexes, as in MySQL and Percona Server.

### Libraries

```sql
CREATE LIBRARY shop.tax LANGUAGE JAVASCRIPT AS $$ export const rate = 0.19; export function gross(n) { return n * (1 + rate) } $$;
CREATE FUNCTION shop.gross(n DOUBLE) RETURNS DOUBLE DETERMINISTIC LANGUAGE JAVASCRIPT USING (shop.tax AS t) AS $$ return t.gross(n) $$;
```

`ALTER LIBRARY` changes the comment, `ALTER FUNCTION ... USING (...)` the list, `SHOW CREATE LIBRARY`, `SHOW LIBRARY STATUS`, `information_schema.LIBRARIES` and `ROUTINE_LIBRARIES` show them. A library cannot import others. Replace one by dropping and creating it; the next call uses the new one.

### Finding mistakes

| Function | Shows |
|---|---|
| `JS_GET_LAST_ERROR()`, `JS_GET_LAST_ERROR_INFO()` | the last exception that nobody caught, and the same with its place and stack |
| `JS_GET_CONSOLE_LOG()`, `JS_GET_CONSOLE_LOG_JSON()`, `JS_CLEAR_CONSOLE_LOG()` | what scripts of this session have written with `console.log` and its like |
| `MLE_SESSION_STATE('stdout')`, `'stderr'`, `'stack_trace'`, `MLE_SESSION_RESET()` | the same in MySQL's way |
| `JS_GET_MEMORY_USAGE_JSON()`, `SHOW GLOBAL STATUS LIKE 'Js_lang%'` | memory of the session's scripts; contexts, memory and calls of the server |

### Limits

* A context, which a session has for each account with whose rights its scripts run, may have `js_lang.max_mem_size`. A script that needs more fails with an error, and the context starts anew: what scripts left in `globalThis` is gone. All contexts of a server get half of its [memory](#memory) at most; after that, scripts fail with error 3170 until others are done.
* `KILL`, `max_execution_time` and `max_statement_time` end a script within some milliseconds, also in the middle of a loop. Nothing else ends an endless loop, so set `max_statement_time` where users write scripts.
* The engine has no compiler for hot loops, as MySQL and Percona Server have. It is fast with short functions and slow with long calculations: [numbers](architecture.md#javascript).
* Dates of scripts are in UTC, whatever `time_zone` is.
* The body is part of the definition, which has [100 kB](architecture.md#limits-and-where-they-come-from) at most. So has a library.

## Changing the cluster

FunDB servers and FoundationDB machines are added and removed independently, while everything runs. No statement has to be repeated by hand and
nothing has to be told where data is.

| What is short | How to see it | Add |
|---|---|---|
| CPU for SQL | `fundb` uses most of its machine | a FunDB server |
| CPU or disk for data | processes of class `storage` or `log` above 80% in `fdbcli --exec 'status details'`; a growing storage queue in `status` | FoundationDB machines |
| Disk space | `status`: "Operating space". FoundationDB stops writes when less than about 5% is free | FoundationDB machines |

### More or fewer FunDB servers

Start another `fundb` with the same options and cluster file, and add it to the proxy or the application's list. It is ready in seconds, because it has no data. If
sessions use [`PESSIMISTIC`](#row-locks) locks, give it `-peer-listen` like the others.

To remove one, take it out of the proxy, wait until its connections are gone, and stop it.

### Growing FoundationDB

1. Install FoundationDB on the new machines, in the same version, with the same `foundationdb.conf` and the cluster's current `fdb.cluster`.
2. If a machine was removed before, take it back: `fdbcli --exec 'include 10.0.0.7'`. Skip this for new ones.
3. Start `fdbmonitor` on all new machines at about the same time. Starting them one by one moves some data twice.
4. Watch `fdbcli --exec status`: "Moving data" rises, then falls to nearly 0. `status details` shows the new processes at work.
5. If there are more processes of class `transaction` or `log` now, let FoundationDB use them: `fdbcli --exec 'configure logs=6'`. This interrupts
   commits for a second or so.
6. With 5 machines or more, have 5 coordinators: `fdbcli --exec 'coordinators auto'`. FunDB servers follow by themselves and rewrite their cluster file, which
   has to be writable for them.

Shards move to the new machines by themselves, and those with much load are spread too. It takes as long as copying the share of the new machines:
from 3 to 6 machines that is half of all data.

TPC-C while 3 machines became 6, with 24 GB in two copies ([details](../bench/scaling/README.md#growing-under-load)):

| | At full load | At moderate load |
|---|---:|---:|
| tpmC before | 60,201 | 41,343 |
| lowest 30 seconds | 52,000 | 37,000 |
| slowest 5 seconds | 34,512 | 34,992 |
| after | 106,201 | 48,599 |
| time until data was even | 150 s | 170 s |

What to expect:

* **Throughput can fall before it rises** if the machines are full: they have to send their data besides their work. At moderate load the difference was
  hardly visible. So grow early, at 60 to 70% CPU, or at a quiet time.
* **Commits stop for about a second** when machines join or leave and when logs or coordinators change. A transaction that is committing at that very moment ends with
  error 1180: it may have been applied or not. In our tests that was about one per busy connection. Applications have to look before they repeat such a transaction.
* **Do not slow the copying down.** We tried it with FoundationDB's `storage_fetch_keys_rate_limit`: the phase with less throughput got longer and not milder.

### Shrinking FoundationDB

1. Check that the rest can do the work: with half of the machines gone, the others have twice the load and twice the data. CPU should be below 40% before you halve a cluster, and
   data after the change should fill less than two thirds of the disks.
2. Move coordinators away from the machines: `fdbcli --exec 'coordinators 10.0.0.1:4500 10.0.0.2:4500 10.0.0.3:4500'`.
3. `fdbcli --timeout 0 --exec 'exclude 10.0.0.4 10.0.0.5 10.0.0.6'`, all in one command, or data moves from one to the next.
   It returns when these machines hold nothing any more. Interrupting it does not stop the move; `include` does.
4. **Only then** stop `fdbmonitor` there. If the machines are to come back one day, `include` them before you start them again.

TPC-C while 6 machines became 3 ([details](../bench/scaling/README.md#shrinking-under-load)):

| | At full load | At moderate load |
|---|---:|---:|
| tpmC before | 102,599 | 47,649 |
| while data moved | 79,299 | 37,334 |
| after | 56,931 | 40,841 |
| time until the machines were empty | 675 s | 114 s |

**Shrink at a quiet time.** The remaining machines have to fetch all the data, and at full load they have no CPU left for that. The move then took six times as long.

A machine that is stopped without `exclude` counts as a failure: with `double`, nothing is lost and FoundationDB makes new copies, but until these exist a second
failure can lose data.

### Other changes

| Task | How |
|---|---|
| Replace a machine | add the new one, then `exclude` the old one |
| Change coordinators | `fdbcli --exec 'coordinators 10.0.0.1:4500 10.0.0.3:4500 10.0.0.4:4500'`, or `coordinators auto` |
| Change copies | `fdbcli --exec 'configure triple'` |
| Change the storage engine | `configure storage_migration_type=gradual ssd-redwood-1`; read FoundationDB's documentation first |

## Tenants

A tenant is a FunDB instance of its own in the same cluster: with its port, accounts, databases and settings. The instance that `fundb` is
started for is the operator's. It manages the tenants.

```bash
fundb -listen 10.0.0.5:3306 -tenants all ...
```

```sql
-- in the operator's instance; needs the SUPER privilege
CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY '...' PORT 3310 MAX_CONNECTIONS 200 MAX_STORAGE '50G' REQUEST_UNITS 5000;
SHOW TENANTS;
ALTER TENANT shop REQUEST_UNITS 10000;
ALTER TENANT shop ADMIN 'ann' IDENTIFIED BY '...';   -- a lost password
ALTER TENANT shop SUSPEND;                           -- ends its connections and keeps the data
ALTER TENANT shop RESUME;
ALTER TENANT shop RENAME TO store PORT 3400;
DROP TENANT shop;                                    -- the data is gone 20 seconds later
```

`mysql -h 10.0.0.5 -P 3310 -u ann -p` then works like a MySQL server of Ann's own. Without `PORT`, a tenant gets the first free one from 3310.
All servers with `-tenants` serve it on the same port, about a second after the statement. If a server cannot listen on the port, its log says so.

| Limit | What happens there |
|---|---|
| `MAX_CONNECTIONS` | a new connection gets error 1040. Servers tell each other the numbers every 5 seconds, so for that long there can be more |
| `MAX_STORAGE`, bytes of one copy, or `'50G'` | statements that add data get error 1114. FoundationDB estimates the size, FunDB asks every 30 seconds |
| `REQUEST_UNITS`, per second over all servers | statements wait, see below |

A limit of 0 is none. Changes apply within about a second.

**Request units** measure work: one is 8 read requests, 64 KiB read, 3,000 rows read, 1 transaction that writes, or 1 KiB written. A tenant earns
`REQUEST_UNITS` per second and saves what it does not use, much like the CPU credits of Amazon's T2 machines:

| Option | Default | Meaning |
|---|---|---|
| `REQUEST_UNITS` | 0: no limit | earned per second. A tenant without savings gets this, evenly: its statements start in steps of 10 ms |
| `BURST_SECONDS` | 900 | it can save up what it earns in this time. A new tenant starts with all of it |
| `BURST_REQUEST_UNITS` | 4 times `REQUEST_UNITS` | the most it can use per second while it has savings. This protects the others |

```sql
ALTER TENANT shop REQUEST_UNITS 1000 BURST_REQUEST_UNITS 5000 BURST_SECONDS 600;
SELECT tenant_name, request_units, saved_request_units FROM information_schema.fundb_tenants;
```

A burst at the default maximum lasts 5 minutes from full savings, which then take 15 minutes without load to fill again. A statement that needs more than there is
runs to its end, and the next ones wait until that is earned. A tenant whose savings are always near 0 needs more units.

**Accounting.** `information_schema.FUNDB_TENANT_USAGE` has a row per tenant and hour, and keeps those of dropped tenants:

```sql
SELECT tenant_name, SUM(request_units), SUM(bytes_written), MAX(storage_bytes)
FROM information_schema.fundb_tenant_usage WHERE hour >= '2026-12-01' GROUP BY tenant_id, tenant_name;
```

**Tenants see their own.** In a tenant, both tables have its rows only: what it used in each hour, its limits, savings, connections and storage. `SHOW GLOBAL STATUS LIKE
'Fundb_tenant%'` has the totals as numbers that tools can record: `Fundb_tenant_request_units`, `..._bytes_written`, `..._throttled_milliseconds` (how long statements had to wait for units),
`..._storage_bytes`, `..._saved_request_units` and the limits. The operator has the same for all tenants in [Prometheus](#prometheus).

Servers add to it every 5 seconds. When one is killed, up to 5 seconds of its counts are lost.

**A quota for one account**, so that a batch job cannot use all that its tenant may, is under [quotas for accounts](#quotas-for-accounts).

**Tenants with a single user** share the port and address of the operator's instance, so that there can be any number of them behind one address:

```sql
CREATE TENANT blog USER 'blog' IDENTIFIED BY '...' MAX_STORAGE '5G' REQUEST_UNITS 200;
ALTER TENANT blog USER 'blog' IDENTIFIED BY '...';   -- a new password, or another user
```

`mysql -h 10.0.0.5 -u blog -p` then leads to databases of its own: the name of the user decides about the tenant. It is therefore unique among such tenants and
the operator's accounts, which come first. The user has all rights on data and can change the password, but cannot create accounts, change global variables or set up
replication. All limits and the accounting are the same. A server loads such a tenant when its user connects, and forgets it a minute after the last connection.

The operator's accounts can log in at this port too. If it is open to the internet, bind them to your own network, as in `'admin'@'10.0.0.%'`.

**Recommendations**

* Give every tenant a limit of units from the start, and make it larger on request. Watch a week of usage to find the right one: `MAX(request_units) / 3600` is
  the average of the busiest hour. Savings cover short peaks.
* The sum of all limits, and even more of all bursts, may well exceed what the cluster can do, since tenants are rarely busy at the same time. Watch FoundationDB's
  [load](#monitoring) rather than the sum.
* Tenants in one process share its memory and processors. Give large or important tenants processes of their own with `-tenants shop`, on
  other machines or in other control groups; the rest can share. A tenant can move from one process to another at any time. A process that is
  to serve all others needs their names, because `all` includes the large one.
* It is best to have no data of your own in the operator's instance.

## Accounts

Accounts work as in MySQL and are shared by all FunDB servers of a cluster:

```sql
CREATE USER app@'10.0.%' IDENTIFIED BY '...';
GRANT SELECT, INSERT, UPDATE (note) ON shop.orders TO app@'10.0.%';
CREATE ROLE reports;  GRANT SELECT ON shop.* TO reports;  GRANT reports TO app@'10.0.%';
```

* Privileges on everything, databases (also with patterns), tables, columns and
  routines; dynamic privileges; roles with default roles; `SQL SECURITY DEFINER`
  and `INVOKER` for views, routines and triggers; `SHOW GRANTS`, the tables in
  `mysql` that list accounts, and the views of `information_schema`, which show each
  user only what they may see.
* Logins with `caching_sha2_password` (the default) or `mysql_native_password`, on
  connections with or without TLS. Password hashes from MySQL can be used as they are, with
  `CREATE USER ... IDENTIFIED WITH ... AS`.
* Locked accounts, expired passwords, `RETAIN CURRENT PASSWORD` and `REQUIRE SSL`.
* A `DEFINER` at `localhost` that has no account of its own is the user of that name at `%`. So the views and routines in dumps of MySQL, whose definer is
  often `root@localhost`, work with FunDB's first account `root@'%'`.
* A change counts from the next statement on every server, also for sessions that are
  open. `FLUSH PRIVILEGES` has nothing to do.

An account can have a quota, so that a batch job leaves something to others:
`ALTER USER batch REQUEST_UNITS 500 WITH MAX_USER_CONNECTIONS 20`, see
[quotas for accounts](#quotas-for-accounts).

Forgotten the password? Start a server with `-reset-password` and the new one in
`FUNDB_PASSWORD`.

Not supported: proxy users, `REQUIRE X509` and other checks of certificates, limits per
hour, locking after failed logins, password history, and accounts at host names other
than `localhost`, because FunDB does not look up names. `CREATE VIEW` needs `SELECT` on the
columns, where MySQL is content with any privilege on them. `ANALYZE TABLE` needs
`SELECT` and `INSERT` on the whole table.

## Quotas for accounts

An account can have a quota of [request units](#tenants) too, in a tenant as well as in an instance without tenants. So a batch job or a report leaves the rest to others:

```sql
CREATE USER batch IDENTIFIED BY '...' WITH MAX_USER_CONNECTIONS 20 REQUEST_UNITS 1000;
ALTER USER batch REQUEST_UNITS 500 BURST_REQUEST_UNITS 1000 BURST_SECONDS 60;
ALTER USER batch REQUEST_UNITS 0;           -- no quota
```

| Option | Default | Meaning |
|---|---|---|
| `REQUEST_UNITS` | 0: no quota | earned per second, for all sessions of the account on all servers together |
| `BURST_SECONDS` | 900 | what it does not use is saved for so long. A new quota starts with full savings, so choose a small number for a job that is to be slow from the beginning |
| `BURST_REQUEST_UNITS` | 4 times `REQUEST_UNITS` | the most per second while there are savings |
| `MAX_USER_CONNECTIONS` | 0: no limit | connections to all servers; one more gets error 1226. Servers tell each other the numbers every 5 seconds, so for that long there can be more |

A statement starts when both the account and its tenant have units left; until then it waits, without an error. Nothing is set aside for the other accounts: they get what the tenant has and the
account with the quota does not use. If several jobs together must not use more than some part, let them use one account.

* A statement runs to its end, although it may need more than there is. The next ones of the account then wait for longer. With [long transactions](#long-transactions) a large `SELECT` in
  autocommit slows down on its way instead.
* Statements inside of an open transaction do not wait, since it may hold locks. They count, and the next transaction waits for them. So let batch jobs commit often.
* What procedures, triggers and views do counts for the account that has logged in, not for their `DEFINER`.
* Setting limits needs the privilege `CREATE USER`. An account cannot change its own.
* It limits the work in FoundationDB. The processor time that a server needs to sort and to group is not part of it.
* Replication has no account, and so no quota.

`SHOW CREATE USER` has the quota in a comment, `/*F! REQUEST_UNITS 500 ... */`, which FunDB reads and MySQL ignores. `MAX_USER_CONNECTIONS` is the one of MySQL.
The other limits of MySQL, those per hour, are not there.

```sql
SELECT user, connections, max_request_units, saved_request_units FROM information_schema.fundb_accounts;
SELECT user, SUM(request_units), SUM(throttled_milliseconds) FROM information_schema.fundb_account_usage
WHERE hour >= UTC_TIMESTAMP() - INTERVAL 1 DAY GROUP BY user ORDER BY 2 DESC;      -- who uses how much
```

The usage is counted for all accounts, also without a quota, on all servers together, per hour for 90 days, and is up to 5 seconds late. Who has neither `CREATE USER` nor `PROCESS` sees only the own
account. [Prometheus](#prometheus) has the same as `fundb_account_...`.
* Tenants share the cluster's fate: its version, copies, backups and failures. Those who need other guarantees need another cluster.

**Backup of one tenant.** `mysqldump` through its port works as for any instance, see [logical dumps](#logical-dumps). FoundationDB's backup has all tenants.

## Snapshots and branches

A branch is a copy of an instance for development and tests: there at once, whatever the size, and with its own changes. It takes storage only for what is
different. A snapshot is the state that branches begin with.

```sql
-- in the operator's instance, served with -tenants all; needs the SUPER privilege
CREATE SNAPSHOT nightly;
CREATE BRANCH dev1 FROM SNAPSHOT nightly PORT 3401;
CREATE BRANCH dev2 FROM SNAPSHOT nightly USER 'dev2' IDENTIFIED BY '...' REQUEST_UNITS 500 EXPIRE 2 DAY;
CREATE BRANCH quick;                         -- from a snapshot of this moment, which goes with the branch
SHOW BRANCHES;
SHOW SNAPSHOTS;
RESET BRANCH dev1;                           -- back to its snapshot
RESET BRANCH dev1 TO SNAPSHOT nightly2;      -- or to another one, or TO NOW
PROMOTE BRANCH dev2;                         -- make it independent, see below
DROP BRANCH dev1;
DROP SNAPSHOT nightly;                       -- once it has no branches
```

A branch is a [tenant](#tenants): it is served on its port, or for its `USER` at the common port, about a second after the statement, and takes the same options.
If the statement names neither `ADMIN` nor `USER`, the accounts of the snapshot log in with the passwords they had then.
Everything works in a branch as in any instance, also `CREATE INDEX` and `ALTER TABLE`. What copies the table elsewhere, such as another column type,
copies it in the branch, which then stores all of it. `RESET BRANCH` keeps the port, the limits and accounts that were created or changed in the branch, and nothing else.

`OF TENANT shop` after the name makes a snapshot or branch of a tenant instead of the operator's instance.

**Limits.** Each branch and snapshot has them from the start:

| Option | Default | Meaning |
|---|---|---|
| `EXPIRE n {MINUTE \| HOUR \| DAY \| WEEK}` or `EXPIRE NEVER` | 7 days for branches, never for snapshots | dropped then. `RESET BRANCH` starts the time again. A snapshot waits until it has no branches |
| `MAX_HISTORY` | 10G | the most that is kept for a snapshot, see below. For `CREATE BRANCH` without a snapshot it is that of the branch's own |
| `MAX_STORAGE` | 10G | what the branch itself stores |
| `REQUEST_UNITS` | 1000 | per second, with bursts as for tenants |
| `MAX_CONNECTIONS` | 100 | |

```sql
ALTER BRANCH DEFAULT REQUEST_UNITS 500 MAX_STORAGE '5G' EXPIRE 3 DAY MAX_HISTORY '20G';   -- for new ones
SHOW BRANCH DEFAULT;
ALTER BRANCH dev1 EXPIRE 2 WEEK MAX_STORAGE '50G';
ALTER SNAPSHOT nightly MAX_HISTORY '50G';
```

**What it costs the original.** Reading costs nothing. A row that changes for the first time after the newest snapshot is stored once more with its old
value, and so are its index entries; further changes of it cost a look into this history. With 64 clients on one machine, sysbench's updates of
random rows ran at about 80% of their speed while there was a snapshot, its read-write mix at about 86%, and reads at full speed. Transactions that are about to commit at the very moment of
`CREATE SNAPSHOT` have to be repeated: single statements repeat themselves, others get error 1213. A transaction that writes nearly
10 MB can become too large by the old values and then fails with error 1197, unless [large transactions](#large-transactions) are on.

The history grows with the number of *different* rows that change, up to the size of the data. `DROP TABLE`, `TRUNCATE` and an `ALTER TABLE` that copies keep the old table
as long as a snapshot needs it, which counts too. `HISTORY_BYTES` in `SHOW SNAPSHOTS` tells how much there is for a snapshot; several snapshots share
what is from after the newest of them.

**The original comes first.** When the history of a snapshot exceeds its `MAX_HISTORY`, FunDB gives the snapshot up and frees the space. Its state is `LOST` then, and
its branches answer every statement with an error until `RESET BRANCH ... TO SNAPSHOT` or `TO NOW`; what was changed in them is gone. The log warns at 80%. FunDB looks every 10 seconds, so under heavy
load there can be some more than the limit.

**Reading in a branch** takes longer than in the original, because it looks in several places: its own changes, the history of each snapshot since its own, and the original.
In the same test, a branch reached 57% of the original's point selects and of its updates, and 63% of the read-write mix. Fewer and newer snapshots make it faster. There can be 64 snapshots from the oldest one on.

**The same hardware.** A branch reads from the machines of the original. `REQUEST_UNITS` limits what it takes there. A load test at full speed belongs on another cluster.

**Personal data.** A branch shows what the original has. `RUN` changes it before anybody can log in, also after each `RESET BRANCH`:

```sql
CREATE BRANCH dev3 FROM SNAPSHOT nightly PORT 3403
  RUN 'UPDATE shop.customers SET email = CONCAT(id, ''@example.com''), phone = NULL; TRUNCATE shop.sessions';
```

If one of the statements fails, there is no branch. Each statement is a transaction with the usual limits of 5 seconds and 10 MB, so divide large tables. The old values
remain in the snapshot, where no user of the branch gets at them.

**Making a branch independent.** `PROMOTE BRANCH dev2` turns a branch into a normal [tenant](#tenants) with all data of its own:

```sql
ALTER BRANCH dev2 MAX_STORAGE '200G';        -- it has to have room for everything
PROMOTE BRANCH dev2;                         -- returns at once
PROMOTE BRANCH dev2 MAX_SLOWDOWN 30;         -- faster, also while it is under way
SHOW BRANCHES;                               -- STATE is PROMOTING, COPIED_PERCENT tells how far it is
ALTER TENANT dev2 REQUEST_UNITS 0 MAX_CONNECTIONS 0;   -- afterwards: the limits of a branch are small
```

One of the servers copies what the branch has not changed itself, in the background. It finds out itself how fast it may do that: small transactions of its own
tell again and again how long things take with and without the copying, and it goes faster or slower so that others are slowed down by about `MAX_SLOWDOWN` percent, 10 unless you say otherwise. While there is hardly anybody else, it goes
much faster. It also slows down when FoundationDB says that a server is behind. `MAX_SLOWDOWN ANY` leaves only that limit. In a test with 64 clients on one machine, sysbench's read-write mix lost 7 to 9% with the default. If that server
stops, another one goes on within 20 seconds. The branch can be used all the time and its connections stay. At the end it disappears from `SHOW BRANCHES`, is listed by `SHOW TENANTS`, does not expire any more,
and can have snapshots and branches itself. Its snapshot stays until it is dropped, but one that was made for this branch alone goes by itself.

Until the end the branch needs its snapshot, whose history can go over `MAX_HISTORY` as always; raise that for large data with many changes. `RESET BRANCH` is refused in the meantime, and `DROP BRANCH`
ends it. The original stays what it is: applications move to the promoted one when they connect to its port.

**Events** of the original do not run in a branch, so that a copy sends no mail and deletes nothing: its `event_scheduler` is `OFF`, also after `RESET BRANCH` and `PROMOTE BRANCH`. `SET GLOBAL event_scheduler = ON` in the branch
turns them on.

A branch has no binary log and no replication. Snapshots are no backup: they live in the same cluster as the data.

## Monitoring

FunDB counts in the memory of each server, from its start. So counting costs next to nothing, and tools that watch several servers add up the numbers. Work that FunDB repeats after a conflict counts each time. Only
what tenants use is known for all servers together, because their limits are.

| Question | Where |
|---|---|
| What is going on right now? | `SHOW FULL PROCESSLIST`; `information_schema.FUNDB_LOCK_WAITS` |
| Which XA transactions are prepared? | `information_schema.FUNDB_PREPARED_TRANSACTIONS`, see [above](#forgotten-ones) |
| Which statements take the time? | `information_schema.FUNDB_STATEMENTS`, `performance_schema.events_statements_summary_by_digest`; the log of [slow statements](#slow-statements) |
| Which tables are busy, which indexes unused? | `performance_schema.table_io_waits_summary_by_table`, `table_io_waits_summary_by_index_usage` |
| How does it develop? | [Prometheus](#prometheus) and the [dashboard](#dashboard-for-grafana), or `SHOW GLOBAL STATUS` |
| How is FoundationDB? | the same [dashboard](#dashboard-for-grafana), [its metrics](#foundationdbs-metrics); `fdbcli --exec 'status'` |

The tables with statistics need the `PROCESS` privilege.

### Statements

FunDB counts statements that differ only in their literals together, up to 4,000 different ones per server. Later ones share a row without a text.

```sql
SELECT digest_text, executions, total_ms, avg_ms, p99_ms, rows_examined, rows_sent, conflicts, lock_wait_ms
FROM information_schema.fundb_statements ORDER BY total_ms DESC LIMIT 10;
```

Times are those until the result was there, without sending it. `ROWS_EXAMINED` counts rows and entries of indexes, `READ_REQUESTS` what was asked of
FoundationDB; many more examined than sent rows call for an index. `RETRIES` tells how often FunDB started over after a conflict, `CONFLICTS` how often the client got error 1213.
`THROTTLED_MS` is the time without request units of the tenant or the [account](#quotas-for-accounts). Percentiles come from a histogram and may be a fifth too high. `SAMPLE_TEXT` is one of the slowest, with its values but without passwords.

`performance_schema.events_statements_summary_by_digest` has the same with MySQL's names and units, for tools that know it. The columns about temporary
tables, sorting, kinds of scans, processor time and memory are 0, because FunDB does not measure them.
`TRUNCATE TABLE performance_schema.events_statements_summary_by_digest` starts anew; it needs the privileges `PROCESS` and `RELOAD`.

### Slow statements

`-slow-log 500ms`, or for a while

```sql
SET GLOBAL slow_query_log = ON;
SET GLOBAL long_query_time = 0.5;  -- for new sessions
```

writes a line with the text `slow statement` to FunDB's log: how long it took, user, schema, digest, rows, requests, waiting for locks and for request units, the error if there was one,
and the statement. It contains the values, so protect the log like the data.

### Plans

`EXPLAIN` shows how FunDB would run a statement, `EXPLAIN ANALYZE` runs it and shows what each step did.

```sql
EXPLAIN SELECT ...;                      -- a tree in mysql9.7, a table in the other modes: SET explain_format
EXPLAIN FORMAT=TRADITIONAL SELECT ...;   -- the table, with the columns of MySQL or MariaDB
EXPLAIN FORMAT=JSON SELECT ...;          -- for programs; INTO @v keeps it in a variable
EXPLAIN ANALYZE SELECT ...;              -- also with FORMAT=JSON
EXPLAIN FOR CONNECTION 42;               -- of what another connection to this server runs right now
```

```
-> Limit: 5 row(s)  (cost=3665 rows=5) (actual time=1.69..1.69 rows=5 loops=1)
    -> Sort: o.amount, limit input to 5 row(s) per chunk  (cost=3665 rows=5) (actual time=1.66..1.66 rows=40 loops=1)
        -> Inner hash join (o.cid = c.id)  (cost=3665 rows=193) (actual time=0.937..1.62 rows=193 loops=1)
            -> Filter: (o.amount > 100)  (cost=2293 rows=1934) (actual time=0.527..0.916 rows=1934 loops=1)
                -> Table scan on o  (cost=1993 rows=2000) (actual time=0.484..0.822 rows=2000 loops=1) (workers=8 pieces=8 requests=8 bytes=75061)
            -> Hash
                -> Filter: (c.city = 'city3')  (cost=521 rows=20) (actual time=0.237..0.237 rows=20 loops=1)
                    -> Table scan on c  (cost=521 rows=200) (actual time=0.237..0.237 rows=200 loops=1) (requests=1 bytes=6692)
Statement: time=7.56 requests=9 rows_read=2200 bytes_read=81753 memory=159970 attempts=1
```

* `cost` is the time in microseconds that the planner expects, `rows` the number of rows. MySQL's costs have another unit.
* `actual time` are milliseconds until the first and the last row, `rows` the average number of rows, both for one of the
  `loops`. Times contain the steps below. `EXPLAIN ANALYZE` adds up what several cores do at the same time so that the parts fit
  the time that passed.
* What only FunDB has follows in parentheses: requests to FoundationDB, bytes read, and the workers and pieces of a
  [parallel](architecture.md#parallel-execution) scan. The last line is about the whole statement, with planning: its
  memory at the highest point in bytes, and the attempts, which are more than one after conflicts. In JSON these are in objects named `fundb`.
* "Hash, instead of further lookups" tells that a join began to look rows up, and then read the whole table because there were many more than expected.
* `EXPLAIN ANALYZE` of `INSERT`, `UPDATE` and `DELETE` finds the rows, but changes nothing, as in MySQL. MariaDB's `ANALYZE
  UPDATE ...` does [make the changes](mariadb.md#in-queries).
* Look first for a step whose real rows are far from the expected ones, and for steps with many loops and requests.

Measuring costs time only while it is used: [how much](architecture.md#measuring-plans).

### Who holds the lock

```sql
SELECT waiting_id, waiting_statement, wait_ms, blocking_id, blocking_statement, blocking_idle_ms, table_name FROM information_schema.fundb_lock_waits;
```

A `blocking_idle_ms` without a `blocking_statement` is a client that has an open transaction and does nothing. `KILL` followed by the `blocking_id` ends it. With
`-peer-listen` each server lists the waits for locks that it keeps: `blocking_id` is `NULL` if the transaction belongs to another server, as is the table's name.

### Tables and indexes

```sql
SELECT object_schema, object_name, index_name FROM performance_schema.table_io_waits_summary_by_index_usage
WHERE count_read = 0 AND index_name <> 'PRIMARY';
```

lists indexes that no statement has read since the server started. Ask all servers before you drop one, and remember that unique indexes also protect the data. The columns with times are not there.

### Prometheus

With `-metrics-listen 10.0.0.5:9306` a server answers at `http://10.0.0.5:9306/metrics` for itself, and at `/metrics/foundationdb` for the FoundationDB cluster:

```yaml
scrape_configs:
  - job_name: fundb           # every server, because each counts what it does itself
    static_configs:
      - targets: ['10.0.0.5:9306', '10.0.0.6:9306']
  - job_name: foundationdb    # one server, because all tell the same
    metrics_path: /metrics/foundationdb
    static_configs:
      - targets: ['10.0.0.5:9306']
```

| About statements and clients | What it tells | When to worry |
|---|---|---|
| `fundb_statement_seconds{kind}` | histogram of the time of statements, by select, insert, update, delete, commit, other | the 99th percentile rises |
| `fundb_statement_time_seconds_total{kind,part}` | where this time went: `work` of this server; FoundationDB's `read` and `commit`; `version`, if a statement asks for the version of its transaction alone, otherwise that is part of `read`; `lock`, a row lock; `retry`, the pause before it begins again; `client`, which is slow to take the result; `turn`, others had the processor; `other`, such as `SLEEP()` | one part grows faster than the number of statements |
| `fundb_wait_seconds{for}` | histogram of single waits for a `version`, a `read`, a `commit`, a `lock` | the 99th percentile of reads or commits is above 10 to 20 ms: FoundationDB or the network is slow |
| `fundb_statements_total`, `fundb_commands_total{command}` | statements from clients; the same and those inside of others by command, as `Com_...` in `SHOW STATUS` | |
| `fundb_slow_statements_total` | took longer than `long_query_time` | [the log](#slow-statements) has them |
| `fundb_statement_errors_total{kind}` | failed statements | |
| `fundb_failures_total{reason}` | why: `conflict` (1213), `lock_timeout` (1205), `time_limit`, `killed`, `memory`, `too_large` for FoundationDB (1197), `refused` by a limit, `other`: wrong statements, duplicate keys and the like | `memory`, `too_large` and `refused` are not 0; conflicts are more than 1% of the statements |
| `fundb_retries_total{reason}` | what began again by itself: `conflict`, `deadlock`, `too_old` (5 seconds), `row_changed` while the statement waited for its lock, `definition_changed`, `other` | `too_old` is not 0: a statement needs an index or a smaller range |
| `fundb_rows_examined_total`, `fundb_rows_sent_total`, `fundb_rows_affected_total`, by `kind` | rows read, sent and changed | many more rows examined than sent: an index is missing |
| `fundb_read_requests_total`, `fundb_read_bytes_total`, `fundb_written_bytes_total`, by `kind` | work for FoundationDB; bytes written count with keys and indexes when a transaction commits | |
| `fundb_transaction_bytes` | histogram of what transactions have written, up to 8 MiB | some are above 4 MiB: 10 MB is the limit |
| `fundb_transaction_seconds` | histogram of how long those took that have written | some are above 2 seconds: 5 is the limit without [long transactions](#long-transactions) |
| `fundb_sessions{state}` | connected clients: `idle`, `idle_in_transaction`, `running`, `waiting_for_lock`, `sending` a result to a slow client | many wait for locks, or are idle in a transaction |
| `fundb_oldest_transaction_seconds`, `fundb_oldest_statement_seconds` | age of the oldest open transaction and running statement, 0 for none | minutes: a client has forgotten its transaction, whose locks stop others |
| `fundb_connections_total` | attempts to connect | thousands per second: the application needs a pool |
| `fundb_received_bytes_total`, `fundb_sent_bytes_total` | bytes from and to clients | |

| About the server | What it tells | When to worry |
|---|---|---|
| `fundb_info{version}`, `process_start_time_seconds` | version and start | servers have different versions, or restart |
| `process_cpu_seconds_total`, `process_resident_memory_bytes` | processor and memory of the process | |
| `fundb_workers`, `fundb_workers_busy_seconds_total` | threads that run statements, and how long they were busy | busy for more than 80% of the time: add servers |
| `fundb_memory_bytes{part}` | who has the memory of the process: `statements`, `plans` (texts and plans that are kept), `transactions` (what they note about rows), `read_results` of FoundationDB, `fdb_client` (changes that are not committed), and `other`: connections, libraries and what was freed but is kept for reuse. Together it is `process_resident_memory_bytes` | |
| `fundb_memory_limit_bytes` | what statements may use | the part `statements` is near it |
| `fundb_plan_cache_total{result}` | `hit`, a plan was there; `miss`, it had to be made | many misses: texts differ in more than values |
| `fundb_database_available`, `fundb_database_answer_seconds` | whether FoundationDB answers this server, and how fast | 0 |
| `fundb_column_compressions_total`, `fundb_column_compression_input_bytes_total`, `fundb_column_compression_output_bytes_total`, `fundb_column_decompressions_total`, `fundb_column_decompression_output_bytes_total` | [compressed columns](#compressed-columns): how many values, and their size before and after | the output is not much smaller than the input: do not compress |

| About parts of FunDB | Meaning |
|---|---|
| `fundb_tenant_...` | what each tenant and branch uses, saves and may use, on all servers together |
| `fundb_account_...` | what each account that has logged in to this server used here, how long it waited for units, its connections and its [quota](#quotas-for-accounts), by `tenant`, `user` and `host`. Add up the servers |
| `fundb_long_history_bytes`, `fundb_long_max_history_bytes`, `fundb_long_history_seconds`, `fundb_long_oldest_seconds` | [long transactions](#long-transactions), if they are on: size of the history, its limit, how far back it goes, age of the oldest transaction that needs it. By `tenant`, the same on all servers |
| `fundb_large_commits_total`, `fundb_large_failed_total`, `fundb_large_bytes_total` | [large transactions](#large-transactions) of this server |
| `fundb_large_moving`, `fundb_large_moving_bytes` | those whose changes are still being moved, by `tenant`, the same on all servers |
| `fundb_prepared_transactions`, `fundb_prepared_bytes`, `fundb_prepared_oldest_seconds` | [XA transactions](#xa-transactions) that are prepared: how many, what they will write, age of the oldest. By `tenant`, the same on all servers |
| `fundb_events_total`, `fundb_event_errors_total` | executions of [events](#events) on this server, and those that failed |
| `fundb_snapshot_history_bytes`, `fundb_snapshot_max_history_bytes`, `fundb_snapshot_lost` | [snapshots](#snapshots-and-branches), by `tenant` and `snapshot`, the same on all servers |
| `fundb_replica_...`, `fundb_binlog_...` | [replication](#metrics-of-replication) in both directions |

Metrics about instances have a label `tenant`, which is empty for the instance itself. Those that begin with `fundb_tenant_` are the same on every server, so take one of them, not the sum:

```
sum(rate(fundb_statements_total[1m]))                                                          # statements per second
histogram_quantile(0.99, sum by (le, kind) (rate(fundb_statement_seconds_bucket[5m])))         # 99th percentile
sum by (part) (rate(fundb_statement_time_seconds_total[5m]))                                   # where the time goes
max by (tenant) (rate(fundb_tenant_request_units_total[5m]))                                   # request units per second
max by (tenant) (fundb_tenant_storage_bytes) / max by (tenant) (fundb_tenant_max_storage_bytes) > 0.8
max by (tenant) (rate(fundb_tenant_throttled_seconds_total[5m])) > 0                           # tenants that need more units
topk(5, sum by (tenant, user, host) (rate(fundb_account_request_units_total[5m])))              # accounts that use most
```

### Metrics of replication

What a channel does is stored in FoundationDB, so **every server tells the same**, whichever of them replicates, and also if none does. Take `max without (instance)`, never a sum. Servers look at most every five seconds, so one can be some seconds behind another.

| FunDB as a replica: `tenant`, `channel` | Meaning |
|---|---|
| `fundb_replica_state{state}` | 1 for one of: `replicating`; `copying`, FunDB [copies the source](replication.md#copying-the-data) first; `connecting`, a server tries to reach the source; `unattended`, it should run, but no server has worked on it for 6 seconds; `stopped` by a user; `failed`, stopped by an error |
| `fundb_replica_receiving`, `fundb_replica_applying` | 1 if this half works, like the two threads of `SHOW REPLICA STATUS` |
| `fundb_replica_last_error_number{part}` | what keeps `receiving` or `applying` from working, 0 for nothing |
| `fundb_replica_lag_seconds` | how far FunDB is behind the source, 0 if it has everything. **Missing if that is not known:** while the source is copied, and when replication is stopped, unattended or without a connection. It grows during a long `ALTER TABLE` or a large transaction, not while the source has nothing to do. Different clocks of source and FunDB do not matter |
| `fundb_replica_current_until_timestamp_seconds` | FunDB has everything that the source committed before this time. It moves on while FunDB is connected, also if the source is idle, and stands still otherwise. So `time()` minus this is the age of the data in any state |
| `fundb_replica_transactions_total`, `fundb_replica_rows_total` | what was applied. They are stored with the changes, so they are exact and go on when another server takes over; `RESET REPLICA` sets them to 0 |
| `fundb_replica_connections_total`, `fundb_replica_connection_errors_total` | connections to the source, and those that failed or broke |
| `fundb_replica_source_log_file_number`, `fundb_replica_source_log_position_bytes` | the position in the source's log |
| `fundb_replica_info{source,server}` | the source, and the server that replicates now |
| `fundb_replica_working` | 1 on the server that does the work, 0 on the others. This one is about the server itself |

If the network to the source goes silent without breaking the connection, FunDB notices after three heartbeats and 5 seconds, 20 seconds by default. Until then it counts as connected and up to date.

| FunDB as the source: `tenant` | Meaning |
|---|---|
| `fundb_binlog_replicas` | replicas and other readers of the log that are connected to **this** server. Add up the servers |
| `fundb_binlog_replica_lag_seconds{server_id,host}` | age of the oldest transaction that this server has not sent to the replica yet, 0 if it has sent all. What the replica has applied, only the replica knows, so watch it there, too |
| `fundb_binlog_replica_sent_bytes_total{server_id,host}` | bytes since it has connected |
| `fundb_binlog_size_bytes`, `fundb_binlog_oldest_timestamp_seconds`, `fundb_binlog_expire_seconds` | size of the log, one copy, estimated; from when on it has everything; how long it is kept. The same on all servers |
| `fundb_binlog_copying` | 1 while `fundb_binlog = COPY` still copies |

```
max without (instance) (fundb_replica_state{state="failed"}) == 1                              # stopped by an error
max without (instance) (fundb_replica_applying) == 0                                           # stopped by anything
max without (instance) (fundb_replica_lag_seconds) > 60
time() - max without (instance) (fundb_replica_current_until_timestamp_seconds) > 3600         # the data is old, for whatever reason
sum by (tenant) (fundb_binlog_replicas) < 2                                                    # one of two replicas is not connected
```

### Alarms

[`monitoring/alerts.yml`](../monitoring/alerts.yml) has rules for Prometheus to begin with, about servers, replication and FoundationDB. Name the file under `rule_files` in `prometheus.yml`, as [ours](../monitoring/prometheus.yml) does.

### FoundationDB's metrics

FoundationDB has no metrics for Prometheus. FunDB makes them from its status, the document that `fdbcli --exec 'status json'` shows, so there is nothing else to install. The whole cluster takes part in
making this document. That is little work, but the reason to ask one server only. Name two if the metrics should go on when a server is down, and use
`max` instead of `sum`. FunDB asks at most every five seconds.

| Metrics | Meaning |
|---|---|
| `foundationdb_database_available`, `foundationdb_coordinators`, `foundationdb_coordinators_reachable`, `foundationdb_messages`, `foundationdb_degraded_processes`, `foundationdb_generation` | does it work; the generation rises when the transaction system had to start anew |
| `foundationdb_data_healthy`, `foundationdb_data_state{state}`, `foundationdb_data_min_replicas`, `foundationdb_failures_tolerated{keeping}` | copies of the data |
| `foundationdb_data_bytes`, `foundationdb_disk_used_bytes`, `foundationdb_least_free_bytes{role}`, `foundationdb_moving_bytes{state}`, `foundationdb_shards` | size, space, moving data |
| `foundationdb_transactions_per_second{result}`, `foundationdb_operations_per_second{kind}`, `foundationdb_bytes_per_second{kind}` | work |
| `foundationdb_limited_by{reason}`, `foundationdb_transactions_limit_per_second`, `foundationdb_worst_queue_bytes{role}`, `foundationdb_worst_data_lag_seconds`, `foundationdb_worst_durability_lag_seconds` | whether it is overloaded |
| `foundationdb_probe_seconds{step}`, `foundationdb_start_seconds`, `foundationdb_storage_read_seconds`, `foundationdb_commit_seconds` | how fast it answers: a test transaction; median and 99th percentile of each server over a minute |
| `foundationdb_process_...{process,class}` | processor, main thread, memory, disk of each process |
| `foundationdb_storage_...`, `foundationdb_log_...`, `foundationdb_role` | what the storage and log servers do |
| `foundationdb_backup_running`, `foundationdb_backup_restorable`, `foundationdb_backup_lag_seconds{tag}` | continuous backup |

Rates are gauges, measured by FoundationDB over some seconds, so they need no `rate()`. Alarms worth having:

```
foundationdb_database_available == 0 or absent(foundationdb_database_available)
foundationdb_data_healthy == 0                                       # for more than some minutes
foundationdb_failures_tolerated{keeping="data"} < 1                  # with more than one copy
foundationdb_limited_by{reason!="workload"} == 1                     # for more than a minute
foundationdb_process_disk_free_bytes / foundationdb_process_disk_size_bytes < 0.2
foundationdb_process_cpu_cores > 0.8                                 # for more than some minutes
foundationdb_backup_lag_seconds > 300
```

### Dashboard for Grafana

[`monitoring/grafana/dashboards/fundb.json`](../monitoring/grafana/dashboards/fundb.json) shows both levels on one page: FunDB's servers and tenants, and the FoundationDB cluster and its processes below.

![The top of the dashboard](images/dashboard.png)

![The rows of the FoundationDB cluster](images/dashboard-foundationdb.png)

* **In your Grafana:** Dashboards, New, Import, upload the file. It needs the two jobs [above](#prometheus) and nothing else.
* **To try it**, with a Prometheus and a Grafana in containers: write the addresses of your servers into [`monitoring/prometheus.yml`](../monitoring/prometheus.yml), and

```bash
cd monitoring && docker compose up -d      # http://127.0.0.1:3000
```

| Row | Answers |
|---|---|
| Overview | Is everything up? How much work, how fast, how many errors? Does FoundationDB have all copies, and is it at a limit? |
| FunDB | Which kind of statement is slow? Is the load spread over the servers? Conflicts, waits for locks, rows read in vain, processor and memory |
| Tenants (closed at first) | Who uses how much, who is near a limit or slowed down |
| Accounts (closed at first) | Which accounts use most, and which are held back by a [quota](#quotas-for-accounts) |
| Replication (closed at first) | Does it run, how far is it behind, which server does the work, are the replicas of FunDB connected? |
| FoundationDB: the cluster | Transactions, time of each step, queues and lag, moving data, copies, backup |
| FoundationDB: the processes | Which process is full: processor, main thread, disk, memory; hot spots among storage servers |

Read it from the top. If statements are slow and FoundationDB's 99th percentiles are not, look at statements, locks and processors of FunDB. If both are, look for a full process
or queue below. The lists at the top choose servers and tenants; servers apply to FunDB's rows only. If one Prometheus watches several clusters, give the targets of each a label `cluster`, and choose it there.

### Status variables

`Com_select`, `Com_commit` and the like, `Questions`, `Slow_queries`, `Connections`, `Threads_connected`, `Threads_running`, `Bytes_sent`, `Innodb_rows_read`, `Innodb_row_lock_waits`,
`Innodb_row_lock_time`, `Uptime` and so on mean what they do in MySQL. FunDB's own are `Fundb_conflicts` (statements that failed with error 1213), `Fundb_lock_timeouts`
(error 1205), `Fundb_retries` (statements that ran again by themselves after a conflict), `Fundb_read_requests`, `Fundb_bytes_read` and `Fundb_throttled_milliseconds`.
With [long transactions](#long-transactions) there are also `Fundb_long_history_bytes`, `Fundb_long_history_seconds` and `Fundb_long_oldest_seconds`, for all servers together.
`Fundb_large_commits`, `Fundb_large_failed` and `Fundb_large_bytes` count [large transactions](#large-transactions) of the server; `Fundb_large_moving` and `Fundb_large_moving_bytes` tell what is still being moved, by all servers. `Fundb_events` and `Fundb_event_errors` count executions of [events](#events) on the server.
`Fundb_prepared_transactions`, `Fundb_prepared_bytes` and `Fundb_prepared_oldest_seconds` are about [XA transactions](#xa-transactions) that are prepared on any server.

### What to watch

| What | Where | Alarm |
|---|---|---|
| Is the database available? | [`foundationdb_database_available`](#foundationdbs-metrics); `fdbcli --exec 'status minimal'`; `client.database_status.available` in `status json` | not available |
| Copies | "Replication health", "Fault Tolerance" in `status` | not healthy; 0 machines |
| Free disk | "Operating space" in `status` | below 20% |
| Load | CPU per process in `status details`; `cluster.qos` | above 80%; a `performance_limited_by` other than `workload` |
| Conflicts | "Conflict rate" in `status` | rises compared with commits |
| Backup | `fdbbackup status` | not running, or "restorable" is too old |
| FunDB | port 3306 with the health check above; [Prometheus](#prometheus) | `up` is 0; `fundb_database_available` is 0; the 99th percentile rises |
| Errors | FunDB's log: `panic`; FoundationDB's: `Severity="40"` | any |
| Replication from others | [`fundb_replica_state`, `fundb_replica_lag_seconds`](#metrics-of-replication); `SHOW REPLICA STATUS` on any server | any state but `replicating`; the lag grows |
| Replicas | `SHOW REPLICA STATUS` on them; `fundb_binlog_replicas`, `SHOW REPLICAS` here | as above. A replica must not be away for longer than `binlog_expire_logs_seconds` |
| Snapshots | `SHOW SNAPSHOTS`; `fundb_snapshot_history_bytes` | above 80% of `MAX_HISTORY`; state `LOST` |
| Long transactions | `fundb_long_history_bytes`; `fundb_long_oldest_seconds` | above 80% of `fundb_long_max_history_bytes`; older than your longest job takes |
| Large transactions | `fundb_large_moving` | stays above 0 for longer than some minutes |
| Events | `information_schema.FUNDB_EVENTS`; `fundb_event_errors_total` | `ERRORS` or `MISSED` grow |
| XA transactions | `fundb_prepared_oldest_seconds` | longer than your coordinator needs to start again |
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
| `a snapshot has used up 80 % of its MAX_HISTORY`, `gave up a snapshot` | see [snapshots](#snapshots-and-branches) |
| `event failed` | the line has the event, its definer and the error, see [events](#events) |
| `cannot look after events` | FoundationDB did not answer; FunDB tries again every second |
| `slow statement` | took longer than `long_query_time`, see [above](#slow-statements) |
| `panic while executing a statement` | a bug. The statement failed, the server goes on. Please report it with the stack |
| `temporary tables were not removed`, `locks on names were not released` | FoundationDB was not available when a session ended |
| `fundb stopped` | with the reason |

Row counts and sizes in `SHOW TABLE STATUS` and `information_schema.tables` are estimates by FoundationDB. They are cheap and
good for trends; small tables can show 0 bytes of index.

## Backup and restore

FoundationDB's own backup copies the whole cluster, consistently and while it is in use, and can restore any moment
since the first copy was complete (point in time recovery). FunDB needs nothing extra: rows, definitions and accounts are all in FoundationDB.

`backup_agent` processes do the work. `foundationdb.conf` above starts one on each machine. **All agents need the same
destination**: a network file system mounted in the same place everywhere, or
[S3-compatible storage](https://apple.github.io/foundationdb/backups.html#backup-urls) with a `blobstore://` address. We have tested that with SeaweedFS over HTTPS, one backup of 20,000 rows and its restore:
  `blobstore://KEY:SECRET@HOST:PORT/NAME?bucket=BUCKET&region=us-east-1&sc=1`. `sc=1` stands for HTTPS. If the certificate of the storage is from a CA of your own, name that in `FDB_TLS_CA_FILE`, for `backup_agent` as well.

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
[compatibility guide](compatibility.md#wordpress). Each table is read by queries of its own, which have 5 seconds, so large
tables fail; and the dump is consistent only if nobody writes. For a consistent backup use FoundationDB's.

With [long transactions](#long-transactions), dumps are consistent and can take longer: `mysqldump --single-transaction --set-gtid-purged=OFF --skip-add-locks`. In a test, that wrote 809 MB
in 10 seconds while TPC-C ran with 16 connections, and the database made from it passed all checks of TPC-C.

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
| Is the replica up to date? | `SHOW REPLICA STATUS` on it: both threads `Yes`, `Seconds_Behind_Source` small. All the time: [metrics](#metrics-of-replication) and [alarms](#alarms) |
| Which FunDB server replicates? | `Replicating_Server` in the same output, the same on all servers |
| Move that work elsewhere | stop that server with `SIGTERM`; another takes over within about a second |
| Restart or upgrade FunDB servers | one after the other; nothing to do for replication |
| How large is the log? | `fundb_binlog_size_bytes`, or add up `SHOW BINARY LOGS` |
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

| You have | Use |
|---|---|
| a MySQL, Percona Server or MariaDB server that FunDB can reach | [a replication channel that copies the data first](replication.md#copying-the-data). It reads the tables in parallel, does not lock them, and brings along what changes meanwhile. For large databases this is the way, also if you do not want to replicate afterwards |
| a file with values | [`LOAD DATA`](#load-data) |
| a dump of `mysqldump` | [the `mysql` client](#dumps) |
| a program | `INSERT` statements of many rows each, see [below](#from-programs) |

### Empty tables

**A table that is empty is filled with many transactions at the same time**, by `LOAD DATA`, by dumps of `mysqldump` and by the copy of a replication channel. FunDB finds by trying how many are useful.
The rows go to a place that nobody reads, together with the entries of all indexes, and appear when all of them are there. So creating indexes afterwards saves nothing. If the load fails, or the server stops, the table is
empty as before. FoundationDB's limits of 10 MB and 5 seconds do not matter then.

It does not happen, and the rows are stored in the ordinary way,

* if the table has rows, a `VECTOR` index, versions of its rows (`WITH SYSTEM VERSIONING`) or periods without overlaps,
* while [the binary log](replication.md#mysql-as-a-replica-of-fundb) is on, unless the session has `sql_log_bin = 0`,
* within `BEGIN ... COMMIT` or with `autocommit = 0`,
* for `LOAD DATA` with `REPLACE`, `PARTITION` or `COMMIT EVERY ... ROWS` or `SECONDS`, and into tables with triggers or with foreign keys that are checked,
* for `LOAD DATA` with `IGNORE`, which `LOCAL` implies, if one transaction is enough for the file, or with `COMMIT EVERY AUTO`. Of rows with the same key, `IGNORE` keeps the first, but with many transactions at once nobody knows which that is.
  So a large file with such rows is an error (1062), and `COMMIT EVERY AUTO` loads it as MySQL would.

`SET fundb_fast_load = OFF` turns it off for a session. `SHOW STATUS LIKE 'Fundb_fast_loads'` counts the tables that were filled this way.

### Dumps

```sh
mysqldump -h mysql --single-transaction --routines --events --databases shop > shop.sql
mysql -h fundb < shop.sql
```

The default options of `mysqldump` are the right ones: FunDB recognizes a table that is being loaded by `ALTER TABLE ... DISABLE KEYS` and by `unique_checks` and `foreign_key_checks`, which are off in a dump.
`mysql` sends one statement after another, so load large databases from several files, for example one per table, at the same time.

A statement of a dump that is too large for a transaction is stored in several ones if its table cannot be filled at once.

**MySQL Shell**: `util.loadDump()` works after `SET GLOBAL local_infile = ON` and `SET GLOBAL fundb_load_commit = 'AUTO'`; set them back afterwards. It loads the pieces of a table with `REPLACE` from several connections, which takes the ordinary way: 4 million rows took more than twice as long as with `mysql` and a dump of `mysqldump`.

### How fast

A real database with 109 tables, about a million rows and a dump of 208 MB, on one machine with 4 cores and 8 GB that also had the source and FoundationDB as `fundb-setup` configures it for small servers. All tables were equal to the source afterwards.

| | Seconds |
|---|---|
| copy with a replication channel, including reading the source | 28 |
| `LOAD DATA` of one file per table, four at the same time; making the files took 3.5 seconds more | 24 |
| a dump of `mysqldump` with its default options over one connection | 39 |
| for comparison: the same dump into Percona Server 9.7 with a buffer pool of 1,280 MB | 15 |

What limited FunDB there was how fast FoundationDB takes changes. More storage processes help for several tables, and for large ones after FoundationDB has [divided them](architecture.md#loading-empty-tables).
The server's log says for each table how long it took: `table loaded ... rows=4.2s indexes=2.1s`.

### From programs

* 100 to 1,000 rows per statement, below 1 MB, and several connections at once. This is where most of the speed comes from.
* Load in the order of the primary key only if you use one connection. With several, let each load another range of keys.
* `SET fundb_bulk_load = ON` lets a session run statements and transactions larger than 10 MB or longer than 5 seconds, such as those of a dump:
  FunDB then commits in parts. `ROLLBACK` undoes only the last part, so use it for loading, not for the application. `SET GLOBAL fundb_bulk_load = ON` does the same for
  programs that you cannot change; set it back afterwards.
* Create secondary indexes after loading large tables. `CREATE INDEX` works in small transactions, several at a time, and has no size limit.

### LOAD DATA

`LOAD DATA [LOCAL] INFILE` works as in MySQL, with all options for fields and lines, `REPLACE` and `IGNORE`, user variables and `SET`. **It is one transaction**: all lines are in the table or, after an
error, none. For an [empty table](#empty-tables) that holds for files of any size. Otherwise a file has to fit into FoundationDB's limits of 10 MB and 5 seconds, unless you lift them with [long](#long-transactions) and [large transactions](#large-transactions), or it fails with error 1197 or 1213 and changes nothing.

For larger files into other tables, say when to commit. That comes last in the statement:

```sql
LOAD DATA LOCAL INFILE 'orders.csv' INTO TABLE orders FIELDS TERMINATED BY ',' IGNORE 1 LINES COMMIT EVERY AUTO;
```

| | Commits |
|---|---|
| `COMMIT EVERY AUTO` | in parts whose size FunDB finds by trying what is fastest on this cluster |
| `COMMIT EVERY 10000 ROWS` | at the latest after so many lines |
| `COMMIT EVERY 2 SECONDS` | at the latest after about this time, also what a slow client has sent until then. Parts last 4 seconds at most, because of FoundationDB's limit |
| `COMMIT EVERY 10000 ROWS OR 2 SECONDS` | what comes first |

If a part turns out to be too large for a transaction, FunDB repeats it with half the lines.

After an error, the parts before stay in the table. The message tells how to go on: `...; the first 18000 lines are committed, IGNORE 18000 LINES goes on after them`. With `IGNORE` or `REPLACE` and a primary key you can as
well load the whole file again. If the connection is lost, nobody gets the message, so that is then the way.

For programs that write their own statements, `SET fundb_load_commit = 'AUTO'`, or `'10000 ROWS OR 2 SECONDS'`, is the same as the clause, and `OFF` is the default. It does not count within
`BEGIN ... COMMIT`, where a load is a part of the transaction, and where the clause is an error (1179). With `fundb_bulk_load = ON`, `AUTO` is the default.

* `LOCAL` sends a file of the client. Both sides have to allow it: `SET GLOBAL local_infile = ON` on the server (in `mariadb` mode it is on), and for example `mysql --local-infile=1`. As in MySQL, `LOCAL` implies
  `IGNORE`: what does not fit is adjusted, duplicates are left out, and there are warnings.
* Without `LOCAL`, the file is on the machine of the server that you are connected to, in the directory of `-load-directory`, which `@@secure_file_priv` shows. That needs the privilege `FILE`. Tenants cannot use it.
* Files are in `utf8mb4`; `CHARACTER SET` can be `latin1`, `ascii` or `binary` too. Fields of fixed widths are not supported.
* On one machine with 16 cores and one FoundationDB process, `COMMIT EVERY AUTO` loaded 65,000 short rows per second over one connection.

## Exporting data

`SELECT ... INTO OUTFILE` writes the result of a query to a file on the server, as in MySQL, or to storage with the protocol of S3. It can be compressed text or CSV, a Parquet file or a DuckDB database:

```sql
SELECT * FROM orders INTO OUTFILE 'orders.tsv';                                    -- the format of MySQL
SELECT * FROM orders INTO OUTFILE 'orders.csv.gz' FORMAT CSV HEADER COMPRESSION GZIP;
SELECT * FROM orders WHERE year = 2026 INTO OUTFILE S3 's3://lake/orders/2026.parquet' FORMAT PARQUET;
SELECT country, SUM(total) AS total FROM orders GROUP BY country INTO OUTFILE S3 's3://lake/report.duckdb' FORMAT DUCKDB;
```

The clause comes at the end of the statement, or before `FROM`. After the name follow, in any order:

| | |
|---|---|
| `FORMAT TEXT` | the default, which [`LOAD DATA`](#load-data) with the same `FIELDS` and `LINES` reads. Both clauses, `CHARACTER SET` and the rules for quotes and `\N` are those of MySQL |
| `FORMAT CSV` | what spreadsheets and other programs expect: commas, quotes where they are needed and doubled inside, nothing at all for `NULL` and `""` for an empty text. `FIELDS TERMINATED BY ';'` and `LINES TERMINATED BY '\r\n'` can change the separators |
| `FORMAT PARQUET` | columns with [types](#types-of-parquet-and-duckdb), compressed with zstd |
| `FORMAT DUCKDB` | a database with one table. It has the name of the table in the query, or `result` if there is not exactly one. DuckDB 1.2 and later can open it. The server needs [DuckDB's library](#duckdb) |
| `HEADER` | after `TEXT` or `CSV`: the first line has the names of the columns |
| `COMPRESSION` | `NONE`, `GZIP` or `ZSTD`, for `PARQUET` also `SNAPPY`. `LEVEL n` after it chooses 1 to 9 for `GZIP` and 1 to 22 for `ZSTD`. The name of the file does not matter: `'a.gz'` alone is not compressed |
| `MAX_FILE_SIZE 500M` | begins another file when one has reached about this size, in bytes or with `K`, `M`, `G`. The files are `orders.part_00000.csv.gz`, `orders.part_00001.csv.gz` and so on, also if there is only one. Not for `DUCKDB` |
| `MANIFEST ON` | S3 only: another file, `orders.csv.gz.manifest`, lists all files as Amazon Aurora does. It appears last |
| `OVERWRITE ON` | S3 only: replaces files that exist. Without it, they are an error (1086) |
| `ENCRYPTION SSE_S3` | S3 only: the storage encrypts the file with its own key; `SSE_KMS`, or `SSE_KMS 'key'`, with one of its key management |

`INTO DUMPFILE 'file'` writes a single row without any separators, such as an image in a `BLOB`.

**What an export sees and takes.** It is a read like any other: one consistent state, with the transaction's own changes. So the 5 seconds of FoundationDB are its limit, and
[long transactions](#long-transactions) lift that. A query without `ORDER BY`, `GROUP BY`, `DISTINCT`, `UNION` or window functions passes its rows on as it finds them, whatever the size of the result; the others collect them within [`-memory`](#memory) first, as always.
Several cores read and compress, while the rows stay in the order of the query.

**After an error or `KILL`, there are no files.** Those on S3 appear only when all of them are complete. In the directory of the server, a file is there from the beginning and is removed after an error. If the server
itself is killed, an unfinished file remains, or parts of an upload, which cost money but are not visible: let a rule of the bucket remove incomplete uploads after some days.

**Files on the server** go to the directory of `-load-directory`, which `@@secure_file_priv` shows, and into directories that exist in it. That needs the privilege `FILE`, and files are never replaced. Tenants cannot use it.

**Speed.** A table of 3 million rows (247 MB as text) on one machine with 16 cores, with one FoundationDB process that has its data in memory, and the S3 storage (RustFS), `-memory 4000000000`, 12/2026. Seconds that one statement took, and the size of the file:

| | To a file | To S3 | Size |
|---|---:|---:|---:|
| `TEXT` | 1.9 | 1.9 | 247 MB |
| `CSV`, `GZIP` | 1.8 | | 76 MB |
| `CSV`, `ZSTD` | 1.8 | | 75 MB |
| `PARQUET` | 2.2 | 1.9 | 69 MB |
| `DUCKDB` | 3.6 | | 75 MB |

The same rows took the `mysql --quick` client 3.3 seconds to fetch. A result of 2 GB with `-memory 1000000000` had the process use at most 1.3 GB.

### S3 storage

A place in S3, or in storage with the same protocol, has a name. Statements use that, so they contain no keys:

```sql
CREATE SERVER lake FOREIGN DATA WRAPPER s3 OPTIONS (REGION 'eu-west-1', DATABASE 'my-bucket/exports', USER 'AKIA...', PASSWORD '...');
CREATE SERVER garage FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'http://10.0.0.9:3900', DATABASE 'lake', REGION 'garage', USER '...', PASSWORD '...');
ALTER SERVER lake OPTIONS (USER '...', PASSWORD '...');
DROP SERVER garage;
SELECT * FROM mysql.servers;
```

`s3://lake/orders/2026.parquet` is then the object `exports/orders/2026.parquet` in `my-bucket`. The name can have the region too, as in Aurora: `s3-eu-west-1://lake/...`.

| Option | |
|---|---|
| `HOST`, `PORT` | address of the storage, with `https://` unless you write `http://`. Without it, that of Amazon in the region |
| `REGION` | `us-east-1` if it is not given |
| `DATABASE` | the bucket, and what all names in it begin with. Without it, the bucket has the name of the server |
| `USER`, `PASSWORD`, `SESSION_TOKEN` | access key, secret key, and the token of temporary ones. Without `USER`, the variables `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN` of the FunDB process count, but not for tenants |
| `PATH_STYLE` | `ON` has the bucket in the path, `OFF` in the name of the host. The default is `OFF` for Amazon and `ON` for others |

* `CREATE`, `ALTER` and `DROP SERVER` need `SUPER`, since the server connects to that address. To export there, accounts need `FILE` or, for S3 alone, `GRANT S3_EXPORT ON *.* TO ...`. Whoever has one of them can use all servers of the instance.
* Keys cannot be read back: `mysql.servers` shows `<secret>`, and so do the process list, the statement statistics and the log. Start all servers with `-secret-file`, or the secret key is in FoundationDB and its backups as it is.
* The account in the storage needs to write objects and to abort uploads (`s3:PutObject`, `s3:AbortMultipartUpload`), to delete the files of an export that fails after some have appeared (`s3:DeleteObject`), and to look whether a file
  exists (`s3:GetObject`, `s3:ListBucket`). Without the last, that is noticed only at the end.
* Tenants make servers of their own. They can only name hosts that match `-tenant-storage-hosts`, with https. Addresses of the local link, where clouds have the keys of a machine, are refused for everybody.
* Large files are sent in parts of 8 MB and more, several at once, each with a checksum that the storage verifies. A part that fails is sent again, up to 8 times with growing pauses. What still fails is error 63985, with the answer of the storage.
* We have tested it with [RustFS](https://github.com/rustfs/rustfs), [SeaweedFS](https://github.com/seaweedfs/seaweedfs) and [Garage](https://garagehq.deuxfleurs.fr) (12/2026), and the signatures with the example in Amazon's documentation, but not with Amazon S3 itself.

### Types of Parquet and DuckDB

| MySQL | Parquet | DuckDB |
|---|---|---|
| integers, `YEAR`, `BIT` | integers of the same size, with or without a sign | the same |
| `DECIMAL(p,s)` | `DECIMAL(p,s)` | the same; `VARCHAR` if there are more than 38 digits |
| `FLOAT`, `DOUBLE` | `FLOAT`, `DOUBLE` | the same |
| `DATE` | `DATE` | `DATE` |
| `DATETIME` | `TIMESTAMP` in microseconds, without a time zone | `TIMESTAMP` |
| `TIMESTAMP` | `TIMESTAMP` in microseconds, UTC | `TIMESTAMPTZ` |
| `TIME` | `TIME` in microseconds | `TIME` |
| texts, `ENUM`, `SET` | `STRING` | `VARCHAR` |
| `JSON` | `JSON` | `JSON` |
| binary strings, `BLOB`, `VECTOR` | `BYTE_ARRAY` | `BLOB` |
| `GEOMETRY`, `POINT` and the like | [GeoParquet](spatial.md#moving-data): WKB with the reference system in the description of the file | `BLOB` with WKB |

Columns can be `NULL` whatever the table says. A second column of the same name gets a number: `id`, `id_1`. `0000-00-00`, dates with a month or day of 0, negative times and those from 24 hours on do not exist there. They become `NULL`, and a warning
says how many there were. Programs differ in how many digits a `DECIMAL` can have: DuckDB reads those with more than 38 from Parquet as `DOUBLE`.

### DuckDB

Only DuckDB itself can write its files. FunDB does not contain it, but loads its library when it first needs it. Take `duckdb-shared-libs-linux-amd64.tar.gz` (`libduckdb-linux-amd64.zip` before version 2) or the one for your processor from
[DuckDB's releases](https://github.com/duckdb/duckdb/releases), and start `fundb` with `-duckdb-library /opt/duckdb/libduckdb.so`, or put the file into `/usr/local/lib`. We have tested 2.0.1.

The file is made in a directory for temporary files (`-spool-directory`) and copied to its place at the end, so there has to be room for it twice, or once with S3. All other formats go to their place directly.

## Covering indexes

A query that finds all its columns in an index does not read the rows. In FunDB every row that is looked up is a read over the network, so this is worth more than in MySQL. An index has its own columns and those of the primary key, as in InnoDB.
`INCLUDE` adds others, as in PostgreSQL and SQL Server:

```sql
CREATE TABLE orders (
  id       BIGINT PRIMARY KEY,
  customer VARCHAR(100),
  placed   DATETIME,
  total    DECIMAL(10,2),
  KEY customer (customer, placed) INCLUDE (total)
);
CREATE INDEX placed ON orders (placed) INCLUDE (customer, total);
SELECT placed, total FROM orders WHERE customer = 'Ann';  -- reads the index only
```

* **Included columns do not order the index** and do not count for `UNIQUE`. A condition on them is checked before rows are read. They can have any type except `TEXT`, `BLOB`, `JSON`, `VECTOR` and spatial ones, and together up to 65,535 bytes. Generated columns cannot be included.
* **They cost space and writes**: the values are stored once more, and changing one changes the index too.
* **Texts of the index itself need no `INCLUDE`.** They are stored in it unless they [follow from the key](architecture.md#covering-indexes). `INCLUDE NONE` after an index turns that off for one that is never read for its texts, and
  `fundb_index_texts = OFF` for all indexes that the session creates.
* `SHOW CREATE TABLE` has both in a comment `/*F! ... */`, so that MySQL and MariaDB can load the definition. Replicas get it in this form too.
* **Indexes from versions before 1/1/2027** hold no texts until they are built again: `ALTER TABLE ... FORCE` does that while the table is in use. Those on binary strings and `utf8mb4_0900_bin` need nothing.

## Large values

Long texts, JSON documents and binary values of long rows are stored [apart from the row](architecture.md#large-values), as in InnoDB. Queries that do not name such a column do not read it. That needs no settings. If you know better than the
rule of 8,000 bytes per row, say it for a column:

```sql
CREATE TABLE pages (
  id    BIGINT PRIMARY KEY,
  title VARCHAR(200),
  html  MEDIUMTEXT STORAGE EXTERNAL,  -- always apart, except values up to 100 bytes
  tags  JSON STORAGE INLINE           -- with the row, as long as that fits into 90 kB
);
ALTER TABLE pages MODIFY html MEDIUMTEXT;  -- as usual again; writes the table again while it is in use
```

* `EXTERNAL` is for values that are rarely read, in tables that are often scanned for other columns.
* `INLINE` is for values that nearly every query needs: it saves a read, about 0.25 ms for a single row.
* `SHOW CREATE TABLE` has the option in a comment `/*F! ... */`, so that MySQL and MariaDB can load the definition. `STORAGE DISK` and `STORAGE MEMORY` are accepted and mean nothing, as in InnoDB.

## Compressed columns

A column of long texts, JSON documents or binary data can be stored compressed. The syntax is that of Percona Server, and what FunDB adds is the method:

```sql
CREATE TABLE events (
  id   BIGINT PRIMARY KEY,
  doc  JSON COLUMN_FORMAT COMPRESSED,                 -- zlib, as in Percona Server
  page MEDIUMTEXT COLUMN_FORMAT COMPRESSED USING LZ4, -- or ZSTD, or ZLIB
  raw  BLOB
);
ALTER TABLE events MODIFY raw BLOB COLUMN_FORMAT COMPRESSED USING ZSTD;  -- while others read and write
ALTER TABLE events MODIFY raw BLOB;                                      -- no longer
```

MariaDB's `raw BLOB COMPRESSED`, also `COMPRESSED=zstd` or `COMPRESSED=lz4`, means the same in all modes. Queries do not change. Only what a query needs is decompressed.

`VARCHAR`, `VARBINARY`, all types of `TEXT` and `BLOB`, and `JSON` can be compressed, stored generated columns too. A compressed column cannot be in an index, as in Percona Server.
An index on an expression, such as `KEY ((LEFT(page, 20)))`, is possible.

### Dictionaries

Short values have little in them that repeats. A dictionary is a text of up to 32,506 bytes with what is typical for them, such as the names in JSON documents. Several columns and tables can use it:

```sql
CREATE COMPRESSION_DICTIONARY orders ('"customer": {"name": "", "email": "@example.com"}, "status": "delivered", "items": [{"sku": "SKU-');
ALTER TABLE events MODIFY doc JSON COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY orders USING LZ4;
SELECT * FROM information_schema.compression_dictionary;
SELECT * FROM information_schema.compression_dictionary_tables;   -- who uses it
DROP COMPRESSION_DICTIONARY orders;                               -- if nobody does, else error 7007
```

A few real values one after another make a good dictionary; what is most typical goes to the end. It can also come from a variable, as in `CREATE COMPRESSION_DICTIONARY orders (@d)`, and may then be one that
`zstd --train` has made, which only makes sense with `USING ZSTD`. `CREATE` needs the privilege `CREATE` on something, and `DROP` needs `DROP`. Dictionaries never change. To replace one, create another and `MODIFY` the columns.

### Which method

Measured with JSON documents, on one core. The size is that of the compressed value, compared with the original:

| | 500 bytes: size | read | write | 8 kB: size | read | write | 200 kB: size | read | write |
|---|---|---|---|---|---|---|---|---|---|
| `LZ4` | 55% | 0.2 µs | 1 µs | 36% | 3 µs | 11 µs | 31% | 58 µs | 0.3 ms |
| `ZSTD` | 43% | 3 µs | 10 µs | 20% | 12 µs | 39 µs | 18% | 0.2 ms | 1.1 ms |
| `ZLIB` | 41% | 6 µs | 12 µs | 21% | 23 µs | 57 µs | 19% | 0.6 ms | 1.5 ms |
| `LZ4` with a dictionary | 42% | 0.5 µs | 3 µs | 35% | 3 µs | 23 µs | 31% | 74 µs | 0.8 ms |
| `ZSTD` with a dictionary | 30% | 4 µs | 27 µs | 19% | 17 µs | 84 µs | 18% | 0.3 ms | 1.2 ms |
| `ZLIB` with a dictionary | 27% | 6 µs | 12 µs | 19% | 23 µs | 57 µs | 19% | 0.6 ms | 1.6 ms |

* `LZ4` for columns that are searched or read all the time.
* `ZSTD` for values of some kB and more: as small as with `ZLIB`, and read in half the time.
* `ZLIB` with a dictionary for short values that should be as small as possible, and if the table has to exist on Percona Server too.

For single rows it hardly matters: with 100,000 documents of 530 bytes, all methods answered 23,500 to 24,100 lookups and 8,800 to 9,300 updates per second, against 24,600 and 9,400 without compression.
Reading the texts of all rows took 82 ms (`LZ4` with a dictionary) to 185 ms (`ZSTD`), against 114 ms. Fewer bytes also mean less network traffic, fewer writes to disk, and more rows in FoundationDB's memory and in a transaction of 10 MB.

| Variable | Effect |
|---|---|
| `innodb_compressed_columns_zip_level` | global: level of `ZLIB`, 1 to 9, 6 by default. 0 stores new values as they are |
| `fundb_compressed_columns_zstd_level` | global: level of `ZSTD`, 1 to 22, 3 by default. From 10 on, writing takes milliseconds per value |
| `innodb_compressed_columns_threshold` | global: values up to this many bytes are stored as they are, 96 by default |
| `column_compression_zlib_level`, `column_compression_threshold` | the same in `mariadb` mode, per session |

They count for new values and can differ between servers. Values that would not get smaller stay as they are. `SHOW STATUS LIKE 'Fundb_column%'` and the [metrics](#prometheus) `fundb_column_...` tell how much a server compresses, and with what result.

In dumps the method is in a comment that only FunDB reads, `/*F! USING LZ4 */`, so MySQL and Percona Server can load them. The client `mysql` of MySQL 8.0 leaves comments out unless it gets `--comments`; columns are then compressed with `ZLIB`. `mysqldump`
of Percona Server has dictionaries only of InnoDB tables. This writes the statements for those of FunDB, to be loaded first:

```sql
SELECT CONCAT('SET @d = X''', HEX(dict_data), '''; CREATE COMPRESSION_DICTIONARY IF NOT EXISTS `', dict_name, '` (@d);') FROM information_schema.compression_dictionary;
```

## Events

Events are statements that run at a time or at intervals, with the syntax of MySQL 9.7 and `CREATE OR REPLACE EVENT` of MariaDB:

```sql
CREATE EVENT shop.purge ON SCHEDULE EVERY 1 HOUR STARTS '2027-01-01 00:10:00'
  DO DELETE FROM shop.sessions WHERE seen < NOW() - INTERVAL 7 DAY LIMIT 10000;
CREATE EVENT shop.close_year ON SCHEDULE AT '2028-01-01 00:00:00' ON COMPLETION PRESERVE DO CALL shop.close_year(2027);
ALTER EVENT shop.purge DISABLE;
SHOW EVENTS FROM shop;
SET GLOBAL event_scheduler = OFF;            -- for all servers, and it lasts
```

**All servers together execute each event once.** Whichever is first takes it, so there is nothing to configure and no server that matters more than others.
`-events=false` keeps a server out of it, for example one that is for reports; at least one has to take part.

* **When a server dies**, the others go on with the schedule at once. An execution that it had begun is looked at after 15 seconds: if none of its transactions was
  committed, another server runs it again from the beginning. If one was, it is not repeated, and is counted as an error, "The server that executed the event is gone".
  A server that is stopped with `SIGTERM` hands over what has committed nothing.
* **When nobody was there in time.** An event at intervals that is more than a minute late is skipped until its next time, and counted as missed, once however long nobody was there. One with `AT` runs as soon as a server is there.
* **When it takes longer than its interval**, the next execution starts nevertheless, on any server, as in MySQL. Only times that have passed before a server could take the event are left out. Use `GET_LOCK()` in the body if there must be only one:
  it holds for all servers.
* **Clocks.** An event is due by the clock of the server that takes it. Keep the clocks synchronized, as anywhere. If they differ, an event can be early by as much as the
  fastest clock is ahead, but never runs twice for the same time.
* **Time zones.** `HOUR`, `MINUTE` and `SECOND` are lengths of time. Intervals from `DAY` on keep the time of day in the event's zone, also when daylight saving time begins or ends.
* Each transaction of the body has the usual limits of 5 seconds and 10 MB. A single statement that fails by a conflict is repeated, as usual, but not a transaction that you begin yourself. For large tables, use a loop with
  `REPEAT ... UNTIL ROW_COUNT() = 0`.
* The event runs with the privileges of its `DEFINER`, who needs `EVENT` on the database at that time too. It counts for the definer's [quota](#quotas-for-accounts), and waits if that is used up,
  and for `MAX_USER_CONNECTIONS`.

**Did it work?** Results of queries go nowhere, as in MySQL. Errors go to the log of the server that ran the event (`event failed`) and are kept for all servers in a table of FunDB:

```sql
SELECT event_schema, event_name, last_execution, next_execution, running, executions, errors, missed, repeated, last_ms, last_error, last_error_at
FROM information_schema.fundb_events ORDER BY errors DESC;
```

It shows the events of databases for which you have the privilege `EVENT`. Times are in the session's time zone. An execution under way is in `SHOW PROCESSLIST` of its server with the name of the definer and the command `Connect`, and `KILL` ends it.

**In other places.** [Tenants](#tenants) have events of their own and a switch of their own; tenants with a single user are loaded when one is due. In [branches](#snapshots-and-branches) events are off until you turn them on.
Events that [replication](replication.md) brings are disabled. `mysqldump --events` writes them, and reads those of MySQL. `event_scheduler = DISABLED` does not exist; use `-events=false`.

**What it costs.** On a shared machine with 16 cores and one FoundationDB process, waiting for events took no more than 5 transactions and 15 read requests per minute, with no events as with 1,000 for later.
Events that insert a row every second, all due at the same moment, began this long after the full second:

| Events per second | Average | Latest | Processor time per second |
|---:|---:|---:|---:|
| 1 | 5 ms | 7 ms | 13 ms |
| 100 | 14 ms | 22 ms | 83 ms |
| 1,000 | 109 ms | 240 ms | 573 ms |
| 2,000 | 265 ms | 620 ms | 1.2 s |

About 2,500 executions per second were the most, with one server as with two, because all take them from the same queue. With more, some of the times are left out. Give events that are due at the same moment
different `STARTS` if they are to begin on time.

## Schema changes

| Change | Duration | Effect on others |
|---|---|---|
| `CREATE`, `DROP`, `TRUNCATE`, `RENAME TABLE` | milliseconds, whatever the size | writing transactions that use the table fail with 1213; single statements repeat themselves |
| Add, drop, rename or move a column | milliseconds | the same |
| `CREATE INDEX`, `ADD KEY`, `ADD FULLTEXT KEY`, `ADD VECTOR INDEX` | grows with the table; for `FULLTEXT` with the number of words | none; reading and writing go on |
| `DROP`, `TRUNCATE`, `EXCHANGE PARTITION ... WITHOUT VALIDATION`, `ADD PARTITION` for `RANGE` and `LIST` | milliseconds, whatever the size | as for `DROP TABLE` |
| `EXCHANGE PARTITION`, `CONVERT TABLE` | grows with the table that comes in, whose rows are read | reading and writing go on. At the end writers wait for some milliseconds |
| `REORGANIZE PARTITION`, `ADD` and `COALESCE PARTITION` for `HASH` and `KEY`, `REBUILD PARTITION`, `PARTITION BY`, `REMOVE PARTITIONING` | grows with the partitions concerned, for `HASH` and `KEY` with the table | the same |
| Change a type, the primary key or whatever else needs new rows | grows with the table | reading and writing go on. At the end writers wait for some milliseconds |

`FULLTEXT` indexes from versions of FunDB that could not search are not built. `MATCH` then fails with error 1191, and `ALTER TABLE t FORCE` builds them.

While `ALTER TABLE` converts rows, the table needs its space twice. `ALGORITHM` and `LOCK` are accepted and change nothing: FunDB always takes
the way that blocks least. Each change of a definition, so the beginning and the end of a long one too, aborts open
transactions that have written and used the table, with error 1213. Those that are repeated succeed.

`KILL QUERY` ends a long change and leaves the table as it was. If the server stops, the client gets an error, and another server cleans up after 15 to 20 seconds:
it completes an index, and gives up an `ALTER TABLE` that converts rows. So look at `SHOW CREATE TABLE` before you repeat a statement. If no server
runs, that happens as soon as one does.

Large `UPDATE` and `DELETE` need portions, because each statement is one transaction:

```sql
DELETE FROM events WHERE id BETWEEN 1 AND 10000;   -- then the next range
```

## Partitions

Partitions are there as in MySQL 9.7 with InnoDB: `RANGE`, `LIST`, both with `COLUMNS`, `HASH`, `KEY`, both also `LINEAR`, and subpartitions; the statements that
manage them; `FROM t PARTITION (p0, p1)` in all statements that allow it, `LOAD DATA` too; the column `partitions` of `EXPLAIN`;
`information_schema.PARTITIONS`, whose `TABLE_ROWS` is exact. Dumps with partitions can be loaded as they are.

```sql
CREATE TABLE events (
  id BIGINT AUTO_INCREMENT, at DATETIME NOT NULL, what VARCHAR(100),
  PRIMARY KEY (id, at), KEY (what)
) PARTITION BY RANGE COLUMNS (at) (
  PARTITION p2026_01 VALUES LESS THAN ('2026-02-01'),
  PARTITION p2026_02 VALUES LESS THAN ('2026-03-01'),
  PARTITION pmax VALUES LESS THAN (MAXVALUE));

ALTER TABLE events REORGANIZE PARTITION pmax INTO (
  PARTITION p2026_03 VALUES LESS THAN ('2026-04-01'), PARTITION pmax VALUES LESS THAN (MAXVALUE));
ALTER TABLE events DROP PARTITION p2026_01;                      -- milliseconds
ALTER TABLE events EXCHANGE PARTITION p2026_02 WITH TABLE old;   -- the rows change places
```

**You do not need partitions for size.** FoundationDB splits every table by itself and spreads it over its servers. Partitions are good for two things:

* Dropping or emptying old data at once. `DROP PARTITION` clears a few ranges of keys, while `DELETE` reads and removes every row and has the
  [limits of a transaction](architecture.md#limits-and-where-they-come-from).
* Reading a part. A query over a month reads only the partitions of that month, without an index on the date.

They cost something where a query does not say which partitions it needs: a lookup in a secondary index then reads one range in each of them.
Partitions are read at the same time, so that this takes more work rather than more time, but with hundreds of partitions both grow. [Measurements](../bench/README.md#partitions).

What to know:

* Every unique key must have all columns of the partitioning function, foreign keys and `FULLTEXT` indexes are refused, temporary tables cannot have partitions: all as in MySQL.
  `VECTOR` indexes are refused as well (error 1235).
* `KEY` puts rows into the same partitions as MySQL for all types and for the collations that FunDB sorts exactly as MySQL (`utf8mb4_0900_ai_ci`, `utf8mb4_0900_as_cs`, `utf8mb4_0900_bin`, `utf8mb4_bin`, `binary`).
  Text columns that FunDB stores with [another collation](compatibility.md#what-differs-in-all-modes) than the original, such as `latin1` or `utf8mb4_general_ci`, can be in other partitions. That matters only for statements that name a partition of such
  a table, also when they arrive by replication: `TRUNCATE PARTITION` or `DROP PARTITION` can then remove other rows than on the source. Dumps are not affected. In `mariadb` mode the same holds for dates and times, and for characters that are newer than Unicode 9.
* `DATA DIRECTORY`, `INDEX DIRECTORY`, `TABLESPACE`, `MAX_ROWS` and `ROW_FORMAT` of a partition are accepted without effect.
* `REORGANIZE PARTITION` without names and `OPTIMIZE`, `REPAIR` and `ANALYZE PARTITION` do little or nothing: there is nothing to tidy up. `CHECK PARTITION` looks for rows that are in a wrong partition, as after
  `EXCHANGE PARTITION ... WITHOUT VALIDATION`, and `REPAIR PARTITION` moves them, as in MySQL.
* `REORGANIZE PARTITION` of `LIST` partitions removes rows for whose value there is no partition any more. MySQL does so too.
* In the [binary log](replication.md#mysql-as-a-replica-of-fundb) are the statements for partitions, so MySQL replicas have the same ones. A table with a `DEFAULT` partition, which MySQL does not know, is logged without
  partitions, and `DROP`, `TRUNCATE`, `EXCHANGE` and `CONVERT PARTITION` are refused for it while the log is on.
* All FunDB servers must have a version that knows partitions before you create the first one: older ones take the table for an empty one without them.

## Upgrades

**Versions** are the year, the month, and the number of the release in that month: `27.1.5` is the fifth release of January 2027. `fundb -version` prints it, for a build from the source with its commit. A running server has it at the
end of `VERSION()`, in its log and in the metric `fundb_info`.

**FunDB.** Replace the program, or install the new packages, and restart one server after another. Applications see broken connections, as with any restart. Read
*Before you upgrade* in the [release notes](releases.md) of each version after yours first: as long as FunDB is experimental, older servers may not understand what newer ones store. Then all servers have to be replaced at once, or data has to be loaded again. Do not change
table definitions while old and new servers run together, and take the first [snapshot](#snapshots-and-branches) only when all servers know snapshots: an older one would not save old values.

Existing rows get a new format when they are written the next time; `ALTER TABLE ... FORCE` writes all rows and builds all indexes again.

**FoundationDB.** All servers of a cluster change their version together, and clients have to fit:

1. Make a backup.
2. Build FunDB with the new FoundationDB, which also gives a new `libfdb_c.so`.
3. Copy the new programs to all machines, without restarting. The packages restart the services when they are installed; on a cluster, `systemctl mask --runtime foundationdb fundb` prevents that until you `unmask` them.
4. Restart all FoundationDB processes at once: `fdbcli --exec 'kill; kill all'`. `fdbmonitor` starts the new version, which takes seconds.
5. Restart the FunDB servers with the new version.

FunDB is down between 4 and 5. FoundationDB's
[multi-version client](https://apple.github.io/foundationdb/api-general.html#multi-version-client) can avoid that; we have not tried it with FunDB.

## Security

* **Protect FoundationDB's ports.** It has no users: whoever reaches port 4500 and up can read and change everything, including
  accounts. Let only FunDB, the other FoundationDB processes and the tools connect, with a firewall or a private network.
* FoundationDB can encrypt its connections and check certificates in both directions, see its
  [documentation](https://apple.github.io/foundationdb/tls.html). The client library in FunDB takes the certificates from the variables `FDB_TLS_CERTIFICATE_FILE`,
  `FDB_TLS_KEY_FILE` and `FDB_TLS_CA_FILE`. We have tested it on one machine: TLS 1.3 between `fdbserver`, FunDB, `fdbcli` and `backup_agent`, and a certificate from another CA is refused.
  After such a refusal FoundationDB slows down further connections from the same address for some seconds, also those with the right certificate.
* Encrypt the connections of clients with `-tls-cert` and `-tls-key`, and demand it with `-require-secure-transport`, or for an account with `ALTER USER ... REQUIRE SSL`. If all clients are on the same machine, `-listen ''` with a [socket](#unix-socket) leaves nothing open to the network.
* Backups contain everything, including password hashes, and are not encrypted unless you give `fdbbackup` an `--encryption-key-file` (not tested).
* `caching_sha2_password` is safer than `mysql_native_password`. A server stores only hashes.
* FunDB does not lock accounts after failed logins, and limits only the connections of an account that [has a limit](#quotas-for-accounts). A firewall or proxy has to do that.
* `-debug-listen` has no password. Keep it on 127.0.0.1.
* [Exports](#exporting-data) let accounts with `FILE` write files into `-load-directory`, and those with `FILE` or `S3_EXPORT` send data to the storage that `CREATE SERVER` names. Only `SUPER` decides which that is.
* Forgotten password: start another server with `-listen 127.0.0.1:3399 -reset-password` and the new password in `FUNDB_PASSWORD`, then stop it. The others learn
  the change at once and need no restart.

## Troubleshooting

### Errors

| Error | Meaning | What to do |
|---|---|---|
| 1020, "Record has changed since last read" | with `innodb_snapshot_isolation`, another transaction changed a row since this one began to read | run the transaction again |
| 1213, "Deadlock found" | another transaction changed what this one relied on, or two waited for each other | run the transaction again. Frequent? See below |
| 1213, "exceeded FoundationDB's 5 second limit" | the transaction or query took too long | shorter transactions; an index; more cores; [long transactions](#long-transactions) |
| 1213, "needs older data than there is" | a [long transaction](#long-transactions) needed old values that are gone, or began before the setting was on | a larger `fundb_long_transactions_max_history`; begin again |
| 1412, "Table definition has changed" | another session altered a table that this transaction reads | run the transaction again |
| 1205 | a row lock was not free within `innodb_lock_wait_timeout`, or FoundationDB did not answer for 30 seconds | find who holds it, see below; look at `fdbcli --exec status` |
| 1105, "FoundationDB error code 1031" | FoundationDB did not answer for 30 seconds, for example while logging in | is the cluster up? `fdbcli --exec status` |
| 2061, "Authentication requires secure connection" | the client will not send a password without encryption | set up TLS, or give the client `--get-server-public-key` |
| 1180, "Lost contact during COMMIT" | the network or a process failed at the worst moment; the change may or may not be there | read and decide. Do not repeat blindly |
| 1613, 1614 at `XA PREPARE` | the same as 1213: a conflict, or it took too long. The branch has been rolled back | run the whole transaction again |
| 1397, "Unknown XID" | nothing is prepared under this XID: it has been finished, or never got that far | for a coordinator that finishes transactions, this counts as done |
| 1205 for `ALTER TABLE` and `DROP TABLE` | a prepared [XA transaction](#forgotten-ones) has changed the table | finish it |
| 6000, 6113 | an exception in a routine in [JavaScript](#finding-mistakes) that nobody caught | `SELECT JS_GET_LAST_ERROR_INFO()` in the same session shows the line |
| 1197, "exceeds FoundationDB's 10 MB limit" | too much written in one transaction | portions, [for loading](#loading-data) `COMMIT EVERY` and `fundb_bulk_load`, or [large transactions](#large-transactions) |
| 1197, "exceeds fundb_large_transactions_max_size" | a [large transaction](#large-transactions) is larger than allowed | portions, or a larger limit |
| 1197, "needs more than the ... bytes of memory" | the changes of one transaction need more [memory](#memory) than one may use | portions; more `-memory` or `-transaction-memory` |
| 1041 | the server has no [memory](#memory) for more connections at the moment | connect again later, or to another server; more `-memory` |
| 1290, "--secure-file-priv" | a file outside of the directory for them, or a tenant | a name relative to `@@secure_file_priv`; `-load-directory` |
| 63985, "S3 API returned error" | the storage refused an [export](#s3-storage) or did not answer | its answer is in the text |
| 3170 | the statement needs more [memory](#memory) than there is, or most of all when it got short | fewer rows, an index for the order; more `-memory` |
| 1235, "doesn't yet support" | FunDB lacks this | the text names it |
| 1205, "being copied to the binary log" | the table cannot be rewritten before `SET GLOBAL fundb_binlog = COPY` is done with it | wait until `@@fundb_binlog` is `ON` |
| 1105, "The snapshot of this branch is gone" | its history exceeded `MAX_HISTORY` | `RESET BRANCH ... TO NOW`, with a larger `MAX_HISTORY` for the next one |
| "Internal error; see the server log" | a bug | report it with the stack in the log |

### Symptoms

**Many errors 1213.** Do the transactions change the same rows? With `-peer-listen` on all servers they [wait for each other](#row-locks) instead of failing. Do they read
ranges `FOR UPDATE`? Anything new in such a range is a conflict. Do they last long? Every second adds conflicts.

**Statements wait for locks.** [`FUNDB_LOCK_WAITS`](#who-holds-the-lock) tells who holds them. Often it is an application that forgot to commit: a transaction keeps its row locks until it ends, even when it is older than 5
seconds. Without [long transactions](#long-transactions) it can then no longer succeed. `KILL id` releases them. It must run on the server that has the connection.
If nobody is listed, a prepared [XA transaction](#forgotten-ones) may hold the lock.

**A query is slow or takes more than 5 seconds.** [`FUNDB_STATEMENTS`](#statements) tells which ones are. [`EXPLAIN ANALYZE`](#plans) shows where its time goes. "Table scan" of a large table with a selective condition calls for an index. Is
the expected number of rows far from the real one? `ANALYZE TABLE` takes a new sample. No `workers` although the query is large? A stored function, `FOR UPDATE` or
a user variable prevents it. `FORCE INDEX` and other hints are accepted but have no effect, except `STRAIGHT_JOIN`, which fixes the order of joins. If it reads most of a very large table by design, keep a table with totals, or turn on [long transactions](#long-transactions).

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
