package agents

import (
	"context"
	"errors"
	"fmt"
	"strings"
)

type statementsIn struct {
	Order    string `json:"order_by,omitempty" jsonschema:"total_ms (default), avg_ms, p99_ms, max_ms, executions, errors, conflicts, retries, lock_wait_ms, rows_examined or throttled_ms"`
	Database string `json:"database,omitempty" jsonschema:"only statements that ran with this default database"`
	Like     string `json:"like,omitempty" jsonschema:"only texts that match this pattern of LIKE, such as %orders%"`
	Limit    int    `json:"limit,omitempty" jsonschema:"how many, 10 by default and at most 100"`
}

var orders = strings.Fields("total_ms avg_ms p99_ms max_ms executions errors conflicts retries lock_wait_ms rows_examined throttled_ms")

func (a *agent) statements(ctx context.Context, in statementsIn) (any, error) {
	order := "total_ms"
	if in.Order != "" {
		order = ""
		for _, o := range orders {
			if strings.EqualFold(o, in.Order) {
				order = o
			}
		}
		if order == "" {
			return nil, errors.New("order_by is one of " + strings.Join(orders, ", "))
		}
	}
	limit := in.Limit
	if limit <= 0 {
		limit = 10
	}
	s, err := a.open(ctx, "", false)
	if err != nil {
		return nil, err
	}
	defer s.end()
	t, err := s.read(ctx, 100, fmt.Sprintf(`SELECT SCHEMA_NAME AS database_name, DIGEST_TEXT AS statement, EXECUTIONS AS executions, TOTAL_MS AS total_ms, AVG_MS AS avg_ms, P50_MS AS p50_ms, P99_MS AS p99_ms, MAX_MS AS max_ms,
		NULLIF(LOCK_WAIT_MS, 0) AS lock_wait_ms, NULLIF(THROTTLED_MS, 0) AS throttled_ms, ROWS_EXAMINED AS rows_examined, ROWS_SENT AS rows_sent, ROWS_AFFECTED AS rows_affected, READ_REQUESTS AS read_requests,
		NULLIF(ERRORS, 0) AS errors, NULLIF(CONFLICTS, 0) AS conflicts, NULLIF(RETRIES, 0) AS retries, LAST_SEEN AS last_seen
		FROM information_schema.FUNDB_STATEMENTS WHERE (? = '' OR SCHEMA_NAME = ?) AND (? = '' OR DIGEST_TEXT LIKE ?) ORDER BY FUNDB_STATEMENTS.%s DESC LIMIT %d`, strings.ToUpper(order), min(limit, 100)),
		in.Database, in.Database, in.Like, in.Like)
	if err != nil {
		return nil, err
	}
	return map[string]any{"statements": t.maps(), "note": "since this server started, only what ran on this server"}, nil
}

type nothing struct{}

func (a *agent) activity(ctx context.Context, _ nothing) (any, error) {
	s, err := a.open(ctx, "", false)
	if err != nil {
		return nil, err
	}
	defer s.end()
	running, err := s.read(ctx, 100, `SELECT ID AS id, USER AS user, HOST AS host, DB AS database_name, TIME AS seconds, STATE AS state, LEFT(INFO, 1000) AS statement
		FROM information_schema.PROCESSLIST WHERE COMMAND <> 'Sleep' AND ID <> CONNECTION_ID() ORDER BY TIME DESC`)
	if err != nil {
		return nil, err
	}
	out := map[string]any{"running": running.maps()}
	if t, err := s.read(ctx, 1, "SELECT COUNT(*) FROM information_schema.PROCESSLIST WHERE COMMAND = 'Sleep'"); err == nil && len(t.Rows) > 0 {
		out["idle_connections"] = t.Rows[0][0]
	}
	if t, err := s.read(ctx, 100, "SELECT * FROM information_schema.FUNDB_LOCK_WAITS ORDER BY WAIT_MS DESC"); err != nil {
		out["lock_waits"] = "not known: " + err.Error()
	} else {
		out["lock_waits"] = t.maps()
	}
	out["note"] = "only connections to this server; without the privilege PROCESS only your own"
	return out, nil
}

