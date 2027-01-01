# Regression suite

`run.sh` runs everything that has been tested on FunDB so far and compares the results
with the ones in `expected.tsv`: tests that pass, queries with the same answer as MySQL,
statements of the suites of MySQL and MariaDB with the same outcome. It ends with exit code 1 if
anything got worse or is missing, and lists what got better.

```bash
test/regression/run.sh                    # everything, about 25 minutes on 16 cores
test/regression/run.sh unit integration   # some parts
test/regression/run.sh -accept h ch       # these results are the expected ones from now on
```

| Part | What it checks | Compared with |
|---|---|---|
| `unit` | tests of single packages, with the race detector | fixed results |
| `integration` | statements, protocol, locks, accounts, compatibility modes, isolation, several servers on one cluster | MySQL 9.7, MariaDB 13.1 and fixed results |
| `history` | what sessions see and do at the same time, and statements, with every read through the history that [long transactions](../../docs/architecture.md#long-transactions) use | the same as MySQL and MariaDB; nothing that the isolation level forbids |
| `parallel` | the same with every query on several cores, with the race detector | the same |
| `large` | [transactions with more than 10 MB of changes](../../docs/architecture.md#large-transactions): what others see and do meanwhile, limits, servers that die at each step | fixed results |
| `kills` | random transactions on three servers while FoundationDB's processes get killed | what isolation levels forbid |
| `sysbench` | all OLTP tests | no errors |
| `tpcc`, `gotpcc` | TPC-C with sysbench-tpcc and go-tpc | their consistency checks |
| `h`, `ch`, `ssb`, `ds` | queries like those of TPC-H, CH-benCHmark, Star Schema Benchmark and TPC-DS | MySQL's answers |
| `random` | new random statements in each run, of all kinds: queries inside each other, changes, definitions of tables and views, functions, values of all types, time zones. A kind is worse if fewer of its statements agree than chance explains, and a kind of which all agreed has to stay so. The log has the seed and the differences, and `SEED=n` repeats a run | MySQL 9.7 |
| `random` | also random changes of tables while others write them, for `CHANGES_SECONDS` (1200), in several ways at the same time: servers and processes of FoundationDB die, the machine is busy, reads come from the history. Seeds that have found mistakes run first. It needs cargo | what was written |
| `drivers` | programs that print all that drivers of applications get from a server, see [test/drivers](../drivers) | the same program on MySQL |
| `wordpress` | the parts of WordPress' own test suite that use the database | the same tests on MySQL |
| `mtr` | the test suites of MySQL 9.7, MySQL 8.0 and MariaDB 13.1, see [test/mtr](../mtr) | the answers of the server in question |

Data sets are small, so this shows whether something works. Speeds are recorded and
large changes are listed, but do not fail the run: they depend on the machine.
For measurements see [bench](../../bench).

## Needs

* Linux with docker (for MySQL, MariaDB and PHP), Go, Python 3, `sysbench` and a `mysql` client
* FoundationDB in `build/fdb`, as in the main README
* `SYSBENCH_TPCC`: a checkout of sysbench-tpcc; `GO_TPC`: the go-tpc program
* network access the first time: the tests of MySQL, MariaDB and WordPress are GPL-licensed, and
  the TPC-DS data and queries have a licence of their own, so all of them are
  downloaded and none is in this repository

`WORK` (`build/regression`) keeps the downloads; logs and details of each part are in
`$WORK/out`. `PORT` (3316), `MYSQL_PORT` (3317) and `MARIADB_PORT` (3318) are used on 127.0.0.1, and so are
13400 and up by `mtr`.

`expected.tsv` has one line per check: part, name, how much was right, out of how much, speed.
