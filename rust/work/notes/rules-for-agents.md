# Porting the rest of FunDB to Rust: rules for everybody who works on a part

The user has decided (2027-01-01): FunDB moves fully to Rust. The Go version in `internal/` is the specification, MySQL 9.7 (and 8.0, MariaDB 12.3 by mode) the truth where both differ.
Read first: rust/PORTING.md, rust/ENGINE.md, the crate docs (lib.rs) of store, engine, mysql, wire; ~/fundb-pg-ops/port-plan.md; the lines about your part in ~/fundb-drivers/for-rust.md and ~/fundb-tools/triage.md.

## Where
- You work only in YOUR worktree ~/fundb-rs/PART, branch rust-PART. Commit there, often, small, with a message that says what users get, ending with
  `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. Add paths explicitly. Never push, never `git stash`, never touch other worktrees or branches, except: take in the others' work with `git merge rust` when told that it was merged, or when you need it.
- The coordinator reviews, tests and merges your branch into `rust`. Report when a useful piece is complete (every 1-2 hours of work), not only at the end; then go on with what the coordinator says.
- Keep files where others work small in your diff: add modules and table entries of your own instead of rewriting shared files. If you need a change in another part's files, tell its agent or the coordinator.
- Nothing is built on this machine (small disk). Copy with rsync to /root/w/PART on your build machine: ssh -F ~/fundb-pg-ops/ssh_config HOST. `. /root/env.sh` there sets Go, Rust and FoundationDB. `FDB_TEST_PORT=N /root/w/wc.sh CMD` runs CMD beside a new FoundationDB.
  Use `cargo -j4`, your own target directory, and your own ports.
- Reference servers on rustb1 and rustb2 (on rustbench only for measuring): `/root/ref.sh sql my97 "..."`; my97 127.0.0.1:3397, my80 3380, ma123 3323, root's password in /root/secret/ref (never print it). Use a database named after your part; don't change global settings without setting them back.
  Go 27.1.1 is in /root/go27. Never build or test on rustbench: measure there, under `flock /root/bench.lock`, a few minutes at most.

| Part | Machine | Ports |
|---|---|---|
| variables | rustb1 | 15000-15099 |
| ddl | rustb1 | 15100-15199 |
| store | rustb1 | 15200-15299 |
| optimizer | rustb2 | 15300-15399 |
| functions | rustb2 | 15400-15499 |
| engine | rustb2 | 15500-15599 |
| stats | pgdev | 15600-15699 |

## How
- Quality as in the finished crates: no `unsafe` outside crate fdb (benchmarks' counting allocator is fine), fmt and clippy clean, short code, no copies of code that exists, short plain English in comments and docs (describe what is there, no history).
- Better than Go where it is cheap to be: no work per row that can be done per plan or per chunk, no allocation per row, everything that grows has a limit and counts in the memory accounts. Don't copy Go's structure, copy what users see. The format of data may change if it pays; note it in rust/PORTING.md.
- No fixed performance numbers ("N threads", "N MB/s"): measure and adapt. Behavior that users choose is a setting.
- No silent differences: what is not supported gives an error. Results must equal MySQL's, including types, warnings and error numbers.
- Licenses: no GPL or AGPL code, not even read for porting (MySQL, MariaDB, Percona sources, pgrust). Own statements only in tests. Third-party code with a permissive license goes into rust/NOTICE.
- The repository is public: no names of the user's applications or servers, no addresses, no passwords.
- Tests: Rust tests beside the code for what is tricky; then the Go tests of your part over the network against the Rust server (test/, script tests in internal/sql/testdata or where they are), and the differential test (rust/reference/statements) against MySQL and Go. Run your tests also while the machine is busy.
  A failing test is never skipped or weakened without saying so in the report.
- Performance: measure CPU per statement and bytes allocated of what you add, beside Go; check with crates/server/benches/statements.rs that point selects and read-write did not get slower. Prepared point selects have the smallest gain over Go: every microsecond there counts.
- Long commands: split into parts that run at the same time, without overloading the machine; about a minute for measuring scripts.
- The scratchpad is shared by all agents: keep your scripts in a directory of your own there (scratchpad/PART-part/), and never run a script that you did not write. Work on build machines only below /root/w/PART.
- Look before you delete what you did not create. Stop only what you started.

## Report (to the coordinator, short)
What works now; numbers beside Go; which Go tests pass/fail and why; differences from MySQL that remain; what you need from others; mistakes found in Go; what was not checked; time and lines. Add lines for rust/FROM-GO.md worth telling.

- /tmp on the build machines is small and in memory. Put perf files, logs and data below /root/w/PART; a full /tmp looks like a hanging database (1031, 1205 after 30 s).

## Merging (since 18:10 UTC)
`rust` moves often. Run `git merge rust` in your worktree at least at each commit that you report, resolve conflicts there (you know your part best; keep both sides' behavior, run all tests of engine, mysql, server and, if touched, store), and say in the report that the branch contains the present `rust`. Then the coordinator can merge without conflicts.

## Tests that find mistakes stay (the user's rule, 2027-01-01)
When a way of testing finds a real mistake, keep both: the case as a fixed test (with its seed), and the idea as a part of the long regression (test/regression/run.sh), with a new printed seed in each run. Try the same idea on other parts. See "Tests that find mistakes stay" in rust/PORTING.md. Say in your report which ideas you added.

## Go's tests as the measure (since 19:45 UTC)
`DIR=~/fundb-rs/PART NAME=PART PORT=<one of your ports> H=<your build machine> [WAIT=1] ~/fundb-pg-ops/net.sh 'regexp'` runs Go's integration tests (test/, script files included) over the network against the Rust server of your worktree, in a folder of its own, so several agents can run it at once. Results: H:/root/w/net/PART/out/results.txt and a file per test. Without a regexp it runs all.
Run the tests of your part before each report, and say how many pass now and did before. test/README.md describes what the server may offer for tests (FUNDB_TEST_LISTEN).
test/heldout/ lists statements that are only counted: do not look up which ones fail (no -heldout=show), and do not fix by it. If many of them fail in your part, something general is missing.