// statusShown are the variables of SHOW GLOBAL STATUS that tell most.
const statusShown = `'Uptime','Questions','Slow_queries','Threads_connected','Threads_running','Com_select','Com_insert','Com_update','Com_delete','Com_commit','Com_rollback',
	'Fundb_conflicts','Fundb_retries','Fundb_lock_timeouts','Innodb_row_lock_waits','Innodb_row_lock_time_avg','Innodb_row_lock_current_waits','Innodb_rows_read'`

func (a *agent) status(ctx context.Context, _ nothing) (any, error) {
	s, err := a.open(ctx, "", false)
	if err != nil {
		return nil, err
	}
	defer s.end()
	t, err := s.read(ctx, 1, "SELECT VERSION() AS version, @@fundb_compatibility AS compatibility, @@fundb_lock_mode AS lock_mode, @@fundb_long_transactions AS long_transactions, @@fundb_large_transactions AS large_transactions, CURRENT_USER() AS account, @@transaction_isolation AS isolation, @@time_zone AS time_zone, NOW() AS time")
	if err != nil {
		return nil, err
	}
	out := map[string]any{"server": t.maps()[0], "agent_may_write": a.Writes}
	if t, err := s.read(ctx, 100, "SHOW GRANTS"); err == nil {
		var list []any
		for _, r := range t.Rows {
			text, _ := r[0].(string)
			list = append(list, short(text, 300)) // dynamic privileges are many
		}
		out["grants"] = list
	}
	if t, err := s.read(ctx, 500, "SHOW GLOBAL STATUS WHERE Variable_name IN ("+statusShown+") OR Variable_name RLIKE '^Fundb_(tenant|memory|long|large)_'"); err == nil {
		values := map[string]any{}
		for _, r := range t.Rows {
			if text, is := r[1].(string); is && text != "" {
				values[fmt.Sprint(r[0])] = text
			}
		}
		out["since_start_of_this_server"] = values
	}
	if t, err := s.read(ctx, 50, "SHOW REPLICA STATUS"); err == nil && len(t.Rows) > 0 {
		var list []map[string]any
		for _, r := range t.maps() {
			short := map[string]any{}
			for _, k := range strings.Fields("channel_name source_host source_port replica_io_running replica_sql_running seconds_behind_source last_io_error last_sql_error") {
				if v := r[k]; v != nil && v != "" {
					short[k] = v
				}
			}
			list = append(list, short)
		}
		out["replication_from"] = list
	}
	return out, nil
}

type tenantsIn struct {
	Name  string `json:"name,omitempty" jsonschema:"only this tenant"`
	Hours int    `json:"hours,omitempty" jsonschema:"add up the usage of so many hours, 24 by default"`
}

func (a *agent) tenants(ctx context.Context, in tenantsIn) (any, error) {
	s, err := a.open(ctx, "", false)
	if err != nil {
		return nil, err
	}
	defer s.end()
	list, err := s.read(ctx, 500, "SELECT * FROM information_schema.FUNDB_TENANTS WHERE ? = '' OR TENANT_NAME = ? ORDER BY TENANT_NAME", in.Name, in.Name)
	if err != nil {
		return nil, err
	}
	hours := in.Hours
	if hours <= 0 {
		hours = 24
	}
	used, err := s.read(ctx, 500, `SELECT TENANT_NAME AS tenant_name, SUM(REQUEST_UNITS) AS request_units, MAX(REQUEST_UNITS) AS request_units_in_busiest_hour, SUM(STATEMENTS) AS statements, SUM(ROWS_READ) AS rows_read,
		SUM(BYTES_READ) AS bytes_read, SUM(BYTES_WRITTEN) AS bytes_written, SUM(THROTTLED_MILLISECONDS) AS throttled_ms, MAX(STORAGE_BYTES) AS storage_bytes
		FROM information_schema.FUNDB_TENANT_USAGE WHERE (? = '' OR TENANT_NAME = ?) AND HOUR >= UTC_TIMESTAMP() - INTERVAL ? HOUR GROUP BY TENANT_ID, TENANT_NAME ORDER BY 2 DESC`, in.Name, in.Name, hours)
	if err != nil {
		return nil, err
	}
	out := map[string]any{"tenants": list.maps(), fmt.Sprintf("usage_of_%d_hours", hours): used.maps()}
	if len(list.Rows) == 0 {
		out["note"] = "there are no tenants, or the account may not see them, which needs all privileges of the operator's instance"
	}
	return out, nil
}

