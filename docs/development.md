# FunDB developer guide

How to build FunDB, find your way in the code, change it and be sure that it still works. Read
[the architecture](architecture.md) first, at least its overview and the life of a statement.

> This text, like FunDB's code, was written with an AI assistant and only spot-checked by a
> person. It may contain mistakes; the code decides.

**Contents:**
[Build](#build) ·
[Daily work](#daily-work) ·
[Map of the code](#map-of-the-code) ·
[Rules](#rules-that-keep-it-correct) ·
[Recipes](#recipes) ·
[Tests](#tests) ·
[Debugging](#debugging) ·
[Performance work](#performance-work) ·
[Updating FoundationDB](#updating-foundationdb) ·
[Contributing](#contributing)

## Build

You need Linux on x86-64, Docker, a C compiler and the Go version named in `go.mod`.

```bash
git clone https://github.com/Percona-Lab/FunDB && cd FunDB
make fdb       # FoundationDB, once: fdbserver, fdbcli and libfdb_c in build/fdb/dist
make build     # bin/fundb
```

`make fdb` runs `scripts/build-foundationdb.sh`. It fetches the submodule, refuses to work on changed
sources and builds in FoundationDB's official build image, with the source mounted read-only. It needs about 2 GB of memory per
job; `JOBS=8 make fdb` limits them. You need it again only when the submodule moves.

FunDB links to `libfdb_c` through cgo. The Makefile sets what that takes; to call `go` yourself, set it in your shell:

```bash
export CGO_CFLAGS="-I$PWD/build/fdb/dist/include"
export CGO_LDFLAGS="-L$PWD/build/fdb/dist/lib -lfdb_c -Wl,-rpath,$PWD/build/fdb/dist/lib"
```

| Target | Does |
|---|---|
| `make build` | builds the server |
| `make unit` | tests that need no cluster |
| `make test` | unit and integration tests with the race detector, on a cluster it starts itself |
| `make vet`, `make fmt` | `go vet`, `gofmt` |

## Daily work

```bash
scripts/cluster.sh start /tmp/fundb-data            # FoundationDB, 9 processes from port 4500
bin/fundb -cluster-file /tmp/fundb-data/fdb.cluster
mysql -h127.0.0.1 -uroot                            # in another terminal
scripts/cluster.sh stop /tmp/fundb-data             # the data stays; start uses it again
```

`cluster.sh start DIR [storage] [stateless] [logs]` sets the number of processes. For a smaller machine use
`start DIR 1 1 1`. To try something without leaving anything behind:

```bash
scripts/with-cluster.sh COMMAND...     # sets FDB_CLUSTER_FILE, deletes the cluster afterwards
FDB_TEST_PORT=14600 scripts/with-cluster.sh ...     # a second one at the same time
```

Several people or branches can share a cluster: `-keyspace NAME` separates their data. To start over, use another name, or
`DROP DATABASE`.

The quickest check while you change something is a single test:

```bash
scripts/with-cluster.sh go test -count=1 ./test -run 'TestScripts/dates' -v
```

A MySQL 9.7 server next to FunDB is worth having, since "what does MySQL do?" is the most
frequent question:

```bash
docker run -d --name my97 --network host -e MYSQL_ALLOW_EMPTY_PASSWORD=1 -e MYSQL_ROOT_HOST=% \
  mysql:9.7 --port=3307 --mysqlx=OFF
```

## Map of the code

```
cmd/fundb           flags, start and stop
cmd/fundb-setup     writes foundationdb.conf for a machine, sets up a single server
cmd/fundb-mcp       the MCP server as a program of its own, for an agent's machine
internal/server     connections, logins, metrics
internal/agents     the MCP server: tools for AI agents, which speak to FunDB as a MySQL client
internal/sql        everything about SQL
internal/store      everything about keys and transactions
internal/memory     what the process uses and may use of the memory
internal/sizing     divides a machine between FoundationDB and FunDB
internal/release    the version of FunDB
internal/fdb        FoundationDB's C library for Go
internal/export     files of exports: formats, compression, S3
internal/js         JavaScript: QuickJS in WebAssembly, knows nothing of SQL
test                integration tests; mtr, wordpress, regression below it
bench               sysbench, TPC-C, analytical queries, cluster comparison, results
scripts             FoundationDB: build it, start it
packaging           .deb, .rpm, .tar.gz, container image, and how they are published
monitoring          the Grafana dashboard, with a Prometheus and a Grafana to try it
skills              skills for AI agents that work with FunDB
third_party         the FoundationDB submodule, never changed
```

### `internal/sql`

| Topic | Files |
|---|---|
| Sessions | `session.go` (parse, plan, run, retry), `other.go` (all that is not DML), `variables.go`, `modes.go` (`sql_mode`), `prepare.go`, `limits.go` (KILL, timeouts), `memory.go` (what statements and transactions may need), `tablelocks.go`, `namelock.go` |
| Parsing | `rewrite.go` (text that TiDB's parser lacks), `spparse.go` (own parser), `spddl.go` (statements that use it) |
| Building a query | `from.go` (tables, joins), `block.go` (the plan of one SELECT), `views.go`, `cte.go`, `union.go`, `jsontable.go`, `window.go`, `dependency.go` (`ONLY_FULL_GROUP_BY`) |
| Optimizing | `optimize.go` (estimates, join order), `path.go` (key ranges from conditions), `semijoin.go` (`IN` and `EXISTS` as joins), `explain.go`, `measure.go` |
| Full-text search | `search.go` (`MATCH` as an expression and as a way to read a table) |
| Vector search | `vector.go` (the functions, `VECTOR INDEX`), `nearest.go` (`ORDER BY` a distance as a way to read a table) |
| Spatial data | `gis.go`, `gisfunc.go`, `gistext.go` (types, functions, texts), `gisindex.go` (`SPATIAL` indexes as a way to read a table); the arithmetic is in `internal/geo`, the reference systems in `internal/geo/srs` |
| Running a query | `run.go` (joins), `aggregate.go` (grouping, correlated subqueries at once), `parallel.go`, `result.go` |
| Expressions | `expr.go` (operators, compiling), `types.go` (types of results), `functions.go`, `textfunc.go`, `times.go`, `clock.go`, `json.go`, `jsonfunc.go`, `match.go` (`LIKE`, `REGEXP`), `aes.go`, `convert.go` (values to columns) |
| Compressed columns, storage of large values | `compression.go` (syntax, dictionaries, settings), `mariapacked.go` (those in the binary log of MariaDB) |
| Writing | `write.go` (plans for INSERT, UPDATE, DELETE), `changer.go` (rows with triggers and foreign keys), `computed.go` (defaults, generated columns, `CHECK`), `foreign.go` |
| `LOAD DATA` | `loadfile.go` (lines and fields), `load.go` (rows of an `INSERT` from them, when to commit) |
| Empty tables at once | `fastload.go` (which `LOAD DATA` and which statements of a dump); storing them is in `internal/store/load.go` and `sorted.go` |
| Replication | `replicacmd.go` (statements), `replicator.go`, `applier.go`, `copier.go` and `catchup.go` (copying the source) |
| Exports | `export.go` (`INTO OUTFILE`), `locations.go` (`CREATE SERVER`); formats, compression and S3 are in `internal/export`, which knows nothing of SQL |
| Definitions | `ddl.go`, `alter.go`, `design.go` (a table while it is being defined) |
| Partitions | `partition.go` (definitions, checks, how they are shown), `partitionalter.go` (statements), `partitionsyntax.go`, `prune.go` (which ones a query reads) |
| Stored programs | `spparse.go`, `sprun.go`, `spddl.go` |
| Events | `events.go` (statements, `SHOW`, when an event is due next), `scheduler.go` (executing them); the queue is in `internal/store/event.go` |
| JavaScript | `scripts.go` (contexts, conversion of values, SQL from scripts, errors), `scriptddl.go` (statements, libraries, the binary log) |
| Accounts | `accounts.go`, `grants.go`, `access.go` (checks) |
| Monitoring | `digest.go` (statements without their values), `statements.go` (statistics, slow log, lock waits, `performance_schema`) |
| Output | `show.go` (`SHOW`, `information_schema`), `errors.go`, `states.go` (SQLSTATE) |

### `internal/store`

| Topic | Files |
|---|---|
| Connection, transactions, loading the catalog | `store.go` |
| Keys and definitions | `schema.go`: `keyspace` builds every key |
| Encoding of rows and index entries | `row.go`, `apart.go` (large values), `holds.go` (texts and included columns in indexes), `value.go`, `decimal.go`, `datetime.go`, `time.go`, `collate.go` |
| Reading and writing rows | `dml.go`: `Scan`, `Batch` |
| Full-text search | `text.go` (words and index entries), `textquery.go` (the language of searches), `textsearch.go` (finding and ranking rows) |
| Vector search | `vectors.go` (index entries, dividing clusters), `vectorsearch.go` (finding rows, how far to look); the arithmetic is in `internal/vector` |
| Spatial data | `spatial.go` (index entries, squares, searches) |
| Row locks, moving to a newer version | `lock.go`; savepoints in `savepoint.go` |
| Partitions | `partition.go` (keys), `partitionhash.go` (`KEY`), `partitionprune.go`, `partitionmove.go` (`EXCHANGE`, `CONVERT`) |
| DDL | `ddl.go`, `view.go`, `routine.go`, `foreign.go`, `temporary.go`, `account.go` |
| For the optimizer | `statistics.go`, `parallel.go` (pieces of a table) |
| Ids and names | `autoinc.go`, `namelock.go` |
| FoundationDB's status | `status.go`; `internal/server/foundationdb.go` makes metrics of it |
| Long transactions | `long.go` (the setting, who needs which history, clearing it), `snapshot.go` (writes it), `lock.go` (moving an old transaction to a new version); reading the history is in `internal/fdb/past.go` |
| Large transactions | `large.go` (all steps, moving the changes), `reliance.go` (checking what a transaction relies on), `caretaker.go` (what dead servers left); reading what has not been moved is in `internal/fdb/over.go` |
| Tenants, snapshots, branches | `tenant.go`, `snapshot.go` (old values of what changes), `branch.go`, `promote.go` (a branch becomes independent), `governor.go` (how fast work in the background may go); reading through several layers of keys is in `internal/fdb/layers.go` |
| Places in S3 storage | `location.go` |
| Counting | `uses.go` (per table and index), `usage.go` (work of a tenant) |

### Names worth knowing

| Name | Is |
|---|---|
| `Session` | one connection |
| `statement` | a parsed statement with its cached plan |
| `planner` | turns the syntax tree into a plan |
| `scope` | which columns and tables a name can mean at one place of a statement |
| `block`, `source` | the plan of one SELECT, and one of its tables |
| `cond` | one condition, with the tables it needs and how keys can use it |
| `path` | an index or the primary key and the ranges to read of it |
| `estimator`, `access` | what the optimizer knows of a block, and one way to read a table |
| `expr`, `env` | a compiled expression, and the rows it is evaluated on |
| `execution` | one run of a statement |
| `running`, `piece` | one run of a block, and a part of it for one worker |
| `store.Txn`, `store.Batch` | a transaction, and the writes of one statement |
| `store.Catalog`, `store.Table` | immutable definitions |

## Rules that keep it correct

1. **FoundationDB's source is not changed.** What it cannot do is solved in FunDB.
2. **Catalogs and definitions are immutable.** DDL makes new ones. Never write to a `store.Table` you got from a
   catalog; other sessions use it.
3. **A statement can run more than once.** Conflicts, a changed catalog and row locks all start it again. Whatever it
   does outside its `Batch`, such as user variables and diagnostics, has to be undone or reset in `runDML`.
4. **Reads for writing must be known to FoundationDB.** FunDB reads by snapshot and registers with `relyOn` what
   a statement depends on. If you add a read whose result decides about a write, register it, or two transactions can break
   a constraint together. Reads for a plain `SELECT` do not register anything.
5. **Do not wait in a loop.** Send all reads, then wait for them. One wait costs as much as hundreds of rows.
6. **Expressions run on many cores.** `eval` must not write to anything shared, unless it uses `execution.mu`. Expressions
   whose order matters make the query serial.
7. **Planning evaluates conditions on samples** (`execution.trial`). An expression with effects, or one that
   reads tables, must not run there; see `harmless` and `errUnknown`.
8. **Refuse what is not supported.** `unsupported("...")` is better than a wrong result. If a clause is accepted without
   effect, the documentation has to say so.
9. **MySQL's answer counts,** including the type of result columns, error codes and texts. Ask a server, not memory.
10. **Passwords appear nowhere,** neither in logs nor in `SHOW PROCESSLIST`, nor in the text kept of a statement.
11. **Nothing under another license comes into the repository.** MySQL's and WordPress' tests are GPL and are downloaded when they run.
12. **What users notice goes into the [release notes](releases.md)** in the same commit, under *Next release*, in the part where it belongs: see [Releases](#releases). Incompatible changes go under *Before you upgrade*: whatever older servers cannot read or maintain, and whatever needs data to be written or loaded again. The format may change freely otherwise, as long as FunDB is experimental.

## Recipes

### Add a function

Functions that need only the values of their arguments are entries of `functions` in `functions.go`,
`textfunc.go`, `times.go` or `jsonfunc.go`:

```go
"reverse": textFunction(1, 1, func(a values) string {
	r := []rune(a[0].String())
	slices.Reverse(r)
	return string(r)
}),
```

`textFunction(low, high, f)` takes the number of arguments, returns NULL if one of them is NULL, and derives length and collation of the
result. There are others for numbers, bytes, times and functions that can fail. Functions that need more, such as the session, are
cases in `scope.function` (`expr.go`); their names go into `otherFunctions`, too.

Then add statements to `test/testdata/functions.sql`, record MySQL's answers and run them; see [below](#tests). Try NULL, empty text, wrong
types, very large numbers, and look at the column's type.

### Add a system variable

Add it in `init` of `variables.go` with its default and limits. If it has an effect, read it where it is needed with
`s.number(name)` or `s.isOn(name)`. If a plan depends on it, set `planner.volatile`, or the plan will be used again after it
has changed.

### Add a statement

* If TiDB's parser knows it, add a case to `Session.other`, or to `Session.ddl` if it changes definitions.
* If not, and it is close to one that it knows, let `rewrite.go` translate the text.
* Otherwise parse it in `spParser.custom` and return a `customStatement` with what it does.

Decide in `access.go` which privilege it needs, and in `other.go` whether it commits the open transaction.

### Change what is stored

Definitions are JSON. A new field with `omitempty` whose zero value means "as before" needs nothing else, and older servers
ignore it. That is also the danger: they drop it when they write the definition again. So do not run old and new servers side by side while
people use the new feature.

Rows begin with a format number (`rowFormat`), and every value with a tag. Add tags at the end of the list and never give one a new
meaning. `test/integration_test.go` calls `CheckTable` after every test, which compares rows with index entries.

### Teach the optimizer something

1. Find a query whose plan is wrong and look at the estimates beside the real numbers: `EXPLAIN ANALYZE`.
2. Decide what is wrong: the number of rows (`share`, `different`, `perValue`), the cost (`ways`, `wall`), or a missing kind of plan.
3. Change it and compare all analytical queries before and after, not only that one:
   `bench/queries` runs them, and `test/regression/run.sh h ch ssb ds` compares with the last accepted times.
4. Run TPC-C and sysbench, too. Planning time and small mistakes in estimates show there first: one such mistake once
   halved TPC-C while every analytical query got faster.

### Change the engine of JavaScript

`internal/js/js.wasm` is built by `internal/js/wasm/build.sh` from a release of QuickJS-ng, `quickjs.patch` and `shim.c`, in a container of the WASI SDK. `shim.c` and `js.go` have the same numbers for kinds of values. `prelude.js` has what is written in
JavaScript, such as `console` and `session`. For a new release change the version and the sum in `build.sh`, see whether the patch fits, build, run `go test -bench . ./internal/js` before and after, and commit the file with its source.

## Tests

| What | Command | Needs |
|---|---|---|
| Unit tests | `make unit` | nothing |
| Integration tests | `make test` | FoundationDB built |
| The same against MySQL | `MYSQL_DSN='root@tcp(127.0.0.1:3307)/' make test` | MySQL 9.7 |
| Isolation also against MariaDB, and replication from it | `MARIADB_DSN='root@tcp(127.0.0.1:3308)/'` along with it | MariaDB 12.3 or later with `--log-bin --binlog-format=ROW` |
| Replication of compressed columns and of JavaScript from Percona Server | `PERCONA_DSN='root@tcp(127.0.0.1:3309)/'` | Percona Server 9.7, with the package `percona-server-js`, `INSTALL COMPONENT 'file://component_js_lang'` and `GRANT CREATE_JS_ROUTINE ON *.* TO root@'%'` |
| Exports with DuckDB | `DUCKDB_LIBRARY=/path/libduckdb.so` along with any of these. It reads the Parquet files too | [DuckDB's library](operations.md#duckdb) |
| All queries on several cores | `FUNDB_TEST_PARALLEL=1 make test` | |
| All reads through the history of long transactions | `FUNDB_TEST_LONG=1 make test`. Slow; tests that depend on the time of things can fail | |
| The suites of MySQL and MariaDB | [test/mtr](../test/mtr/README.md) | MySQL 9.7, MySQL 8.0, MariaDB 13.1 |
| WordPress' tests | `test/wordpress/run.sh` | docker |
| Everything, compared with last time | [`test/regression/run.sh`](../test/regression/README.md) | docker, sysbench |

What the integration tests in `test` do:

| File | Method |
|---|---|
| `script_test.go` | runs `testdata/*.sql`, one statement per line, and compares with what MySQL answered; `testdata/mariadb/` has the answers of MariaDB, for [what comes from there](mariadb.md) |
| `engine_test.go`, `mysql_test.go` | the same random statements on FunDB and MySQL; rows, types and tables must be equal |
| `subquery_test.go` | random queries with nested subqueries, compared with MySQL |
| `ways_test.go` | rows with values of every size, stored apart or not, changed at random; an `OR` over several indexes; joins with subqueries in `WHERE`; all compared with MySQL |
| `long_test.go` | transactions older than 5 seconds: what they read while others write, conflicts, changed definitions, limits of the history |
| `lock_test.go` | sessions that wait for each other, step by step, compared with MySQL; money transfers whose sum must not change |
| `xa_test.go`, `xastorage_test.go`, `xawatch_test.go` | XA transactions: sessions on three servers step by step, compared with MySQL; a coordinator (`test/coordinator`) that breaks off and recovers, with money in two databases; large ones with a failure at each step; definitions, branches, the binary log, sources that use XA. `scripts/xa-crash.sh` kills real processes |
| `dump_test.go` | a dump of `mysqldump` with its default options, with views and triggers of `root@localhost`, and loading it again |
| `fastload_test.go`, `load_test.go` | empty tables of all kinds loaded at once and in the ordinary way, with little memory too, compared and checked; duplicates, disturbances, files of clients, statements that are too large |
| `copy_test.go` | tables of many kinds copied from MySQL and MariaDB while six sessions write to them and definitions change, with a server that stops; in the end all rows must be equal |
| `javascript_test.go` | routines in JavaScript: accounts, `KILL`, limits of memory, all cores, transactions, branches, the binary log to servers with and without the language, `mysqldump`. What a session sees is in the scripts `testdata/percona/javascript.sql`, with the answers of Percona Server, and `testdata/fundb/javascript.sql`, with those of FunDB, which somebody has to read when they change |
| `integration_test.go` | protocol, types, transactions, indexes built while others write, two servers |
| `events_test.go` | events on several servers: each execution once, servers that die, clocks that differ, tenants, replication from and to MySQL |
| `partition_test.go` | the same random statements, definitions included, on a table with partitions, on one without and on MySQL; which partitions `EXPLAIN` names. `PARTITION_SEEDS=20` runs more |
| `partitiononline_test.go` | partitions changed while two servers write, a server that stops, branches, large transactions, dumps to MySQL and back, privileges |
| `account_test.go` | logins, privileges, roles |
| `export_test.go`, `exportmysql_test.go` | exports to files and to a small S3 storage inside the test (`internal/export/fakestorage`), which checks signatures and can fail; files byte by byte compared with those of MySQL |

### Scripts with recorded answers

This is the easiest kind of test, and the one to prefer. Add statements to a file in `test/testdata`, let MySQL answer, and look at
what it said before you commit it:

```bash
MYSQL_DSN='root@tcp(127.0.0.1:3307)/' scripts/with-cluster.sh go test ./test -run TestScripts/functions -record
git diff test/testdata/functions.txt
scripts/with-cluster.sh go test -count=1 ./test -run TestScripts/functions
```

For the other [modes](compatibility.md) use `TestScriptsMySQL80` or `TestScriptsMariaDB` and a server of that kind. An outcome
that is not that of MySQL 9.7 goes to a file with the mode in its name. `testdata/known.mariadb` lists the statements where
FunDB in `mariadb` mode differs from MariaDB; after looking at each new one, rewrite the list with `-known` instead of `-record`.

### Random queries

`subquery_test.go` writes other queries for every `FUNDB_TEST_SEED`. After changes to the planner run many of them, half with the race
detector:

```bash
for s in $(seq 1 20); do
  FUNDB_TEST_SEED=$s MYSQL_DSN='root@tcp(127.0.0.1:3307)/' \
    scripts/with-cluster.sh go test -count=1 ./test -run TestSubqueriesAgainstMySQL || echo "seed $s"
done
```

A difference is not always FunDB's fault. MySQL has bugs, too, so work out by hand what the right answer is.

### Before a change goes in

```bash
make fmt vet test                               # minutes
test/regression/run.sh                          # about 15 minutes on 16 cores
test/regression/run.sh -accept h ch             # if new results are right and meant
```

`expected.tsv` belongs to the change: whoever reads it sees what got better or worse. Speeds in it are from one machine; they show
large jumps, not a few percent.

## Debugging

**The plan.** `EXPLAIN` shows FunDB's own plan in MySQL's formats, `EXPLAIN ANALYZE` with the [real numbers](operations.md#plans)
beside those that the planner expects. A slow query usually has a step where the two are far apart. `measure.go` counts, `explain.go`
describes the plan, `plantree.go` and `planjson.go` write it.

**A panic** ends the statement, not the server. The client gets "Internal error; see the server log"; the log has the stack.

**Where time goes.** Start the server with `-debug-listen 127.0.0.1:6060`:

```bash
go tool pprof -top http://127.0.0.1:6060/debug/pprof/profile?seconds=10     # CPU
curl -s 'http://127.0.0.1:6060/debug/pprof/goroutine?debug=2'               # what everyone waits for
go tool pprof -top http://127.0.0.1:6060/debug/pprof/heap                   # memory
```

The CPU of FoundationDB's client library appears as `runtime.cgocall` or not at all; `perf top -p PID` shows it.

**What is stored.** `fdbcli` reads keys. All of them begin with the keyspace, as `\x02fundb\x00`:

```bash
build/fdb/dist/bin/fdbcli -C /tmp/fundb-data/fdb.cluster \
  --exec 'getrange \x02fundb\x00\x02m\x00\x02t \x02fundb\x00\x02m\x00\x02u 10'     # definitions of tables
```

**The state of the cluster.** `fdbcli --exec 'status details'` shows the CPU of each process. The logs of FoundationDB are XML files in
`DIR/logs`; `grep 'Severity="40"'` finds errors.

**Conflicts.** If error 1213 comes up often, look for what the transactions have read for writing: ranges conflict as well as rows.
`TestLocksAgainstMySQL` shows how to write down a scenario with several sessions.

**Races.** Everything that touches the planner or parallel queries should pass
`FUNDB_TEST_PARALLEL=1` with `-race`; the part `parallel` of the regression suite does that.

## Performance work

* Compare with an older commit: `bench/ab.sh COMMIT`. Compare with one from days ago as well, not only with the
  last one, since small losses add up. Look at 256 threads: with fewer, idle CPU hides what a statement costs.
* What runs for every row must not allocate. `go tool pprof -sample_index=alloc_space -top .../debug/pprof/allocs`
  shows what does, and changes far less between runs than times do.
* Compare two versions **in turn on the same cluster and data**, several times: old, new, old, new. A single run
  proves nothing, since results differ by a few percent and FoundationDB moves data in the background.
* Do nothing else on that machine meanwhile, not even a build.
* `bench/small.sh` shows in a few minutes that all benchmarks work; [bench/README.md](../bench/README.md) tells how the published numbers were
  measured and lists what limits speed.
* Costs in `optimize.go` are measured. If you change how rows are read, measure them again.
* The client library's network thread is often the bottleneck. Look at it before Go code: one thread at 100% of a core is the sign.
* Publish every setting that is not a default next to a result.

## Updating FoundationDB

```bash
git -C third_party/foundationdb fetch --depth 1 origin main
git -C third_party/foundationdb checkout FETCH_HEAD
make fdb && make test
git add third_party/foundationdb
```

`scripts/build-foundationdb.sh` names the version of OpenSSL that is linked in. Raise it when OpenSSL [fixes a weakness](https://openssl-library.org/news/vulnerabilities/), with its checksum, and run `make fdb`; say so under *Security* in the release notes.

The build image has to fit the source; `FDB_BUILD_IMAGE` names another one. The API version is a constant in
`internal/store/store.go`. FunDB's code changes only if that is raised. Run the regression suite, then update the version named in
`README.md`.

Servers and client library must come from the same FoundationDB version, except for patch releases. How to do this
for a running cluster is in the [operations guide](operations.md#upgrades).

If something else is linked into its programs now, add its license to `packaging/licenses`. `internal/sizing` has settings and measurements of
this version, so measure a [small server](operations.md#small-servers) again.

## Releases

| | |
|---|---|
| `packaging/build.sh` | makes the packages and the image of the current source, in `build/packages` and Docker, with the FoundationDB in `build/fdb/dist`. It checks that all programs run with glibc 2.34 |
| `packaging/test.sh` | installs the packages on Debian 12 and 13, Ubuntu 22.04 and 24.04 and Rocky Linux 9, each in a container with systemd: set up, use, upgrade, remove, purge, install again |
| `packaging/publish.sh` | says what it would publish; with `-publish` it does |

A version is the year, the month, and the number of the release within that month, without leading zeros: `27.1.5` is the fifth release of January 2027, and `27.2.1` the first of
February. It tells how old a server is, not how much has changed; for that there are the [release notes](releases.md). Programs built between two releases have the version of the last one, and `fundb -version` adds the commit.

**Release notes** are for somebody who runs FunDB, or for their agent, not for developers. `docs/releases.md` explains its parts, and a test checks them. The newest section is *Next release*, until its number is known. For each entry:

* Say first what the reader notices: "Dumps of tables without a primary key load 5 times faster", not "New batching in `write.go`". For a fix, name what went wrong, in which cases, and whether stored data needs repair.
* Give the statement, option or variable, word for word, so that it can be found and copied, with its default, and a link to the page that explains it.
* One entry for one change that matters to users. Tests, refactoring and documentation have none.
* *Before you upgrade* answers its three questions in every release, also if the answer is "no change".

A release: set `Version` in `internal/release/release.go` and the examples in [compatibility.md](compatibility.md), give the newest section of the release notes the version and today's date, merge, then `packaging/publish.sh -publish` in a clean checkout of `main`. It uploads the
programs of FoundationDB if that has not been done for its commit yet, because GitHub's machines are too small to compile them, and sets the tag. The [workflow](../.github/workflows/release.yml)
then builds, tests and publishes packages and image, with the release notes. Started by hand, it publishes nothing.

## Contributing

* Keep changes small and say in the commit message what they do and why.
* Tests and documentation belong to the same commit as the code.
* Write comments for what the code cannot say: why something is done, and what would go wrong otherwise.
* Report a bug with the smallest statements that show it, FunDB's answer, MySQL's answer and the output of `SELECT VERSION()`.
* The license is Apache 2.0, as FoundationDB's.
