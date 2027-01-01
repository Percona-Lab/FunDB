# PostgreSQL tenants in FunDB: research and proposed design

1 January 2027. Nothing is built. Written with an AI assistant. "Measured" means I ran or counted it today, away from the benchmark server. Everything else is from the linked pages or is my judgement.

## Summary

1. **It is feasible, and the lower half of FunDB is ready.** Storage, spatial, vector, export and memory code contain no MySQL parser at all. About half of the 80,000 lines of SQL code do not touch MySQL's types either.
2. **Proposal: one shared query engine with a separate front end for each language.** PostgreSQL gets its own parser, types, functions, catalogs and errors. Translating PostgreSQL into our MySQL form would be quicker to show, but wrong in many small ways.
3. **The full PostgreSQL regression suite will not reach the 99% we have for MySQL soon.** Much of it tests PostgreSQL's internals. Doltgres, the closest project to ours, passed 39% of it in July 2025, 20 months after its alpha. We should set targets by area, and give real applications equal weight.
4. **Two things matter more than for MySQL:** DDL inside transactions, which migration tools rely on, and the 5-second transaction limit, because PostgreSQL applications often leave transactions open.
5. **Start with PostgreSQL 18**, then add 19. The two differ little.
6. **The order:** split the engine, then a PostgreSQL tenant that runs pgbench and sysbench, then catalogs and applications, then PL/pgSQL, PostGIS, other extensions and replication.

