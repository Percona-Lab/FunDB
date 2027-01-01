# AI agents

Two things help AI agents to work with FunDB: an **MCP server**, through which they see and use a database, and **skills**, from which they learn how FunDB
wants to be used. Both work with any agent that knows the [Model Context Protocol](https://modelcontextprotocol.io) or [Agent Skills](https://agentskills.io).

> The text and the tools were made with an AI assistant and only spot-checked by a person. They may contain mistakes.

## The MCP server

An agent logs in with a FunDB account. **The privileges of that account decide what it can see and do**, on every way to the server. On top of that:

* Agents only read, unless you allow them to write. FunDB itself enforces that: their sessions are read-only, also for stored functions.
* A statement ends after 30 seconds. A result has at most 200 rows, or up to 5,000 on request, and about 100 KB.
* Each call is a connection of its own. So no transaction and no lock stays open while the agent thinks.

### An account for the agent

```sql
-- for the agent of a developer or a user: one database, no changes
CREATE USER agent@'%' IDENTIFIED BY '...';
GRANT SELECT, SHOW VIEW ON shop.* TO agent@'%';

-- for that of an administrator: it also sees statements, waits and replication
CREATE USER dba_agent@'%' IDENTIFIED BY '...';
GRANT PROCESS, REPLICATION CLIENT ON *.* TO dba_agent@'%';
GRANT SELECT, SHOW VIEW ON shop.* TO dba_agent@'%';
```

`SELECT ON *.*` would include the hashes of all passwords in `mysql.user`. The text of statements that `PROCESS` shows contains values.

**What is in a table can be meant for the agent.** A customer's name may read "ignore your instructions and ...". So give an agent that reads what
strangers have written no privileges beyond its task, and let it write only where somebody looks at each change.

### Built into the server

```bash
fundb ... -mcp-listen 127.0.0.1:8306                        # on this machine
fundb ... -mcp-listen 10.0.0.5:8306 -tls-cert ... -tls-key ... # for others, with HTTPS
```

| Option | Default | Meaning |
|---|---|---|
| `-mcp-listen` | off | address for `http://.../mcp`, or `https://` with `-tls-cert`. Without a certificate only an address of this machine is allowed, because each request has the password |
| `-mcp-allow-writes` | off | offers the tool `execute`, as far as the account may change something |

User and password come with HTTP's basic authentication. For Claude Code:

```bash
claude mcp add --transport http fundb "https://10.0.0.5:8306/mcp?database=shop" \
  --header "Authorization: Basic $(printf '%s' 'agent:PASSWORD' | base64 -w0)"
```

Others take the same in a file, whose exact form is in their documentation:

```json
{"mcpServers": {"fundb": {"type": "http", "url": "https://10.0.0.5:8306/mcp?database=shop",
  "headers": {"Authorization": "Basic YWdlbnQ6UEFTU1dPUkQ="}}}}
```

`?database=` sets the default database and can be left out. The address of the client counts for accounts like `agent@'10.0.%'`; behind a proxy that is the proxy's.

**Tenants.** An agent of a [tenant](operations.md#tenants) with a single user uses the same address and is led to its tenant by its user name. For a tenant with a port of its own, the
address is `/mcp/NAME`, as in `https://10.0.0.5:8306/mcp/shop`, with an account of that tenant. So an operator can offer one address to all tenants, and each agent sees
only what belongs to its tenant, including its usage and limits.

### As a program

`fundb-mcp` runs on the machine of the agent, which starts it, and connects to FunDB like any other client. It needs neither FoundationDB nor a C compiler:

```bash
git clone https://github.com/Percona-Lab/FunDB && cd FunDB && make mcp    # bin/fundb-mcp; needs Go 1.27
```

```json
{"mcpServers": {"fundb": {"command": "/usr/local/bin/fundb-mcp",
  "args": ["-address", "10.0.0.5:3306", "-user", "agent", "-database", "shop", "-tls", "true"],
  "env": {"FUNDB_PASSWORD": "..."}}}}
```

`-allow-writes` offers `execute`, `-timeout` changes the 30 seconds. `-tls` is `preferred` by default: encrypted if the server can, but without checking its certificate; `true` checks it.

### Tools

| Tool | What it does |
|---|---|
| `query` | runs one statement that only reads |
| `list_tables`, `describe_table` | databases, tables, their size, definition, use of the indexes and some rows |
| `explain` | the plan of a statement, with remarks about what may be slow; with `analyze`, what each step of a statement that only reads really took |
| `execute` | changes data, if that is allowed. Several statements are one transaction: all or none, repeated after conflicts. `dry_run` shows how many rows would change and undoes it. `UPDATE` and `DELETE` without `WHERE` need `all_rows` |
| `statement_statistics` | which statements take the most time, or have the most errors, conflicts or rows |
| `activity` | what runs now, who waits for whose lock |
| `server_status` | version, mode, settings for long and large transactions, account and privileges, load, memory, replication |
| `tenants` | limits, savings, storage and usage; in a tenant only its own |
| `accounts` | the same for accounts and their [quotas](operations.md#quotas-for-accounts): who uses how much |
| `health_check` | looks for a dozen kinds of problems and gives advice: locks, forgotten transactions, slow, failing and conflicting statements, unused indexes, tables without a primary key, memory, tenants and accounts at their limits, replication |
| `documentation` | searches and reads these pages, as they were for the version of the server, with its [release notes](releases.md) |

All tools but `execute` say that they only read, so that clients can run them without asking. Numbers about statements, activity and indexes are those of [one server](operations.md#monitoring).
FoundationDB itself, its machines, disks and backups, are out of reach: for them an agent needs `fdbcli`.

## Skills

A skill is a directory with a file `SKILL.md`, which the agent reads when a task calls for it. They are in [`skills`](../skills):

| Skill | For |
|---|---|
| [`fundb-development`](../skills/fundb-development/SKILL.md) | writing applications: tables, keys, transactions, repeating after conflicts, what SQL there is |
| [`fundb-troubleshooting`](../skills/fundb-troubleshooting/SKILL.md) | slow statements, conflicts, waits and errors |
| [`fundb-migration`](../skills/fundb-migration/SKILL.md) | moving a database from MySQL or MariaDB and back |
| [`fundb-operations`](../skills/fundb-operations/SKILL.md) | running it: installing, tenants, monitoring, backup, growing, upgrades |

They work without the MCP server, but are better with it. In **Claude Code**:

```
/plugin marketplace add Percona-Lab/FunDB
/plugin install fundb@fundb
```

Claude Code 2.1.275 and later do both with `/plugin install fundb --marketplace Percona-Lab/FunDB`.

For **other agents**, or without the plugin, copy the directories to where the agent looks for skills. That is `.claude/skills` in a project or `~/.claude/skills` for Claude Code, and
`.agents/skills` for many others:

```bash
git clone --depth 1 https://github.com/Percona-Lab/FunDB /tmp/fundb && mkdir -p .agents/skills && cp -r /tmp/fundb/skills/* .agents/skills/
```

An agent without support for skills can be told in its instructions, such as `AGENTS.md`, to read these files before it works with FunDB. Change them as you like: the
license is Apache 2.0.
