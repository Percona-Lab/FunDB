# Findings of the tool survey: fix soon or later (proposal 2027-01-01, the user decides)

User: not into the known problems or release notes; keep the findings, then decide together. All work is for the Rust version. Sizes are guesses. Details: findings.md.

## Already decided: in the Rust release
Connector/J connects (all system variables of MySQL answer); mysqldump --all-databases.

## Proposed: soon, with the port of the part it belongs to
| Finding | Unblocks | Size |
|---|---|---|
| the other unknown system variables | pt-online-schema-change, Skeema, MySQL Shell dump | small, comes with the first item above |
| table option ENCRYPTION='N' | myloader restores views (silent loss) | small |
| SCHEMA.TABLE.COLUMN names in information_schema | drizzle-kit | small |
| print_identified_with_as_hex | pt-show-grants, SHOW CREATE USER that loads again | small |
| own TLS certificate at the first start | MariaDB clients 11.4+ | small to medium, the protocol part is done |
| FLUSH TABLES WITH READ LOCK | mydumper, Debezium, MySQL Shell, mysqldump --source-data by default | medium: needs a meaning over several servers |
| DDL waits for LOCK TABLES before it checks names | gh-ost | medium |
| default 0 of view columns, schema in VIEWS, AUTO_INCREMENT=n, CARDINALITY | generators of code, diffs | small each |

## Proposed: later, when somebody needs it
performance_schema (setup_instruments, metadata_locks, threads, SUM_TIMER_FETCH), sys schema; more status counters; SHOW ENGINE ... STATUS, SHOW BINLOG EVENTS; mysql.user and others for phpMyAdmin's accounts page; remembering the name of a collation (Terraform);
INSERT ... SELECT with triggers over 5 seconds (long transactions help); speed of pt-archiver.

## Corrections from the survey session
- gh-ost needs two things. Waiting for LOCK TABLES fixes its switch of the tables, but by default it stops earlier, without setup_instruments and metadata_locks. Either these two move to "soon" with it, or gh-ost works only with --skip-metadata-lock-check.
- SUM_TIMER_FETCH is probably small (a missing column of a table that exists) and unblocks the table statistics of Telegraf, probably of mysqld_exporter too. Proposal: soon. Check the other columns of table_io_waits_* against MySQL's at the same time.
- "Unblocks" is proven only for pt-online-schema-change (ran to the end with a patched copy). Skeema, MySQL Shell dump, myloader and drizzle-kit were seen to stop at the named gap; what comes after it is not tested. Run them again after each fix.
- FLUSH TABLES: Debezium tries the form with table names too, after the global one is refused.
- print_identified_with_as_hex: not tested whether FunDB accepts the hex form back (IDENTIFIED WITH ... AS 0x...). Both are needed for a dump that loads.
- myloader is not quite silent: it prints CRITICAL messages, but exits with 0.
