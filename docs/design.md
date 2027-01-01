# FunDB design

What FunDB is made for, the decisions behind it, and what each of them costs. [Architecture](architecture.md) has the details of every part.

> Written with an AI assistant and only spot-checked by a person. It may contain mistakes; the code decides.

## Goals

1. **An application for MySQL runs unchanged.** What MySQL answers decides, including error numbers. What is not supported gives an error, not a wrong result.
2. **Growing needs no plan.** Nobody chooses shard keys or moves shards.
3. **Little to administer.** Users say how the database should behave, for example whether transactions wait for each other. They should not have to tune numbers.
4. **Correct first.** Every mode gives correct results; modes differ in who waits and who repeats.
5. **FoundationDB stays as it is**, so that its testing and its upgrades remain valid for FunDB.

## The idea

FoundationDB is an ordered map from keys to values, with transactions over all keys. It divides, copies and repairs data by itself. It has no SQL, no indexes, no users, and nothing that waits for a lock.
FunDB adds these in servers that keep no data.

<figure markdown>

![An application connects to a FunDB server. The server reads from the storage servers of FoundationDB, and gets versions and commits from its proxies.](assets/design.svg)

<figcaption>FunDB turns SQL into reads and writes of keys. All state is in FoundationDB, so any FunDB server can answer any client.</figcaption>
</figure>

## Decisions

| Decision | Why | Price |
|---|---|---|
| Use a store that exists instead of writing one | Copies, recovery and moving data are the hardest parts to get right, and FoundationDB has been tested for them for years | Its limits are ours: 5 seconds and 10 MB for a transaction |
| Keep SQL servers without data | One can be added, replaced or lost at any time, without failover | Every read crosses the network |
| Write a MySQL server of its own instead of a storage engine for MySQL | A statement can ask for many keys at the same time, run on all cores, and share definitions between servers | Every feature of MySQL had to be built again |
| Store rows and index entries as single keys | Changes of different rows do not conflict, and a point read is one request | More requests than blocks of many rows need |
| Add row locks above a store that has none | Applications for InnoDB expect to wait, not to fail | Messages between servers: 7 to 13% of the throughput at the highest load |
| Let FoundationDB check every commit, also with locks | A lost lock or a dead server cannot lead to a wrong result | Some transactions still end with error 1213 |
| Make long and large transactions optional | Most applications need neither | Writes cost more once they are on |
| Make a tenant a range of keys | Thousands cost little, and removing one is a single operation | Tenants share machines; [quotas](operations.md#tenants) keep them apart |

## Data

| In SQL | In FoundationDB |
|---|---|
| a row | one key: table and primary key. The value has the other columns. Large values have keys of their own |
| an index entry | one key: table, index, indexed columns, primary key. It can [include columns](operations.md#covering-indexes), so that the row need not be read |
| a full-text, vector or spatial index | more keys of the same kind, changed in the same transaction as the row |
| a definition, an account, a setting | one key. A version number tells all servers when to read definitions again |

Rows with neighbouring primary keys are neighbours, as in InnoDB, so ranges are fast. FoundationDB splits these ranges into shards, by size and by load. [All keys](architecture.md#keys)

## Life of a transaction

1. The server asks FoundationDB for a **read version**: all reads see the data as of that moment.
2. **Reads** go straight to the storage servers, as many as possible at once. A point select is one.
3. **Writes** stay in the FunDB server until the commit. Each changed row is locked first, so that others wait.
4. At **commit**, FoundationDB checks whether anything that the transaction relied on has changed since. If not, the changes go to the logs of several machines, and the client gets its answer.
5. If somebody changed a row while the transaction waited for it, FunDB moves the transaction to a newer version and runs the statement again. The application does not notice.

| You choose | With | Choices |
|---|---|---|
| what a transaction sees | the [isolation level](architecture.md#what-can-happen-at-each-level) | as in MySQL. `SERIALIZABLE` prevents every anomaly we test for |
| who waits for whom | the [lock mode](operations.md#row-locks) | wait for everybody, for those on the same server, or for nobody |

## Queries

The optimizer works with costs, as MySQL's does, but counts what matters here: **how often a query has to wait for the network**. It takes estimates from samples of the tables. If a join turns out to read far more
rows than expected, it changes its method while it runs. Queries over many rows use all cores. [More](architecture.md#the-optimizer)

Work has to fit into the memory that the server may use: results are streamed, and a statement that needs more fails with an error instead of ending the server. Sorting and grouping do not use files.

## When something fails

| What fails | What happens |
|---|---|
| a FunDB server | its connections break and their transactions are rolled back. Clients connect to another one. Nothing has to recover |
| a FoundationDB process | `fdbmonitor` starts it again, others take its work |
| a machine, with two copies | commits pause, 1.1 seconds in our test. Data is copied again from the other machine |
| more machines than the copies allow, or most coordinators | the cluster stops until they are back. It does not go on with data missing |
| the connection, during a commit | nobody can know whether it was done. The client gets error 1180 and has to look |

## Limits

| Limit | Comes from | What to do |
|---|---|---|
| 5 seconds for a transaction or a query | FoundationDB keeps old versions that long | [long transactions](operations.md#long-transactions) |
| 10 MB of changes in a transaction | FoundationDB | [large transactions](operations.md#large-transactions) |
| about 0.6 ms for a short statement on one machine | two processes and their messages | many clients at the same time, fewer statements |
| text is always `utf8mb4` | our choice | |
| a busy row is changed by one transaction after the other | every database has this | spread counters over rows |

## How we check it

* Every feature is compared with real servers, of MySQL and MariaDB. The [test suites of both](https://github.com/Percona-Lab/FunDB#the-test-suites-of-mysql-and-mariadb) run on FunDB too.
* Random transactions run on three servers while processes get killed, and a checker looks for results that no order of the transactions explains.
* TPC-C checks its books after each run, and analytical queries are compared with MySQL row by row.
* Benchmarks run before each release, and [what we learn from them](performance.md) is written down.

[How correctness is checked](architecture.md#how-correctness-is-checked)
