---
name: fundb-troubleshooting
description: Find out why FunDB, the MySQL-compatible database on FoundationDB, is slow, blocks or returns errors. Use it for slow queries, error 1213 (conflict, deadlock), 1205 (lock wait timeout), 1180, 1197, 3170, "5 second limit", waiting or throttled statements, high load, and "database unavailable" of a FunDB server.
license: Apache-2.0
---

# Troubleshooting FunDB

Measure before you change anything, and change one thing at a time. With the MCP server for FunDB: `health_check` first, then `activity`, `statement_statistics`, `explain`, and `accounts` or `tenants` for who uses how much.
Without it, use the SQL below through any MySQL client. The tables with statistics need the privilege `PROCESS`.

**The numbers are those of the one server you are connected to**, since it started. With several servers behind a proxy, ask each of them directly.

## 1. Is it now, or always?

```sql
SHOW FULL PROCESSLIST;                                                     -- "Waiting for row lock" in State
SELECT * FROM information_schema.FUNDB_LOCK_WAITS ORDER BY WAIT_MS DESC;   -- who blocks whom
SELECT * FROM information_schema.FUNDB_PREPARED_TRANSACTIONS;              -- XA transactions that hold locks until somebody finishes them
```

```sql
SELECT DIGEST_TEXT, EXECUTIONS, TOTAL_MS, AVG_MS, P99_MS, ROWS_EXAMINED, ROWS_SENT, ROWS_AFFECTED, READ_REQUESTS,
       LOCK_WAIT_MS, THROTTLED_MS, ERRORS, CONFLICTS, RETRIES, SAMPLE_TEXT
FROM information_schema.FUNDB_STATEMENTS ORDER BY TOTAL_MS DESC LIMIT 10;
```

Read the line of the worst statement:

| What stands out | Cause | Go to |
|---|---|---|
| `ROWS_EXAMINED` far above `ROWS_SENT + ROWS_AFFECTED` | no fitting index | 2 |
| `LOCK_WAIT_MS` is a large part of `TOTAL_MS` | another transaction holds the rows | 3 |
| `CONFLICTS`, `RETRIES` | transactions change or read the same | 4 |
| `THROTTLED_MS` | the tenant or the account has used up its request units | 5 |
| none of these, but everything is slow | the cluster or the machine | 6 |

## 2. A slow query