The [decisions](#decisions) are at the end.

## What others did

| | Approach | Result |
|---|---|---|
| YugabyteDB | keeps PostgreSQL's own query layer on new storage | tried to write its own first and [gave up after 5 months](https://www.yugabyte.com/blog/why-we-built-yugabytedb-by-reusing-the-postgresql-query-layer/). In 2020 it ran 51% of the regression statements, and extensions that use storage directly did not work |
| CockroachDB | own engine in Go | wide use, but Yugabyte, a competitor, rates its feature compatibility ["moderate"](https://www.yugabyte.com/postgresql/compare-postgresql-compatibility/) |
| Doltgres | Go; PostgreSQL syntax turned into the form of its MySQL engine | [39.4% of regression tests](https://www.dolthub.com/blog/2025-07-08-doltgres-correctness-testing/) in July 2025 (no newer number found); [99.3% of sqllogictest](https://github.com/dolthub/doltgresql) and about 2.7 times slower than PostgreSQL at 1.0 in August 2026 |
| Aurora DSQL | PostgreSQL protocol, optimistic transactions, much like FoundationDB | [5 minutes, 10 MiB and 3,000 rows per transaction](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/CHAP_quotas.html); [one DDL statement per transaction, no temporary tables, `C` collation only, one database](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-postgresql-compatibility-unsupported-features.html) |
| pgrust | PostgreSQL translated to Rust by AI agents | [reported to pass the whole suite](https://betterstack.com/community/guides/databases/pgrust-postgres/). Beta. Its [AGPL licence](https://github.com/malisper/pgrust) does not fit our Apache-2.0 |

What I take from this:

* **The types, functions and catalogs are the real work**, not the protocol. Doltgres' failures are mostly missing features of this kind.
* DSQL shows that a product with strict limits is useful. FunDB could already offer more: optional long and large transactions, temporary tables, several databases.

## Three ways to build it

| | A. Translate to MySQL form | **B. Shared engine, own front end** | C. PostgreSQL's own server on our storage |
|---|---|---|---|
| First demo | fastest | medium | slow |
| Compatibility possible | low: types, errors and NULL rules are different | high, as far as we build it | highest |
| PostGIS and other C extensions | no | our own versions | many could work, with changes |
| 100,000 connections, small tenants | yes | yes | no: one process per connection |
| Tenants, credits, branches, metrics, MCP, online DDL, parallel queries | shared | shared | much to be built again in C |
| New major versions | small | small | port our changes to each one |
| MongoDB, Redis later | no help | uses the same structure | no help |

**I propose B.** C would be the better choice only if the original C extensions had to run, and they do not.

## The structure

```
 MySQL clients      PostgreSQL clients      later: MongoDB, Redis/Valkey
      |                     |                          |
 wire/mysql            wire/pgsql                 wire/mongo ...     protocol, login, TLS
      |                     |                          |
 mysql front end      pgsql front end             own commands       parser, types, functions,
      |                     |                          |             catalogs, error codes
      +--------- engine ----+                          |
        joins, aggregates, parallel, optimizer,        |
        memory limits, writes, locks                   |
      +---------------------+--------------------------+
                          store                                      rows, indexes, DDL, branches,
                       FoundationDB                                  change log, credits
```

* FunCache already has this shape: a directory for each protocol, and common parts that know no protocol.
* A tenant gets a **protocol** and a **version**, such as `CREATE TENANT shop ... COMPATIBILITY 'postgresql18'`. Today's three modes become values of the same setting. A flavor such as Yugabyte would later be one more value.
* MongoDB could use the engine for `aggregate`, or only the store. Redis would use only the store. Neither has to go through SQL.

**Splitting the SQL code.** Measured by function: about 40,600 lines do not touch MySQL's parser or types, and 37,500 do. Running queries, parallel work and memory are almost clean. Planning of query blocks, expressions, aggregates and writes are mixed.

The split goes in steps, and after each one the MySQL and MariaDB suites and the benchmarks must give the same results:

1. Move the clean parts into `internal/engine`.
2. Define a neutral form of a query, with types and functions already chosen. The PostgreSQL front end produces it from the start.
3. Let the optimizer read this form, and move the MySQL front end to it piece by piece.

This touches files that the performance work also changes, so it should start after that is merged and 27.1.1 is out.

## Parser

Use a Go translation of PostgreSQL's own grammar, and keep PostgreSQL's C parser in the tests as the reference. Measured on the development machine (8 CPUs):

| | `SELECT c FROM sbtest1 WHERE id=5` | 4-line query with two joins | Statements of the version 18 suite that it refuses, of 50,334 |
|---|---|---|---|
| FunDB's MySQL parser | 4.8 µs | 32 µs | |
| [pgplex/pgparser](https://github.com/pgplex/pgparser) | 5.2 µs | 31 µs | 418 |
| [Multigres](https://github.com/multigres/multigres) parser | 4.9 µs | 41 µs | 415 |
| PostgreSQL's C parser, through [pg_query_go](https://github.com/pganalyze/pg_query_go) | 69 µs | 488 µs | reference |

Both translations are Apache-2.0. The refusals that I looked at are syntax that is new in version 18, such as `NOT ENFORCED`; pgplex follows version 17. So we take one of them and add what is missing. I only checked whether a statement is accepted, not whether the result of parsing is the same; that comes next. Multigres also has a PL/pgSQL package.

## Types, functions and catalogs

PostgreSQL 18 has (measured) 3,398 built-in functions with about 3,050 distinct implementations, 799 operators, 235 casts, 65 system catalogs and 80 system views.

* **Generate, do not type.** Names, arguments, result types and OIDs come from PostgreSQL's own data files. Its licence allows this. Only the implementations are ours, and the list of missing ones is always exact.
* **Choosing operators and functions** follows PostgreSQL's published rules, driven by these tables.
* **Values.** Our 32-byte value has unused space for a type number, so integers, text and decimals stay as fast. New kinds: arrays, composite rows, ranges, intervals, `timestamptz`, infinity and `NaN` for `numeric`.
* **Difficult functions** such as regular expressions, `to_char` and text search stemming have much special behaviour. Some of PostgreSQL's C code could be compiled in, as we already use C for the FoundationDB client. To be tried for each case.
* **Catalogs** such as `pg_class` are computed tables, as our `information_schema` is. They need lookup by OID and by name, because drivers and ORMs join many of them at every start. OIDs must stay the same over time.

## Storage

Needed in the store, and in part useful for MySQL too:

| Needed | What exists today |
|---|---|
| Three-part names: database, schema, table | two parts |
| Descending index order, NULLs first or last | always ascending, NULL first |
| Partial indexes (`WHERE`) | missing |
| `INCLUDE`, indexes on expressions | exist |
| Inverted indexes (GIN) for `jsonb`, arrays, trigrams, text search | full-text indexes exist, to be generalized |
| Ranges and exclusion constraints (GiST) | spatial indexes exist, and a rule against overlapping periods |
| Deferred constraints | missing |
| Sequences with caching | to be extended |
| Collations: `C` and `C.UTF-8` first, then ICU | 6 MySQL collations |

A PostgreSQL **database becomes its own key range inside the tenant**. PostgreSQL does not allow queries across databases, so this fits exactly, and roles belong to the tenant. `CREATE DATABASE ... TEMPLATE` can then be one of our instant branches.

## Transactions

| PostgreSQL | In FunDB |
|---|---|
| `READ COMMITTED`, the default | exists for MySQL; details to be compared with PostgreSQL's isolation tests |
| `REPEATABLE READ` | a snapshot; a changed row gives error `40001` |
| `SERIALIZABLE` | what FoundationDB does by nature |
| An error ends the transaction | simpler than MySQL |
| Row locks, `SKIP LOCKED`, advisory locks | locks exist; advisory locks can build on `GET_LOCK` |
| `LISTEN` / `NOTIFY` | FoundationDB's watches, across all servers |
| **DDL in transactions** | **new.** Our DDL commits at once. Temporary tables already use a private copy of the catalog in the session, which can be the basis. `CREATE INDEX CONCURRENTLY` maps to our online build |

**The 5-second limit.** Datadog found PostgreSQL connections spending [56% of their time "idle in transaction"](https://www.datadoghq.com/state-of-postgres/). Such applications would fail with our default. FunDB has optional long transactions. They stay off by default, as for other tenants, so the error has to name the setting.

**Connections** are an advantage: FunDB held 100,000 in our tests, so many users would not need a pooler.

## Extensions

Each is Go code in the FunDB binary, with a description of its types, functions, operators, index methods and settings. Three switches:

1. **Server:** which extensions are available at all.
2. **Tenant:** which of them this tenant may use. Taking one away stops new use and does not break tables that exist.
3. **Database:** `CREATE EXTENSION postgis` and `DROP EXTENSION`, as in PostgreSQL. Without it, its types and functions do not exist.

`pg_available_extensions`, versions and dependencies behave as usual, so that `pg_dump` works.

**Which first?** Neon's [ten most installed](https://neon.com/blog/ten-most-popular-postgres-extensions) are, in order: plpgsql, pg_stat_statements, uuid-ossp, pgvector, pgcrypto, pg_trgm, postgis, citext, unaccent, hstore. Datadog finds pg_cron on 17% and PostGIS on 8% of servers.

| Wave | Extensions | Basis |
|---|---|---|
| 1 | pg_stat_statements, uuid-ossp, pgcrypto, citext, unaccent | statement statistics exist; the others are small |
| 2 | **PostGIS**, `geometry` first, then `geography` | our spatial engine and indexes |
| 3 | pgvector, pg_trgm, hstore, btree_gin, btree_gist | vector search exists; the others need the inverted index |
| 4 | pg_cron, ltree, intarray, fuzzystrmatch, tablefunc | events exist |

PostGIS is GPL. We write our own version and compare it with the real one. Its code and tests stay out of our repository, as with MySQL's. It is much larger than MySQL's spatial functions, so we begin with what the test application and common tools use. Raster, topology and 3D are not included.

Extensions supplied by users, for example as WebAssembly, can come later and need no change to this design.

## PL/pgSQL

Triggers, migrations and many applications need it, and 561 places in the regression suite declare it. It needs its own interpreter, because error blocks, records and `RETURN QUERY` differ from MySQL's procedures. SQL functions and `DO` blocks come with it. JavaScript can follow with the engine that we have. Python and Perl are not planned.

## Replication and import

| | How |
|---|---|
| **PostgreSQL to FunDB** | FunDB is a normal logical replication subscriber. The first copy reads tables in parallel, then follows the changes. Position and data are stored in the same transaction and another server takes over, as for MySQL |
| **FunDB to PostgreSQL** | FunDB answers as a publisher, so that a real PostgreSQL uses `CREATE SUBSCRIPTION`. Debezium should then work too |
| **Both ways** | with the origin marks of the protocol, to prevent loops |
| **Import** | `pg_dump` and `pg_restore`, and our faster parallel copy from a running server, which becomes replication if wanted |

* PostgreSQL's logical replication [does not copy DDL or large objects](https://www.postgresql.org/docs/19/logical-replication-restrictions.html). Sequences can be refreshed only from a version 19 publisher. That is a limit of PostgreSQL. The import tool can carry over the schema and sequences.
* `pg_dump` files add primary keys after the data, which would mean writing each table twice. The import has to read the keys first.
* Our change log has to keep old values of rows for `REPLICA IDENTITY FULL`.

## Versions

| | Released | Supported until |
|---|---|---|
| 19 | November 2026 | November 2031 |
| **18, first** | September 2025 | November 2030 |
| 17 | September 2024 | November 2029 |
| 16, 15 | | November 2028, 2027 |

([source](https://www.postgresql.org/support/versioning/)) Version 14 ended in November 2026.

Majors differ less than MySQL 8.0, 9.7 and MariaDB do. From 18 to 19, about 40 function names are new and about 30 are gone (measured). Visible changes include `json_array()` without rows, `ON CONFLICT DO SELECT` and `IGNORE NULLS`. 18 is first because the reference parser has no version 19 yet.

## Tests

**Regression suite** (measured, version 18): 237 files with 125,802 lines, and 136 isolation tests. The licence allows us to use and keep them.

Some of it cannot apply: about 2,400 lines have `EXPLAIN`, whose text shows PostgreSQL's own plans, and others test vacuum, storage pages or functions in C. Proposal:

* Count **statements**, not only files, and list each exclusion with its reason.
* Show two numbers: of everything, and of what applies.
* First targets are types, expressions, joins, aggregates, windows, `jsonb`, constraints, `MERGE`, `plpgsql` and isolation. Later: partitions, row-level security, publications.
* Compare with a real PostgreSQL 18 on generated queries, as we did for MySQL.

**Benchmarks:** pgbench, sysbench, HammerDB TPROC-C, sysbench-tpcc, TPC-H, TPC-DS and Stroppy, against PostgreSQL 18 on the same hardware. MySQL results must not become slower.

**Applications.** I suggest four that ask for different things:

| | Why |
|---|---|
| Forgejo or Gitea | simple, a good first one, and it also runs on MySQL for comparison |
| Keycloak | Java and Hibernate, many migrations, metadata queries |
| Discourse | Rails, made for PostgreSQL only, uses extensions |
| A PostGIS application | the spatial part, with real data and queries |

Also drivers and tools: psycopg, pgx, JDBC, node-postgres, Npgsql, psql, `pg_dump`, pgAdmin, Prisma, Django and SQLAlchemy.

## Stages

| | Result | Largest risk |
|---|---|---|
| 0 | Engine split; MySQL unchanged in tests and speed | conflicts with other work |
| 1 | A tenant that `psql` and drivers log in to (SCRAM, TLS, prepared statements, `COPY`); basic types; pgbench and sysbench with numbers | choosing operators and functions |
| 2 | Catalogs, schemas, sequences, DDL in transactions, `pg_dump` import; Forgejo runs; TPC-C | DDL in transactions |
| 3 | Arrays, `jsonb`, ranges, PL/pgSQL, triggers, partial and inverted indexes; Keycloak; regression numbers by area | amount of detail |
| 4 | **PostGIS** for the test application, with the spatial indexes; import of its data | size |
| 5 | Replication in, parallel copy, then replication out | |
| 6 | Extension waves 1 and 3; Discourse; TPC-H and TPC-DS | |
| 7 | Version 19, row-level security, partitions, the rest of the suite | |

Once stage 2 is done, 3 to 6 can partly run at the same time. MCP, skills, metrics, quotas, branches and documentation are extended in each stage.

**Effort.** I have no reliable estimate for the whole. For scale: FunDB's first commit was on 28 December, so all of it so far took five days of parallel work. PostgreSQL has more types, functions and catalogs than MySQL, but the engine and storage exist. Stages 0 and 1 will show the real pace, and I suggest deciding about the rest after them.

**Not planned for now:** Python and Perl functions, foreign data wrappers, physical replication, C extensions, tablespaces, large objects at first, Yugabyte or other flavors.

## Decisions

Answered on 1 January 2027:

1. **Own front end, own extensions.** We write the functions of well-known extensions again, and they can be switched on, off and configured. If people want to add others, we offer our own way to extend FunDB. PostgreSQL's C extensions will not run.
2. **PostGIS is needed early**, with a real application as the test.
3. **Long transactions:** the same default for all tenants, so off. Error messages and documentation have to say how to switch them on, because more PostgreSQL applications will meet the limit.
4. **Applications:** Forgejo, Keycloak, Discourse and the PostGIS application.
5. **Replication into FunDB first.**
6. **Version 18, then 19**, nothing older.

Development and tests run on a separate temporary machine.

## Go or Rust?

The same small programs written in both languages, with the same algorithms and the same FoundationDB C library (1 January 2027, 8 CPUs, averages; sources in `~/fundb-pg-ops/lang`). "CPU" is the CPU time of the program itself.

| | Go | Rust | Rust saves |
|---|---|---|---|
| Minimal MySQL server, point selects through FoundationDB, 64 connections: CPU per query | 87 µs | 62 µs | 29% |
| ... queries per second, with client and FoundationDB on the same machine | 29,700 | 33,500 | 13% more |
| Decode, filter and group a row, built as in FunDB: CPU, 1 thread | 98 ns | 84 ns | 14% |
| Parse and plan a statement (many small objects): CPU, 1 thread | 10.7 µs | 4.9 µs | 54% |
| ... 8 threads | 19.2 µs | 8.0 µs | 58% |

FunDB itself needs 219 µs for the same point select, 130 µs more than the minimal Go server. So its own work costs five times as much as the 25 µs between the languages.

What this could mean for FunDB, estimated from these results and its profile, not measured:

| | Code that the language affects | CPU that Rust might save |
|---|---|---|
| Point selects | 36%, and the calls to C | 15 to 25% |
| Read-write | 55% | 10 to 30% |
| Scan with grouping | 87% | 12 to 45%, more likely near the lower end |

FoundationDB's own processes would not change.

Two cheap improvements of the Go version brought nothing: one C call instead of several for each read (88 µs), and compiling FunDB with a profile (217 µs).

**Proposal: stay with Go**, and first reduce what FunDB does for each query.

## What 29 PostgreSQL tools really send (survey of 2027-01-01)

Measured on PostgreSQL 18: ~/fundb-tools/findings.md (PostgreSQL part), ranked list ~/fundb-tools/pg/wants.md, all statements ~/fundb-tools/results/pg/out/*.sql. Consequences for the order of the work:

1. Catalogs with stable OIDs, joined on oid in nearly every query (pg_class, pg_namespace, pg_attribute, pg_type, pg_index, pg_attrdef, pg_enum, pg_constraint), before information_schema.
2. Functions that print definitions, with PostgreSQL's exact text: pg_get_expr, format_type, pg_get_indexdef, pg_get_constraintdef, pg_get_viewdef, pg_get_triggerdef.
3. SQL of catalog queries: casts to regclass, = ANY(array), array_agg, ARRAY(SELECT), int2vector/oidvector, LATERAL, recursive CTE, regular expressions. The extended protocol from the start.
4. DDL inside transactions with full rollback, advisory locks, CREATE INDEX CONCURRENTLY.
5. pg_dump as a stage of its own: about 50 catalogs, LOCK TABLE, exported snapshots, COPY.
6. Logical replication with pgoutput, slots and publications, for Debezium; then statistics views for monitoring.

The statements are test material outside the repository; they come from tools with different licenses.