type accountsIn struct {
	User  string `json:"user,omitempty" jsonschema:"only accounts with this user name"`
	Hours int    `json:"hours,omitempty" jsonschema:"add up the usage of so many hours, 24 by default"`
}

func (a *agent) accounts(ctx context.Context, in accountsIn) (any, error) {
	s, err := a.open(ctx, "", false)
	if err != nil {
		return nil, err
	}
	defer s.end()
	list, err := s.read(ctx, 500, `SELECT USER AS user, HOST AS host, MAX_USER_CONNECTIONS AS max_user_connections, CONNECTIONS AS connections, MAX_REQUEST_UNITS AS max_request_units_per_second,
		BURST_REQUEST_UNITS AS burst_request_units, BURST_SECONDS AS burst_seconds, SAVED_REQUEST_UNITS AS saved_request_units FROM information_schema.FUNDB_ACCOUNTS WHERE ? = '' OR USER = ? ORDER BY USER, HOST`, in.User, in.User)
	if err != nil {
		return nil, err
	}
	hours := in.Hours
	if hours <= 0 {
		hours = 24
	}
	used, err := s.read(ctx, 500, `SELECT USER AS user, HOST AS host, SUM(REQUEST_UNITS) AS request_units, MAX(REQUEST_UNITS) AS request_units_in_busiest_hour, SUM(STATEMENTS) AS statements, SUM(ROWS_READ) AS rows_read,
		SUM(BYTES_READ) AS bytes_read, SUM(BYTES_WRITTEN) AS bytes_written, SUM(THROTTLED_MILLISECONDS) AS throttled_ms
		FROM information_schema.FUNDB_ACCOUNT_USAGE WHERE (? = '' OR USER = ?) AND HOUR >= UTC_TIMESTAMP() - INTERVAL ? HOUR GROUP BY USER, HOST ORDER BY 3 DESC`, in.User, in.User, hours)
	if err != nil {
		return nil, err
	}
	return map[string]any{"accounts": list.maps(), fmt.Sprintf("usage_of_%d_hours", hours): used.maps(),
		"note": "on all servers together. ALTER USER name REQUEST_UNITS n WITH MAX_USER_CONNECTIONS n changes limits, 0 is none"}, nil
}

// finding is what health_check returns.
type finding struct {
	Severity string           `json:"severity"` // problem, warning or hint
	What     string           `json:"what"`
	Advice   string           `json:"advice"`
	Details  []map[string]any `json:"details,omitempty"`
}

