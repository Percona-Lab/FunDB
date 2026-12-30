---
name: fundb-operations
description: Install, configure, monitor, back up, grow and upgrade FunDB and its FoundationDB cluster, and manage its tenants, branches for development, limits and accounts. Use it for tasks around fundb, fdbcli, fdbserver, fdbbackup, CREATE TENANT, request units, Prometheus metrics of FunDB, or planning a FunDB cluster.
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

`make fdb && make build` builds everything from the repository. Three machines with FoundationDB in mode `double` survive the loss of one. After `fdbmonitor` runs everywhere, **once**:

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
sum(rate(fundb_conflicts_total[5m])) / sum(rate(fundb_statements_total[5m])) > 0.01
max by (tenant) (fundb_tenant_storage_bytes) / max by (tenant) (fundb_tenant_max_storage_bytes) > 0.8
max by (tenant) (rate(fundb_tenant_throttled_seconds_total[5m])) > 0
foundationdb_database_available == 0
foundationdb_data_healthy == 0
foundationdb_limited_by{reason!="workload"} == 1
foundationdb_process_disk_free_bytes / foundationdb_process_disk_size_bytes < 0.2
foundationdb_process_cpu_cores > 0.8
foundationdb_backup_lag_seconds > 300
```

`fundb_tenant_...` is the same on all servers, so take `max`, never `sum`.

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
* Upgrade FunDB: replace the program, restart one server after another. FoundationDB: backup, copy the new programs everywhere, restart all processes at once, then FunDB.

After each change look at `fdbcli --exec status` and at the application's errors, and report both.
