---
name: fundb-operations
description: Install, configure, monitor, back up, grow and upgrade FunDB and its FoundationDB cluster, and manage its tenants, branches for development, limits, quotas and accounts. Use it for tasks around fundb, fdbcli, fdbserver, fdbbackup, CREATE TENANT, request units, a user or batch job that takes too much, Prometheus metrics of FunDB, or planning a FunDB cluster.
license: Apache-2.0
---

# Running FunDB

FunDB is an early version and not for production. The full reference is the
[operations guide](https://github.com/Percona-Lab/FunDB/blob/main/docs/operations.md); with the MCP server, the tool `documentation` searches it. This is what matters most.

| Process | State | Notes |
|---|---|---|
| `fundb` | none | any number, all equal; port 3306. Start and stop them freely |
| `fdbserver` | all data | one per CPU core, port 4500 and up; has **no** passwords: only FunDB and its tools may reach it |
| `fdbmonitor`, `backup_agent` | none | start `fdbserver`; make backups |

## Never without the person's explicit consent

Each of these loses data or stops the service. Say what will happen, name the target, and wait for a yes:

* `fdbcli` with `configure new`, `clearrange`, `kill`, `writemode on`; deleting a data directory
* `DROP TENANT`, `DROP BRANCH`, `RESET BRANCH` (their data is gone after 20 seconds), `DROP SNAPSHOT`, `DROP DATABASE`, `TRUNCATE`
* stopping a FoundationDB machine that was not `exclude`d, or before `exclude` has returned
* `fdbbackup abort` or `expire`, `fdbrestore`, `fundb_binlog = OFF` (ends all replicas)
* `-reset-password`, changing accounts, opening a port to other networks

Do not repair an unavailable cluster with `configure new`. Start the processes that are missing.

## Install

A single machine: install the packages `fundb` and `fundb-foundationdb` (.deb or .rpm, from the releases or from `make fdb && packaging/build.sh`) and run `fundb-setup single`, or use the container image with `packaging/container/compose.yaml`. It needs 1 GB of memory and a processor with AVX. `fundb-setup show` prints a `foundationdb.conf` for the machine; with less than 8 GB never run FoundationDB with its defaults, or the system ends it under load. There is one copy of the data, so set up backups.

A cluster: the same packages, or `make fdb && make build`. Three machines with FoundationDB in mode `double` survive the loss of one. After `fdbmonitor` runs everywhere, **once**:

```bash
fdbcli --exec 'configure new double ssd-redwood-1'
```

```bash
fundb -listen 0.0.0.0:3306 -cluster-file /var/lib/fundb/fdb.cluster -tls-cert C -tls-key K \
      -fdb-client-threads 4 -fdb-client-library /usr/local/lib/libfdb_c.so \
      -peer-listen 10.0.0.5:3307 -metrics-listen 10.0.0.5:9306 -slow-log 1s
```

* The cluster file and its directory must be writable for FunDB, because coordinators change.
* `FUNDB_PASSWORD` sets the password of `root` at the very first start only.
* With several FunDB servers give **all** of them `-peer-listen`, so that transactions wait for each other's row locks instead of failing with 1213.
* `LimitNOFILE` above the number of connections. No other setting is needed for 100,000 of them.
* Health check: `SHOW DATABASES`, which reads from FoundationDB. `SELECT 1` does not.

## Tenants

Start `fundb` with `-tenants all`. In the operator's instance:

```sql
CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY '...' PORT 3310 MAX_CONNECTIONS 200 MAX_STORAGE '50G' REQUEST_UNITS 5000;
CREATE TENANT blog USER 'blog' IDENTIFIED BY '...' MAX_STORAGE '5G' REQUEST_UNITS 200;   -- shares port 3306, one user
ALTER TENANT shop REQUEST_UNITS 10000 BURST_SECONDS 900;
ALTER TENANT shop SUSPEND;   -- keeps the data; RESUME
SHOW TENANTS;
```

A request unit is 8 read requests, 64 KiB read, 3,000 rows read, one writing transaction or 1 KiB written. Unused units are saved for up to `BURST_SECONDS`. To choose a limit, watch a week without one:
`SELECT tenant_name, MAX(request_units) / 3600 FROM information_schema.fundb_tenant_usage GROUP BY tenant_id, tenant_name` is the average of the busiest hour.

## Quotas for accounts

So that one user, such as a batch job, cannot take all of an instance or tenant:

```sql
CREATE USER batch IDENTIFIED BY '...' WITH MAX_USER_CONNECTIONS 20 REQUEST_UNITS 500 BURST_SECONDS 60;
ALTER USER batch REQUEST_UNITS 0;   -- none
SELECT user, SUM(request_units), SUM(throttled_milliseconds) FROM information_schema.fundb_account_usage WHERE hour >= UTC_TIMESTAMP() - INTERVAL 1 DAY GROUP BY user;
```

It holds for all servers together. Statements without units wait, they do not fail. A new quota starts with savings for `BURST_SECONDS` (900). A single large statement still runs to its end, and open transactions
do not wait, so jobs should work in portions. To choose a number, look first at what the account uses without a quota.

## Limits that can be changed

| Limit | Setting |
|---|---|
| memory of the server | `-memory`, by default 60% of the machine or container; statements fail with 3170, 1041 or 1197 before the process needs more. `-transaction-memory` for one transaction. `SHOW GLOBAL STATUS LIKE 'Fundb_memory%'` |
| 5 seconds per transaction | `SET GLOBAL fundb_long_transactions = ON`: each write also stores the old value. `fundb_long_transactions_max_history` limits the space |
| 10 MB per transaction | `SET GLOBAL fundb_large_transactions = ON`, needs the former; memory of 3 to 4 times the changes |
| exports of tenants | `-tenant-storage-hosts` allows S3 storage, `-spool-directory` DuckDB files. `CREATE SERVER name FOREIGN DATA WRAPPER s3 OPTIONS (...)` needs `SUPER` and, for its keys, `-secret-file` |

Turn these on only when the work needs it, and say what it costs.

## Branches for development and tests

A branch is a tenant that begins as a copy of an instance, at once and without copying:

```sql
CREATE SNAPSHOT nightly;
CREATE BRANCH dev1 FROM SNAPSHOT nightly PORT 3401 RUN 'UPDATE shop.customers SET email = NULL';   -- RUN hides personal data before anybody can log in
CREATE BRANCH quick;              -- from this moment
SHOW BRANCHES; SHOW SNAPSHOTS;
RESET BRANCH dev1;                -- back to the snapshot; TO NOW or TO SNAPSHOT name for another state
```

Branches expire after 7 days unless `EXPIRE` says otherwise. Old values are kept for a snapshot up to `MAX_HISTORY` (10G). Beyond that the snapshot is given up with its branches, so that the original
is never held up: watch `HISTORY_BYTES` in `SHOW SNAPSHOTS`. `ALTER BRANCH DEFAULT` sets the limits of new ones. A branch uses the machines of the original: no load tests there.
`PROMOTE BRANCH dev1` makes a branch an independent tenant, in the background and while it is in use; raise its `MAX_STORAGE` to the size of the data first.

## Watch

Prometheus reads `http://HOST:9306/metrics` of every server, and `http://HOST:9306/metrics/foundationdb` of one server for the whole cluster. `monitoring/` in the repository has a
Grafana dashboard for both. Alarms worth having:

```
fundb_database_available == 0
histogram_quantile(0.99, sum by (le, kind) (rate(fundb_statement_seconds_bucket[5m])))   # against its usual value
sum(rate(fundb_failures_total{reason="conflict"}[5m])) / sum(rate(fundb_statements_total[5m])) > 0.01
max by (tenant) (fundb_tenant_storage_bytes) / max by (tenant) (fundb_tenant_max_storage_bytes) > 0.8
max by (tenant) (rate(fundb_tenant_throttled_seconds_total[5m])) > 0
increase(fundb_failures_total{reason=~"memory|too_large|refused"}[15m]) > 0
max without (instance) (fundb_replica_applying) == 0                                       # replication is stopped
max without (instance) (fundb_replica_lag_seconds) > 60                                    # missing while it is not known
time() - max without (instance) (fundb_replica_current_until_timestamp_seconds) > 3600     # old data, for whatever reason
foundationdb_database_available == 0
foundationdb_data_healthy == 0
foundationdb_limited_by{reason!="workload"} == 1
foundationdb_process_disk_free_bytes / foundationdb_process_disk_size_bytes < 0.2
foundationdb_process_cpu_cores > 0.8
foundationdb_backup_lag_seconds > 300
```

`monitoring/alerts.yml` has them as rules. `fundb_tenant_...` and `fundb_replica_...` are the same on all servers, so take `max`, never `sum`. `fundb_account_...` is what each server did, so take the `sum`.

## Back up

```bash
fdbbackup start    -C /etc/foundationdb/fdb.cluster -z -d file:///backup/fundb   # continuous; the same mounted directory on all machines
fdbbackup status   -C /etc/foundationdb/fdb.cluster                              # "restorable", and its time advances
```

It covers everything: rows, definitions, accounts, all tenants, and can go back to any moment. Restore into **another, empty** cluster, before FunDB is started there:
`fdbrestore start --dest-cluster-file NEW -r file:///backup/fundb/backup-... -w`. Test that regularly; only a restored backup is one.

## Grow, shrink, upgrade

* CPU of `fundb` is short: start another one and add it to the proxy.
* CPU of `storage` or `log`, or disk: install the same FoundationDB version on new machines with the current cluster file, start them together. Data moves by itself. Do it at 60 to 70% load, not at 100%.
* Remove machines: move coordinators away, `fdbcli --timeout 0 --exec 'exclude IP IP'` in one command, wait until it returns, then stop them.
* Before an upgrade of FunDB, get the version with `SELECT VERSION()` (the numbers after `FunDB-` are year, month and release in that month) and read *Before you upgrade* of **every** later release in
  https://github.com/Percona-Lab/FunDB/blob/main/docs/releases.md. Tell the user what has to be done and whether there is a way back, and get a backup first if there is none.
* Upgrade FunDB: replace the program, restart one server after another, unless the release notes say that all have to be replaced at once. FoundationDB: backup, copy the new programs everywhere, restart all processes at once, then FunDB.

After each change look at `fdbcli --exec status` and at the application's errors, and report both.