// checks are queries that return rows if something is wrong.
var checks = []struct{ severity, what, advice, query string }{
	{"problem", "Statements wait for row locks for more than a second",
		"Look at the blocking connection. If it has been idle for long, its client forgot to commit: end it with KILL blocking_id, and correct the application.",
		"SELECT * FROM information_schema.FUNDB_LOCK_WAITS WHERE WAIT_MS > 1000 ORDER BY WAIT_MS DESC LIMIT 10"},
	{"problem", "XA transactions have been prepared for more than 10 minutes, and neither committed nor rolled back",
		"Their row locks stay until then. Start the coordinator of the transactions again, so that it finishes them. If it is gone for good, find out from its log or from the other databases whether to commit, then run XA COMMIT xid or XA ROLLBACK xid.",
		"SELECT * FROM information_schema.FUNDB_PREPARED_TRANSACTIONS WHERE AGE_SECONDS > 600 ORDER BY PREPARED LIMIT 10"},
	{"warning", "Statements have been running for more than 30 seconds",
		"Explain them. KILL QUERY id ends one.",
		"SELECT ID AS id, USER AS user, DB AS database_name, TIME AS seconds, LEFT(INFO, 500) AS statement FROM information_schema.PROCESSLIST WHERE COMMAND <> 'Sleep' AND TIME > 30 ORDER BY TIME DESC LIMIT 10"},
	{"warning", "Statements read many more rows than they return or change",
		"Explain the sample. An index on the columns of WHERE and JOIN usually helps; make it with CREATE INDEX, which does not block writers. Large totals by design are fine.",
		`SELECT SCHEMA_NAME AS database_name, DIGEST_TEXT AS statement, EXECUTIONS AS executions, TOTAL_MS AS total_ms, AVG_MS AS avg_ms, ROWS_EXAMINED AS rows_examined, ROWS_SENT + ROWS_AFFECTED AS rows_used, SAMPLE_TEXT AS sample
		FROM information_schema.FUNDB_STATEMENTS WHERE ROWS_EXAMINED > 100000 AND ROWS_EXAMINED > 1000 * (ROWS_SENT + ROWS_AFFECTED + 1) AND EXECUTIONS > 1 ORDER BY TOTAL_MS DESC LIMIT 10`},
	{"warning", "Statements fail often with a conflict (error 1213)",
		"The application has to repeat the transaction. Fewer conflicts: change the busy row last, keep transactions short, avoid counters in one row, use fundb_lock_mode PESSIMISTIC with -peer-listen on all servers.",
		`SELECT SCHEMA_NAME AS database_name, DIGEST_TEXT AS statement, EXECUTIONS AS executions, CONFLICTS AS conflicts, RETRIES AS retries FROM information_schema.FUNDB_STATEMENTS
		WHERE CONFLICTS > 10 AND CONFLICTS > EXECUTIONS / 100 ORDER BY CONFLICTS DESC LIMIT 10`},
	{"hint", "Statements fail often with other errors",
		"Run the sample to see the error.",
		`SELECT SCHEMA_NAME AS database_name, DIGEST_TEXT AS statement, EXECUTIONS AS executions, ERRORS AS errors, SAMPLE_TEXT AS sample FROM information_schema.FUNDB_STATEMENTS
		WHERE ERRORS - CONFLICTS > 10 AND ERRORS - CONFLICTS > EXECUTIONS / 10 ORDER BY ERRORS DESC LIMIT 10`},
	{"hint", "Tables without a primary key",
		"FunDB then uses a hidden one. Rows cannot be found quickly and replicas cannot tell them apart well: ALTER TABLE ... ADD PRIMARY KEY.",
		`SELECT t.TABLE_SCHEMA AS database_name, t.TABLE_NAME AS table_name, t.TABLE_ROWS AS estimated_rows FROM information_schema.TABLES t LEFT JOIN information_schema.STATISTICS s
		ON s.TABLE_SCHEMA = t.TABLE_SCHEMA AND s.TABLE_NAME = t.TABLE_NAME AND s.INDEX_NAME = 'PRIMARY' WHERE t.TABLE_TYPE = 'BASE TABLE' AND s.INDEX_NAME IS NULL LIMIT 20`},
	{"hint", "Indexes that no statement has read since this server started, in tables that were changed",
		"They make every change slower. Ask all servers, and wait for a full week or month of work, before you drop one.",
		`SELECT u.OBJECT_SCHEMA AS database_name, u.OBJECT_NAME AS table_name, u.INDEX_NAME AS index_name FROM performance_schema.table_io_waits_summary_by_index_usage u
		JOIN performance_schema.table_io_waits_summary_by_table t ON t.OBJECT_SCHEMA = u.OBJECT_SCHEMA AND t.OBJECT_NAME = u.OBJECT_NAME
		JOIN information_schema.STATISTICS s ON s.TABLE_SCHEMA = u.OBJECT_SCHEMA AND s.TABLE_NAME = u.OBJECT_NAME AND s.INDEX_NAME = u.INDEX_NAME AND s.SEQ_IN_INDEX = 1
		WHERE u.COUNT_READ = 0 AND s.NON_UNIQUE = 1 AND t.COUNT_WRITE > 1000 LIMIT 20`},
	{"problem", "Tenants have used 80% of their storage or more",
		"When it is used up, INSERT and UPDATE fail with error 1114. The operator changes it with ALTER TENANT ... MAX_STORAGE.",
		"SELECT TENANT_NAME AS tenant_name, STORAGE_BYTES AS storage_bytes, MAX_STORAGE AS max_storage FROM information_schema.FUNDB_TENANTS WHERE STORAGE_BYTES > MAX_STORAGE * 0.8"},
	{"warning", "Snapshots were given up or have used 80% of their history or more",
		"A snapshot is given up with its branches when its history exceeds MAX_HISTORY. Raise it with ALTER SNAPSHOT ... MAX_HISTORY, or make a new snapshot and use RESET BRANCH ... TO SNAPSHOT.",
		"SELECT SNAPSHOT_NAME AS snapshot_name, TENANT_NAME AS tenant_name, STATE AS state, BRANCHES AS branches, HISTORY_BYTES AS history_bytes, MAX_HISTORY AS max_history FROM information_schema.FUNDB_SNAPSHOTS WHERE STATE = 'LOST' OR HISTORY_BYTES > MAX_HISTORY * 0.8"},
	{"warning", "Tenants waited for request units in the last hours",
		"Their statements are slowed down. Look for wasteful ones in the tenant, or raise REQUEST_UNITS with ALTER TENANT.",
		`SELECT TENANT_NAME AS tenant_name, SUM(THROTTLED_MILLISECONDS) AS throttled_ms, SUM(REQUEST_UNITS) AS request_units FROM information_schema.FUNDB_TENANT_USAGE WHERE HOUR >= UTC_TIMESTAMP() - INTERVAL 6 HOUR
		GROUP BY TENANT_ID, TENANT_NAME HAVING SUM(THROTTLED_MILLISECONDS) > 60000 ORDER BY 2 DESC LIMIT 20`},
	{"hint", "Accounts with a quota waited for request units in the last hours",
		"That is what the quota is for, if it is a job that may take longer. Otherwise look for wasteful statements of the account, or raise it with ALTER USER ... REQUEST_UNITS.",
		`SELECT u.USER AS user, u.HOST AS host, a.MAX_REQUEST_UNITS AS max_request_units_per_second, SUM(u.THROTTLED_MILLISECONDS) AS throttled_ms, SUM(u.REQUEST_UNITS) AS request_units
		FROM information_schema.FUNDB_ACCOUNT_USAGE u JOIN information_schema.FUNDB_ACCOUNTS a ON a.USER = u.USER AND a.HOST = u.HOST WHERE a.MAX_REQUEST_UNITS > 0 AND u.HOUR >= UTC_TIMESTAMP() - INTERVAL 6 HOUR
		GROUP BY u.USER, u.HOST, a.MAX_REQUEST_UNITS HAVING SUM(u.THROTTLED_MILLISECONDS) > 60000 ORDER BY 4 DESC LIMIT 20`},
	{"warning", "Statements failed because the memory of this server was used up",
		"Look for statements that sort, group or join many rows without an index, and for large transactions. Otherwise give the server more with -memory, or start another one.",
		"SELECT VARIABLE_VALUE AS failed_statements FROM performance_schema.global_status WHERE VARIABLE_NAME = 'Fundb_memory_failures' AND VARIABLE_VALUE > 0"},
}

