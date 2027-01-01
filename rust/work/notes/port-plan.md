# Rest of the port, independent pieces (after the user's yes)
1. variables, SHOW, information_schema, performance_schema (drivers and tools need them; ~/fundb-tools/triage.md)
2. statement statistics, metrics, limits, credits (early: shows what the gain really is)
3. statistics of tables and optimizer
4. DDL: ALTER online, views, FKs, CHECKs, generated columns, partitions
5. functions: JSON, text, dates, spatial, REGEXP
6. engine: parallel ranges, window, recursive, lazy evaluation of CASE/OR/NULL
7. accounts, privileges, tenants
8. stored programs, triggers, events, JavaScript
9. store: split points, forked reader, online CREATE INDEX, locks across servers (TestPessimisticDeadlock)
10. then: binlog/replication, exports, LOAD DATA, full-text, vector, snapshots/branches, long/large transactions in SQL, MCP, packaging (rpath, malloc_trim)
Gaps in results known: both sides of operators are evaluated; DEFAULT (5) shown as '5'; SHOW INDEX cardinality NULL.
Go tests against Rust (262): 34 pass, 46 skip, 182 fail, nearly all unsupported features.

## After the port (user, 2027-01-01)
1. Full comparison with Go on the same FoundationDB 9.0.0 (f47553d): performance, CPU, memory, regression.
2. Then build the latest production 8.0.x (now 8.0.1) and run the complete regression on it; check API version (max 800), storage engine ssd-redwood-1, features used that only 9.0 has, upgrade/dump path, packages.
