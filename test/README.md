# Integration tests

These tests use FunDB over the MySQL protocol, HTTP and its command line. They need a FoundationDB cluster, which
`scripts/with-cluster.sh` provides.

```bash
scripts/with-cluster.sh go test ./test                                  # the servers run in the process of the tests
FUNDB_SERVER=/path/to/fundb scripts/with-cluster.sh go test ./test      # the servers are processes of that program
```

`test/each.sh /path/to/fundb [regexp]` runs each test as a process of its own, which is best for a program that is not complete: a test
that crashes or hangs does not stop the others. `build/each/results.txt` has a line for each test.

With `FUNDB_SERVER` the program can be any version, written in any language. The tests know it only from the outside. A few
tests look into the Go program and are skipped then; they begin with `inside(t)`. Tests that stop a server in the middle of
something use processes in both cases. Without `FUNDB_SERVER` they build the program, or take the one that `FUNDB_BINARY` names.
`FUNDB_SERVER_LOG` is a file for what all these processes log.

## What the program needs

Options: `-listen`, `-keyspace`, `-cluster-file`, `-load-directory`, `-metrics-listen`, `-mcp-listen`, `-mcp-allow-writes`,
`-peer-listen`, `-tenants`, `-tenant-storage-hosts`, `-tls-cert`, `-tls-key`, `-compatibility`, `-duckdb-library`, `-memory`,
`-transaction-memory` and `-socket`. `FUNDB_PASSWORD` is the password of the first account, `root`. `SIGINT` ends the program,
and it gives back what it holds before.

## Variables for tests

The program reads these environment variables when it starts. Without them nothing of this is active. They are not for anything but
tests.

| Variable | Meaning |
|---|---|
| `FUNDB_TEST_LISTEN=host:port` | Answers the requests below over HTTP |
| `FUNDB_TEST_SMALL=1` | Small sizes, so that tests see limits soon: a cluster of a vector index has at most 64 rows, the history of long transactions is in parts of 2^21 versions (2 seconds) and is kept for 5,000,000 versions at least, and a tenant without a port of its own stays in memory for 2 seconds after its last connection |
| `FUNDB_TEST_IDLE=1` | No work in the background: no upkeep of the binary log and of tables, no events, no replication. This also goes for tenants |
| `FUNDB_TEST_EVENT_CLOCK=1.7s` | The clock that says which events are due is ahead by this, or behind if it is negative. The unit is `s` or `ms` |
| `FUNDB_TEST_PARALLEL=1` | Every query that can use several cores does, however cheap it is |
| `FUNDB_TEST_LONG=1` | With `fundb_long_transactions` on, all reads go through the history, also those of new versions |

The tests set the first two for every process, except for those of the tests of memory, sockets and partitions, which have the
usual sizes. They set the third and the fourth where they need them. The last two are for the one who runs the tests.

### Requests of `FUNDB_TEST_LISTEN`

An answer is text and a line feed, with the status 200. An error has the status 400 and a text. Parameters are in the URL. Each request
can have `tenant`, the name of a tenant or a branch, and is then about its data.

| Request | Answer or effect |
|---|---|
| `GET /` | `FunDB`. The tests ask this once. Without an answer they use `CHECK TABLE` instead of `/check`, leave out what the other requests are for, and skip tests that make no sense without |
| `GET /check?schema=s&table=t` | Compares the rows of a table with the entries of all its indexes, in both directions, and with the number of rows that the table keeps. The first line has two numbers: the rows, and the tables (0 or 1) that do not keep their number of rows. A line `table t: ...` follows for each thing that is wrong. Without `table` it is about all tables of the schema. A schema that does not exist has `0 0`, a table that does not exist is an error |
| `GET /keys?of=kind` | The number of keys of a kind. `orphans`: of tables and indexes that do not exist any more. `history`: old values that are kept for snapshots and branches. `large`: of large transactions that are not done with. `past`: history of long transactions. `log`: bodies of binary log entries that are stored apart. `prepared`: of prepared XA transactions. `events`: states of events, also of those that were dropped. `tenant`, with `id=n`: all of the tenant with the number n, also after it was dropped |
| `GET /clusters?schema=s&table=t&index=i` | Three numbers about a `VECTOR` index: clusters in use, clusters that are still being divided or merged, entries |
| `GET /peers` | The number of servers that share row locks (`-peer-listen`), this one included; 0 without that option |
| `POST /leave` | The server stops sharing row locks at once and does not tell the others |
| `POST /age?seconds=n` | All prepared XA transactions become n seconds older |
| `POST /adopt?tenant=b` | Copies all that the promoted branch b still reads from its original, whether or not another server is doing so |
| `POST /load-memory?bytes=n` | Sets how much memory a load of rows may use for index entries before it writes them, and answers the former value |
| `POST /fault?at=point&after=n` | The server passes this point n times. The next time it gives up this piece of work, as if the server was gone: it neither goes on nor cleans up. This happens once. The points are those of a large transaction, `large.staged` (a part has been written), `large.marked` (it is about to commit), `large.open` (committed, nothing moved) and `large.moving` (each part that is moved to its place), and `vectors` (each step of dividing or merging clusters, after which the server does no such work any more) |
| `GET /fault` | `true` if the last `POST /fault` has had its effect, else `false` |

`internal/server/probe.go` and `cmd/fundb/fortests.go` are this in Go.

## Held-out statements

`heldout/statements.txt` names a tenth of the statements of `testdata`. `TestScripts` runs them like the others, but when one of them has
another outcome, it only counts it:

```
held out: 871 statements have the expected outcome, 19 do not
```

So the number says how good a server is for statements that nobody has fixed it for. Whoever ports FunDB looks at the other statements,
fixes what these show, and then sees whether this number has become better too. The file has hashes instead of numbers of lines, so
that looking into it says nothing.

```bash
go test ./test -run TestScripts -heldout=show      # tell about them like about the others
go test ./test -run TestScripts -heldout=choose    # choose them again, after scripts have changed
```