func (a *agent) healthCheck(ctx context.Context, _ nothing) (any, error) {
	s, err := a.open(ctx, "", false)
	if err != nil {
		return nil, err
	}
	defer s.end()
	found, failed := []finding{}, map[string]string{}
	for _, c := range checks {
		t, err := s.read(ctx, 50, c.query)
		if err != nil {
			if ctx.Err() != nil {
				return nil, err
			}
			failed[c.what] = err.Error()
		} else if len(t.Rows) > 0 {
			found = append(found, finding{c.severity, c.what, c.advice, t.maps()})
		}
	}
	if t, err := s.read(ctx, 50, "SHOW REPLICA STATUS"); err != nil {
		failed["Replication from other servers"] = err.Error()
	} else {
		for _, r := range t.maps() {
			problem := fmt.Sprint(r["last_sql_error"], r["last_io_error"])
			if r["last_sql_error"] == nil && r["last_io_error"] == nil {
				problem = ""
			}
			lag := number(r["seconds_behind_source"])
			if strings.Trim(strings.ReplaceAll(problem, "<nil>", ""), " ") != "" {
				found = append(found, finding{"problem", fmt.Sprintf("Replication from %v has an error", r["source_host"]), "See documentation, page replication, \"When something fails\".",
					[]map[string]any{{"last_sql_error": r["last_sql_error"], "last_io_error": r["last_io_error"], "channel": r["channel_name"]}}})
			} else if lag > 60 {
				found = append(found, finding{"warning", fmt.Sprintf("Replication from %v is %.0f seconds behind", r["source_host"], lag), "Look whether it gets less. Large transactions of the source take time.", nil})
			}
		}
	}
	out := map[string]any{"findings": found, "checked": len(checks) + 1 - len(failed), "note": "Statistics are those of this server since its start. FoundationDB itself is not looked at: fdbcli --exec status tells about machines, copies and disks."}
	if len(failed) > 0 {
		out["not_checked"] = failed
	}
	return out, nil
}
