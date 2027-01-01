# How to go on with the port to Rust

Work paused on 2027-01-01. This folder has what somebody needs to continue without the earlier sessions: the state, the decisions, the scripts and the lists of findings. It is for the work only and goes away when the port is done. What the code does is in [PORTING.md](../PORTING.md) and [ENGINE.md](../ENGINE.md); what was learned is in [FROM-GO.md](../FROM-GO.md), a draft.

## Decisions

- FunDB moves from Go to Rust completely. The Go version on `main` (27.1.1) gets critical fixes only. Replacing it on `main` needs the owner's word.
- The port is finished on FoundationDB 9.0.0 (`f47553d`), the same as the Go version, and compared with Go there: speed, CPU, memory, full regression. Then it moves to the latest production release 8.0.x, with the complete regression again. A test that fails on 8.0 runs on 9.0 too. `API_VERSION` is in `crates/fdb/src/ffi.rs`; 8.0 offers 800 at most.
- After that come tenants with PostgreSQL: [design](notes/postgresql-design.md).
- The format of the data and the metrics may change. Incompatible changes go into CHANGELOG.md.
- Must work in the first release: MySQL Connector/J, `mysqldump --all-databases` and `--single-transaction`.
- Tests that find mistakes stay: the random statements are part of the long regression, and so is each idea that found a bug.
- Users set behaviour, not performance numbers. Algorithms adapt to what they measure.
- No GPL or AGPL code. Ideas from pgrust only out of its public articles.

## Branches

Names of commits are those at the pause. Read the message of the last commit of a branch first: it has the next steps of that part. Nothing marked WIP is ready to merge.

| Branch | State |
|---|---|
| `rust` | The checked line of work. All 22 storage test files pass on it; two defects are open, see below |
| `rust-merge` | Where parts are merged and checked before `rust` moves. Has a fix for requests with several statements, and this folder. To do: `all.sh`, then TestSeveralResults of Go's tests |
| `rust-store` | Online schema changes are in `rust`. WIP f716e00: tests only, compiles; how to repeat the two defects is in its message |
| `rust-store-large` | WIP 3c1f991: large transactions, not finished; conflicts with `rust` in database.rs and txn.rs |
| `rust-variables` | WIP 9003b80: merge with JSON and the optimizer compiles, clippy is clean; its tests have not run. Next: those, `mysqldump`, `LOAD DATA LOCAL`, drivers |
| `rust-stats` | Tenants are done (bb4e2bd; repeat the network and storage tests after the merge). WIP bd1915c: rights of views by definer or invoker, not verified, its 5 new tests fail in their setup |
| `rust-engine` | e6a8118 is good: EXPLAIN and EXPLAIN ANALYZE, UPDATE through two aliases. WIP 825e7b0: parallel ranges, does not compile |
| `rust-ddl` | WIP 17266b1: foreign keys with all actions. The merge passes clippy; its tests have not run, and `tests/foreign.rs` was never compiled |
| `rust-ddl-alter` | First version of ALTER TABLE, to be taken up after foreign keys |
| `rust-optimizer` | WIP 65b5521: real row numbers pick lookups or a hash join, lookups of many ranges together. Compiles, clippy is clean; the full tests have not run since the merge |
| `rust-functions` | WIP f2e5132: functions, operators, aggregates and JSON are in, without multi-valued indexes and GTID functions. The merge of `rust` is neither built nor tested. Crate `geo` (spatial) is written in part and never compiled; vectors are not started |
| `rust-tests` | Go's integration tests against any server program (`test/each.sh`); already in `rust` |

## Defects to fix before a release

They are in PORTING.md. Both were found in `rust-store`'s own full check:

- One rewrite of a table does not end within 180 s, seeds 12 and 24249 of the random changes. It looks stuck, not slow: no steps are logged while it hangs (three runs shared that log, [results/seed12-hang.log.gz](results/seed12-hang.log.gz), so this is not certain). It had not reached its last phase. Do not make the limit longer: find what it waits for.
- UPDATE ends with 1412 while an index is added, with long transactions on (`FUNDB_TEST_LONG=1`, `indexes_while_others_write`). Statements that check a unique index still being built fail on the history and are retried, up to 7 times; what ends with 1412 is not shown yet. The new test in `tests/long.rs` of `rust-store` passes without a fix, so it does not catch this.

Not run after those: two new seeds of the random changes, with history, on a busy machine and with killed processes.

## Results so far

- Go's network tests against Rust, `rust` at 8b06492: 52 pass, 172 fail, 39 are skipped ([list](results/net-8b06492.txt)). Nearly all failures are features that are missing.
- Random statements: about 98% answer as MySQL 9.7.
- sysbench, CPU for each transaction, Go and Rust: point select 193 and 156 µs, read-write 4,041 and 2,734 µs. Memory 229 and 133 MB.
- TPC-H 0.05 in total: 2,386 ms with Go, 3,141 ms with Rust, mostly because Rust does not read ranges in parallel yet.

## Order of what is left

1. Fix the two defects; finish and merge the parts above.
2. ALTER TABLE, UUID and INET types, COMPRESSED, INCLUDE, VECTOR, SPATIAL and FULLTEXT definitions, partitions, system versioning, row counts.
3. Large and long transactions, snapshots and branches, XA.
4. Stored programs, triggers, events, JavaScript.
5. Replication, exports, LOAD DATA, full text, vector index, spatial, MCP, packages.
6. Long regression: Miri for the crates with unsafe code, the attacks of `sec.sh` and `secviews.sh` as permanent tests, a check with Prometheus and Grafana.
7. The comparison with Go, FoundationDB 8.0.x, the survey of tools again ([findings](notes/tools-findings.md), [soon or later](notes/tools-triage.md)).

The full plan is in [port-plan.md](notes/port-plan.md), gaps and findings for the Rust version in [for-rust.md](notes/for-rust.md), rules of work in [rules-for-agents.md](notes/rules-for-agents.md).

## Machines and scripts

The build machines were deleted at the pause; create new ones to go on. The scripts run on temporary build machines with Ubuntu, named in an ssh configuration that is not in the repository: `rustgate` for checks before a merge, `rustb1` and `rustb2` for building, `rustbench` for measuring only, `pgdev`. `setup-build.sh` prepares a new one. They expect this folder's scripts in `~/fundb-pg-ops`, next to an `ssh_config`; the worktrees are `~/fundb-rs/NAME` on the branches `rust-NAME`.

- `quick.sh DIR`: does it compile; before each commit.
- `all.sh DIR SEED [store]`: unit tests, clippy, random statements against MySQL and, with `store`, the storage tests. Before `rust` moves.
- `net.sh`: Go's integration tests. `netwait.sh NAME` waits for them and counts.
- `storetest.sh`, `random.sh`, `loop.sh`: storage tests, random statements of all kinds, one test many times.
- `sbab.sh`, `sbprof.sh`: sysbench of two versions, and its profile.
- `scripts/ddl`: scripts of the part with table definitions.

## Rules of the repository

It is public: no addresses of servers, no passwords, no names of private applications. User-visible changes go into `docs/releases.md` in the same commit.