`EXPLAIN ANALYZE` it (the tool `explain` with `analyze`): it shows time, rows and requests of each step. "Table scan" on a large table with a condition calls for an index on the columns of the condition: first those compared with `=`, then the one with a range or `ORDER BY`. `CREATE INDEX` does not block writers.
Is `rows` far from the truth? `ANALYZE TABLE t` takes a new sample. Index hints have no effect; `STRAIGHT_JOIN` fixes the order of joins. A function around the column (`WHERE DATE(created) = ...`) prevents
an index: compare with a range instead.
A query that has to read most of a very large table does not fit into 5 seconds: keep totals in a table, or turn on [long transactions](https://github.com/Percona-Lab/FunDB/blob/main/docs/operations.md#long-transactions), for which every write pays.

## 3. Waiting for locks, error 1205

`BLOCKING_IDLE_MS` with an empty `BLOCKING_STATEMENT` is a client that began a transaction and forgot it. Before you `KILL` the `BLOCKING_ID`, tell the person whose connection it is and what will be rolled back.
The lasting repair is in the application: commit sooner, no waiting inside a transaction.

## 4. Error 1213

It is normal in small numbers: applications have to repeat the transaction. If more than about 1% fail:

* Several FunDB servers? `SELECT @@fundb_lock_mode` should be `PESSIMISTIC`, and **all** servers need `-peer-listen`. Otherwise transactions on different servers do not wait, but fail.
* One row that everyone changes (a counter, a balance): split it, or change it last.
* `SELECT ... FOR UPDATE` or `SERIALIZABLE` over ranges: any new row in the range is a conflict. Lock single rows.
* Long transactions: every second more adds conflicts.
* The text says "exceeded FoundationDB's 5 second limit": it is not a conflict. The transaction is too long; make it shorter or see 2.
* The text says "needs older data than there is": long transactions are on, but `fundb_long_transactions_max_history` is too small for this one, or it began before they were turned on. `SHOW GLOBAL STATUS LIKE 'Fundb_long%'` shows how much there is.
* A definition was changed at that time (`ALTER TABLE`, `CREATE INDEX`): once per transaction, then it is over.

## 5. A tenant or account that is slowed down

```sql
SELECT TENANT_NAME, REQUEST_UNITS, SAVED_REQUEST_UNITS, STORAGE_BYTES, MAX_STORAGE FROM information_schema.FUNDB_TENANTS;
SELECT * FROM information_schema.FUNDB_TENANT_USAGE ORDER BY HOUR DESC LIMIT 24;
```

Savings near 0 mean that statements wait until units are earned. First look for wasteful statements in the tenant (2). Only the operator can raise the limit: `ALTER TENANT name REQUEST_UNITS n`.
Error 1114 is the limit of storage, 1040 that of connections.

An account can have a quota of its own, and then waits although the tenant has units:

```sql
SELECT USER, MAX_REQUEST_UNITS, SAVED_REQUEST_UNITS, CONNECTIONS, MAX_USER_CONNECTIONS FROM information_schema.FUNDB_ACCOUNTS;
SELECT USER, SUM(REQUEST_UNITS), SUM(THROTTLED_MILLISECONDS) FROM information_schema.FUNDB_ACCOUNT_USAGE WHERE HOUR >= UTC_TIMESTAMP() - INTERVAL 1 DAY GROUP BY USER ORDER BY 2 DESC;
```

The second one also shows who uses up the units of a tenant. If that is a batch job, give it a quota: `ALTER USER batch REQUEST_UNITS n`, which needs `CREATE USER`. Error 1226 is the limit `MAX_USER_CONNECTIONS`.

## 6. Everything is slow or nothing answers

This needs a shell on a machine with the cluster file:

```bash
fdbcli --exec 'status'            # available? healthy? moving data? disk space?
fdbcli --exec 'status details'    # CPU of each process: a class above 80% is the bottleneck
top -H -p $(pgrep -x fundb)       # a thread at 100%: more -fdb-client-threads; all cores busy: another FunDB server
journalctl -u fundb -n 200        # "panic", "slow statement", "replication is interrupted"
```

* "Moving data" after a failure or a large load passes by itself.
* "Unavailable": start the processes that are missing. **Never run `configure new`, and do not delete data directories**: the data is still there.
* Error 1031 or 1205 without anybody holding a lock: FoundationDB did not answer for 30 seconds.

## Other errors

| Error | Do |
|---|---|
| 1180, "Lost contact during COMMIT" | the change may be there or not: read, then decide |
| 1197, 10 MB limit | portions by primary key; for loading `LOAD DATA ... COMMIT EVERY AUTO` or `SET fundb_bulk_load = ON`, though empty tables take files and dumps of any size as they are; `fundb_large_transactions = ON` if it has to be one transaction. The text says so if that is not possible here, for example for a temporary table |
| 1412, definition has changed | somebody altered the table during the transaction: repeat it |
| 3170, 1041 or 1197 with "memory" | the server is at its limit: fewer rows, an index that gives the order, smaller transactions, or a larger `-memory`. `SHOW GLOBAL STATUS LIKE 'Fundb_memory%'` |
| 1235, "doesn't yet support" | FunDB lacks it; look for another way in `docs/compatibility.md` |
| 2061, "requires secure connection" | TLS, or `--get-server-public-key` for the client |
| "Internal error; see the server log" | a bug: report the stack from the log at https://github.com/Percona-Lab/FunDB/issues, without data or passwords |

## To see more

`SET GLOBAL slow_query_log = ON; SET GLOBAL long_query_time = 0.5;` logs slow statements of new sessions **with their values**. Turn it off afterwards.
`TRUNCATE TABLE performance_schema.events_statements_summary_by_digest` starts the statistics anew, to compare before and after a change.

When you report, say: what was measured, the cause, what you changed or suggest, and how it was after. Do not call something solved that you have not measured again.
