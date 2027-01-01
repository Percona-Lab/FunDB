# FunDB documentation

These pages are also a [website](https://percona-lab.github.io/FunDB/).

| Document | For whom | Answers |
|---|---|---|
| [README](../README.md) | everyone | What works, what does not, how to try it, how fast it is |
| [Design](design.md) | everyone who wants the idea in ten minutes | Goals, decisions with their price, limits, what happens when something fails |
| [Deployment](deployment.md) | those who plan an installation | Diagrams from one machine to many, what can be connected, ports |
| [Comparison](compare.md) | those who choose | FunDB beside Vitess, TiDB, OceanBase, NDB Cluster, Galera and InnoDB Cluster |
| [Architecture](architecture.md) | those who judge or change the design | How a statement travels, how data is stored, how transactions, locks, the optimizer and parallel queries work |
| [Developer guide](development.md) | those who change the code | How to build, where things are, rules and recipes, tests, debugging |
| [Operations guide](operations.md) | those who run it | Installing, options, sizing, availability, monitoring, backup, upgrades, security, troubleshooting |
| [Replication](replication.md) | those who run it with MySQL | FunDB as a replica of MySQL or MariaDB, MySQL as a replica of FunDB, failover |
| [Compatibility modes](compatibility.md) | those who move an application to FunDB | MySQL 9.7, MySQL 8.0 or MariaDB: what the mode changes, how close each is |
| [Spatial data](spatial.md) | those who work with maps and places | Types, functions, reference systems and indexes, how MySQL and MariaDB differ, speed |
| [Additions from MariaDB](mariadb.md) | those who write applications | `RETURNING`, sequences, `CREATE OR REPLACE` and more that MySQL lacks |
| [AI agents](agents.md) | those who let agents work with FunDB | The MCP server with its tools and accounts, skills to install |
| [Benchmarks](../bench/README.md), [cluster comparison](../bench/cluster/README.md), [scaling, tenants and many connections](../bench/scaling/README.md) | those who compare | Measurements, how they were made, what limits speed |
| [Performance findings](performance.md) | those who make it faster | Where the time goes, what was tried, what FoundationDB could do better, which numbers are fixed and could adapt |
| [Regression suite](../test/regression/README.md), [suites of MySQL and MariaDB](../test/mtr/README.md) | those who test | What is tested, how to run it, what still differs |

**In a hurry?**

* Try it: [quick start](../README.md#quick-start)
* An error you do not understand: [troubleshooting](operations.md#troubleshooting)
* "Can it do X?": [what works](../README.md#what-works), [what differs](compatibility.md#what-differs-in-all-modes) and [limits](architecture.md#limits-and-where-they-come-from)
* Your first change: [recipes](development.md#recipes)
