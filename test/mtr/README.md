# MySQL's own test suite on FunDB

`mtr` runs the statements of MySQL's `mysql-test/t/*.test` files on FunDB and on a
MySQL 8.4 server in lockstep, and compares rows, result column names and error codes.
MySQL's answer at that moment is what counts, not the result files of the suite. A
difference is noted and the test goes on, so that one missing feature does not hide
everything after it.

```bash
test/mtr/fetch.sh /tmp/mysql-src            # the tests, from MySQL's repository
go build -o bin/mtr ./test/mtr
bin/mtr -fundb 'root@tcp(127.0.0.1:3306)/' -mysql 'root@tcp(127.0.0.1:3307)/' \
  -suite /tmp/mysql-src/mysql-test -o diffs.tsv            # or name tests: ... select join union
```

Use two servers without data that matters: the tests drop and change databases. `-v` prints
both results of each difference, `-shard i/n` splits the suite, `-time` limits each
test. The tests are GPL-licensed, so they are downloaded and not part of this
repository.

## Results

On 2026-12-29, MySQL 8.4 with its 8.4.6 tests, 60 seconds per test:

| | Before work on the suite | 2026-12-29 |
|---|---:|---:|
| Tests that ran | 606 | 790 |
| Tests without any difference | 100 | 357 |
| Statements with the same outcome, average per test | 61.8% | 92.0% |
| Statements with the same outcome, of all | 93.0% | 99.4% |

The tests of accounts, roles and privileges are included since FunDB has them. They log in as
the users that the tests name. The first column is from before that.

> The tests, measurements and this text were produced with an AI assistant and only
> spot-checked by a person. They may contain mistakes.

Statements are far from evenly spread: a few generated tests have hundreds of thousands,
so the average share per test says more than the share of all statements. Numbers vary a little
between runs, because tests that reach the time limit end early.

## What is left out

`main.go` has the exact lists (`skipTest`, `skipStmt`, `skipText`); `-all` runs everything.
Only the main suite is used, not the separate ones for InnoDB, replication and so on.

* whole tests about character sets, replication, the binary log, administration,
  plugins, storage engines, partitioning, events, spatial types and
  full-text search
* statements such as `EXPLAIN`, `ANALYZE TABLE`, `FLUSH`, `LOAD DATA`, `SET GLOBAL`,
  and those that use other character sets, or spatial functions
* `COLLATE` clauses, unless FunDB has the collation

Most of `mysqltest`'s own language works, such as loops, variables, `--error` and included files.
A test ends early where it runs statements at the same time on several connections (`send`,
`reap`).

## What still differs

Most tests with many differences use something FunDB does not have: `HANDLER`,
`EXTRACTVALUE()` and `UPDATEXML()`, proxy users, limits per account, spatial columns, MyISAM's
own behaviour, or transactions above 10 MB. A missing `CREATE TABLE` then makes every later
statement on that table differ too. Others are a matter of how strict FunDB is; the
[architecture document](../../docs/architecture.md#where-fundb-is-more-lenient-than-mysql) lists those cases.
