# The test suites of MySQL and MariaDB on FunDB

`mtr` runs the statements of the `*.test` files of MySQL or MariaDB on FunDB, in the
[compatibility mode](../../docs/compatibility.md) for that database, and on the real server in lockstep.
It compares rows, result column names and error codes.
The server's answer at that moment is what counts, not the result files of the suite. A
difference is noted and the test goes on, so that one missing feature does not hide
everything after it.

```bash
test/mtr/fetch.sh /tmp/tests mariadb        # or mysql9.7, mysql8.0: the tests, from the project's own repository
MODE=mariadb test/mtr/shards.sh /tmp/tests/mysql-test /tmp/out -time 30s     # all tests, on 12 pairs of servers in docker
```

Or with two servers that you started, `fundb -compatibility mariadb` and MariaDB, for single tests:

```bash
go build -o bin/mtr ./test/mtr
bin/mtr -fundb 'root@tcp(127.0.0.1:3306)/' -mysql 'root@tcp(127.0.0.1:3307)/' \
  -suite /tmp/tests/mysql-test -o diffs.tsv select join union
```

Use two servers without data that matters: the tests drop and change databases. `-v` prints
both results of each difference, `-shard i/n` splits the suite, `-time` limits each
test. The tests are GPL-licensed, so they are downloaded and not part of this
repository.

## Results

On 2026-12-31, with 30 seconds per test:

| Suite and mode | Tests that ran | Without any difference | Statements with the same outcome, average per test | Of all statements |
|---|---:|---:|---:|---:|
| MySQL 9.7.4 in `mysql9.7` | 941 | 426 | 92.0% | 99.3% |
| MySQL 8.0.46 in `mysql8.0` | 854 | 392 | 92.3% | 99.3% |
| MariaDB 13.1.2 in `mariadb` | 1,057 | 417 | 85.9% | 95.8% |

> The tests, measurements and this text were produced with an AI assistant and only
> spot-checked by a person. They may contain mistakes.

Statements are far from evenly spread: a few generated tests have hundreds of thousands,
so the average share per test says more than the share of all statements. Numbers vary a little
between runs, because tests that reach the time limit end early.

## What is left out

`main.go` has the exact lists (`skipTest`, `skipStmt`, `skipText`); `-all` runs everything.
Only the main suite is used, not the separate ones for InnoDB, replication and so on.

* whole tests about character sets, replication, the binary log, administration,
  plugins and storage engines, and those that restart the server or read its log
* statements such as `ANALYZE TABLE`, `FLUSH`, `LOAD DATA`, `SET GLOBAL`,
  and those that use other character sets. Of `EXPLAIN` errors and column names are compared, and in the tests of partitioning the partitions
* `COLLATE` clauses, unless FunDB has the collation

Most of `mysqltest`'s own language works, such as loops, variables, `--error` and included files.
A test ends early where it runs statements at the same time on several connections (`send`,
`reap`).

## What still differs

In MariaDB's suite much is about features that only MariaDB has: `DENY`, `BACKUP STAGE`, `EXPLAIN EXTENDED` and dynamic
columns are missing in FunDB. The suites `versioning`, `period` and `compat/oracle` and those of the plugins `type_uuid`,
`type_inet` and `type_assoc_array` are in other directories, which `fetch.sh` gets when they are named after the mode.

Most tests with many differences use something FunDB does not have: `HANDLER`,
`EXTRACTVALUE()` and `UPDATEXML()`, proxy users, limits per account, MyISAM's
own behaviour, or transactions above 10 MB. A missing `CREATE TABLE` then makes every later
statement on that table differ too. Others are a matter of how strict FunDB is; the
[architecture document](../../docs/architecture.md#where-fundb-is-more-lenient-than-mysql) lists those cases.
