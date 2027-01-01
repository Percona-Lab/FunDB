# Developer tools on FunDB 27.1.1, and what PostgreSQL tools need (2027-01-01)

Each MySQL tool ran the same way against MySQL 9.7.4 and FunDB 27.1.1 (plus the two fixes in go-fixes-not-pushed.patch, without which Connector/J tools cannot connect), on one small sample schema.
Output, exit code and failed statements were compared. For some tools the SELECT and SHOW statements they send were taken from MySQL's general log and replayed on both. One run per tool on small data: not a performance test.

## Stops a tool: fix in Rust (tools it unblocks)
| # | Gap | Tools |
|---|---|---|
| 1 | `@@performance_schema` unknown (1193) | everything on MySQL Connector/J: Liquibase, SchemaSpy, SchemaCrawler |
| 2 | `mysql` not in SHOW DATABASES | mysqldump --all-databases writes an EMPTY dump, exit 0 |
| 3 | `FLUSH TABLES [t] WITH READ LOCK` refused (1235) | mydumper, MySQL Shell dump, mysqldump --source-data, Debezium, by default. Each but MySQL Shell works in its mode without locks |
| 4 | system variables that stop tools: innodb_stats_persistent (pt-online-schema-change; with it the whole tool works, tested with a patched copy), max_user_connections and innodb_adaptive_hash_index (Skeema), report_host (MySQL Shell dump) | 467 of 656 MySQL variables are unknown; list in results/unknown.txt |
| 5 | DDL checks names before it waits for LOCK TABLES: RENAME TABLE a TO c, where c is locked by another session and then dropped, gives 1050 at once; MySQL waits, then succeeds | gh-ost never finishes its cut-over (it retries; the original table stays as it was) |
| 6 | no performance_schema.setup_instruments, metadata_locks, threads | gh-ost (needs --skip-metadata-lock-check) |
| 7 | column named with its schema fails for information_schema: `INFORMATION_SCHEMA.STATISTICS.TABLE_SCHEMA` gives 1054 | drizzle-kit pull writes nothing |
| 8 | table option ENCRYPTION='N' refused (1235) | myloader: views are not restored; only messages, exit 0 |
| 9 | no TLS unless a certificate is set up; MySQL makes its own at the first start | MariaDB clients 11.4+ refuse to connect or dump by default (seen in Ansible's dump) |
| 10 | SUM_TIMER_FETCH (and probably others) missing in performance_schema.table_io_waits_summary_by_table | Telegraf with table I/O, mysqld_exporter |

## Wrong or incomplete, the tool goes on
- Collations without an own implementation (utf8mb4_general_ci, utf8mb4_unicode_ci) become utf8mb4_0900_ai_ci. Documented, but Terraform wants to change the database at every run. Idea: remember and show the name asked for.
- print_identified_with_as_hex is accepted and ignored: pt-show-grants and SHOW CREATE USER print the raw bytes of the password hash, which may not load again.
- Columns of views: default of a NOT NULL number from an AUTO_INCREMENT key is NULL, MySQL says 0 (kysely-codegen and others generate another type).
- information_schema.VIEWS names tables without their schema. SHOW CREATE TABLE has no AUTO_INCREMENT=n.
- performance_schema is not in SHOW DATABASES, its columns are not in information_schema.COLUMNS, there is no sys schema.
- CARDINALITY of secondary indexes is NULL where MySQL has a number.
- phpMyAdmin: the page of accounts fails (reads mysql.user, mysql.db and others); SHOW BINLOG EVENTS refused; aborted_clients, aborted_connects missing. Other pages open.
- SHOW ENGINE INNODB STATUS and SHOW ENGINE PERFORMANCE_SCHEMA STATUS refused (pt-deadlock-logger, MySQLTuner, mysqld_exporter). Adminer offers FULLTEXT and SPATIAL indexes only if the engine is InnoDB.
- Telegraf got 181 different fields, 671 on MySQL: no Com_* for many statements, no Handler_*, Created_tmp_*, Aborted_*, Binlog_cache_*, Innodb_*.
- INSERT ... SELECT of 10,000 rows into a table with a trigger exceeds the 5 seconds of a transaction (1213). pt-archiver took 1.58 s for 3,000 rows, MySQL 0.43 s.

## Works as on MySQL
| Task | Tools |
|---|---|
| Migrations | Flyway, Liquibase (with 1), golang-migrate, dbmate, goose, Alembic, Atlas, Prisma, Terraform (but for collations), mysqldef export |
| Schema changes online | Spirit; pt-online-schema-change (with 4) |
| Code and documents from a schema | sqlacodegen, jet, sequelize-auto, typeorm-model-generator, kysely-codegen, tbls, SchemaSpy and SchemaCrawler (with 1) |
| Copies | mysqldump and mydumper without locks, mariadb-dump, pgloader to PostgreSQL |
| Data pipelines | Maxwell, Debezium (snapshot.locking.mode=none), Sling, dlt, dbt |
| Percona Toolkit | pt-table-checksum, pt-table-sync, pt-archiver, pt-duplicate-key-checker, pt-find, pt-kill |
| BI, clients, proxies | Metabase (same fields, same results of date questions), Adminer, phpMyAdmin (see above), mycli, ProxySQL |

Ansible: accounts, roles, privileges and variables work; its dump failed on TLS (9), so import was not reached.

Not judged: MySQL Shell loadDump (my script fails on both servers), xo and usql (did not install). Not tried: DBeaver, CloudBeaver, DataGrip, MySQL Workbench, pgAdmin, DbGate, Grafana, MySQL Router, sqlc, Skeema's diff and push after it can connect.

## PostgreSQL: what 33 runs of tools asked of a real PostgreSQL 18
Full ranked list: pg/wants.md. All statements with the tool that sent them: results/pg/out/TOOL.sql. 29 tools, some run in several ways.
Counting notes: the dump family (pg_dump, pg_dump -Fd, pg_dumpall, restore, dbmate's dump) counts as five; "maint" names every catalog because it vacuums them; logical replication counts tools that only read pg_publication.

What it means for the design of PostgreSQL tenants:
1. **Catalogs come first.** 28 runs read pg_class and pg_namespace, 26 pg_attribute, 25 pg_type, 23 pg_index, 20 or more pg_attrdef, pg_enum, pg_constraint; only 10 read information_schema.columns. Catalogs need stable OIDs and joins among them, as tools join on oid in every query.
2. **The functions that print definitions** are needed as much as the tables: pg_get_expr 20, format_type 17, pg_get_indexdef 16, pg_get_constraintdef 14, pg_get_viewdef and pg_get_function_arguments 8, pg_get_triggerdef 7. Their text must be PostgreSQL's own, or generators and diffs see changes.
3. **SQL that only catalog queries use:** casts to regclass 23, = ANY(array) 20, array_agg and ARRAY(SELECT) 15, int2vector/oidvector with unnest and generate_subscripts, LATERAL 6, recursive CTE 6, regular expression operators 10.
4. **Protocol:** 20 runs use the extended protocol; pgbouncer, COPY both ways, cursors (dlt), LISTEN (PostgREST), replication protocol (Debezium).
5. **pg_dump is a stage of its own:** about 50 catalogs, LOCK TABLE, REPEATABLE READ READ ONLY, exported snapshots for parallel dumps, COPY, PREPARE, and a dozen SETs that must be accepted. Without it there is no standard way in or out.
6. **DDL inside transactions** (7 tools, all migrations) with full rollback; advisory locks (Flyway, migrate); CREATE INDEX CONCURRENTLY.
7. **Settings:** search_path 13, application_name 6, extra_float_digits 5, the timeouts 4-5, server_version_num 3, default_table_access_method 4.
8. **Debezium needs logical replication with pgoutput**, slots and publications: FunDB's own change stream has to speak it.

Order by tools unblocked: items 1-4 (clients, generators, most migration tools), then 6, then 5, then 8, then statistics views for monitoring.

## Run it again (Rust version)
On the test server, /root/tools (copy: ~/fundb-tools/bin and pg): up.sh starts the servers, `one.sh my|fun TOOL`, `cmp.sh TOOL`, `genlog.sh TOOL` (replay of its queries), `pg/pone.sh TOOL`, `pg/mine.py`, last.sh, mb.py. A tool that gives the same output may have failed on both: read the log.
go-fixes-not-pushed.patch has the Go fixes for 1 and 2 and test/tools_test.go, which works over the network.
