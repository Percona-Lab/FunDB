package sql

import (
	"crypto/tls"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/memory"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// counterNames are the status variables that count something, in alphabetical
// order. Names of MySQL mean the same as there; those with Fundb are FunDB's own:
// statements that failed with a conflict (error 1213) or while waiting for a
// lock (1205), and those that ran again on their own after a conflict.
var counterNames = []string{
	"Com_alter_db", "Com_alter_event", "Com_alter_procedure", "Com_alter_function", "Com_alter_table", "Com_alter_user", "Com_analyze", "Com_begin", "Com_call_procedure",
	"Com_change_db", "Com_check", "Com_commit", "Com_create_db", "Com_create_event", "Com_create_function", "Com_create_index", "Com_create_procedure",
	"Com_create_role", "Com_create_table", "Com_create_trigger", "Com_create_user", "Com_create_view", "Com_dealloc_sql", "Com_delete",
	"Com_delete_multi", "Com_do", "Com_drop_db", "Com_drop_event", "Com_drop_function", "Com_drop_index", "Com_drop_procedure", "Com_drop_role",
	"Com_drop_table", "Com_drop_trigger", "Com_drop_user", "Com_drop_view", "Com_execute_sql", "Com_explain_other", "Com_flush", "Com_get_diagnostics",
	"Com_grant", "Com_insert", "Com_insert_select", "Com_kill", "Com_load", "Com_lock_tables", "Com_optimize", "Com_prepare_sql",
	"Com_release_savepoint", "Com_rename_table", "Com_repair", "Com_replace", "Com_replace_select", "Com_resignal", "Com_revoke",
	"Com_rollback", "Com_rollback_to_savepoint", "Com_savepoint", "Com_select", "Com_set_option", "Com_signal", "Com_stmt_execute",
	"Com_stmt_prepare", "Com_truncate", "Com_unlock_tables", "Com_update", "Com_update_multi",
	"Com_xa_commit", "Com_xa_end", "Com_xa_prepare", "Com_xa_recover", "Com_xa_rollback", "Com_xa_start",
	"Connections", "Fundb_conflicts", "Fundb_event_errors", "Fundb_events", "Fundb_fast_loads", "Fundb_lock_timeouts", "Fundb_retries", "Queries", "Questions", "Slow_queries",
}

var counterIndex = func() map[string]int {
	m := map[string]int{}
	for i, name := range counterNames {
		m[name] = i
	}
	return m
}()

var (
	countConnections  = counterIndex["Connections"]
	countConflicts    = counterIndex["Fundb_conflicts"]
	countEventErrors  = counterIndex["Fundb_event_errors"]
	countEvents       = counterIndex["Fundb_events"]
	countFastLoads    = counterIndex["Fundb_fast_loads"]
	countLockTimeouts = counterIndex["Fundb_lock_timeouts"]
	countRetries      = counterIndex["Fundb_retries"]
	countQueries      = counterIndex["Queries"]
	countQuestions    = counterIndex["Questions"]
	countExecute      = counterIndex["Com_stmt_execute"]
	countSlow         = counterIndex["Slow_queries"]
	countPrepare      = counterIndex["Com_stmt_prepare"]
)

// status is what SHOW GLOBAL STATUS tells about this server.
type status struct {
	started time.Time
	counts  [store.Parts][]atomic.Int64 // like counterNames
	most    atomic.Int64                // connections at the same time
}

func (g *Settings) status() *status {
	g.statusOnce.Do(func() {
		g.counters = &status{started: time.Now()}
		for i := range g.counters.counts {
			g.counters.counts[i] = make([]atomic.Int64, len(counterNames))
		}
	})
	return g.counters
}

func (g *status) count(i int) (n int64) {
	for _, part := range g.counts {
		n += part[i].Load()
	}
	return n
}

// EachStatus calls fn with the counters of this server.
func (g *Settings) EachStatus(fn func(name string, n int64)) {
	for i, name := range counterNames {
		fn(name, g.status().count(i))
	}
}

// Running returns how many statements run and since when the server does.
func (g *Settings) Running() (statements int64, since time.Time) {
	for _, s := range g.sessions.list() {
		if s.activity.Load() != nil {
			statements++
		}
	}
	return statements, g.status().started
}

// Start begins to count the server's uptime.
func (g *Settings) Start() { g.status() }

// CountConnection counts an attempt to connect.
func (s *Session) CountConnection() { s.global.status().counts[0][countConnections].Add(1) }

// count adds one to a status variable of the session and of the server.
func (s *Session) count(i int) {
	if s.counts == nil {
		s.counts = make([]int64, len(counterNames))
	}
	s.counts[i]++
	s.global.status().counts[s.id()%store.Parts][i].Add(1)
}

// countStatement counts a statement by its kind.
func (s *Session) countStatement(n ast.StmtNode) {
	s.count(countQueries)
	if i, known := counterIndex["Com_"+statementKind(n)]; known {
		s.count(i)
	}
}

// statementKind returns MySQL's name for a kind of statement, or nothing.
func statementKind(n ast.StmtNode) string {
	switch x := n.(type) {
	case *ast.SelectStmt, *ast.SetOprStmt:
		return "select"
	case *ast.InsertStmt:
		kind := "insert"
		if x.IsReplace {
			kind = "replace"
		}
		if x.Select != nil {
			kind += "_select"
		}
		return kind
	case *ast.LoadDataStmt:
		return "load"
	case *ast.UpdateStmt:
		if x.MultipleTable {
			return "update_multi"
		}
		return "update"
	case *ast.DeleteStmt:
		if x.IsMultiTable {
			return "delete_multi"
		}
		return "delete"
	case *ast.CommitStmt:
		return "commit"
	case *ast.RollbackStmt:
		if x.SavepointName != "" {
			return "rollback_to_savepoint"
		}
		return "rollback"
	case *ast.BeginStmt:
		return "begin"
	case *custom:
		return x.name
	case *ast.CallStmt:
		return "call_procedure"
	case *ast.SetStmt:
		return "set_option"
	case *ast.UseStmt:
		return "change_db"
	case *ast.SavepointStmt:
		return "savepoint"
	case *ast.ReleaseSavepointStmt:
		return "release_savepoint"
	case *ast.PrepareStmt:
		return "prepare_sql"
	case *ast.ExecuteStmt:
		return "execute_sql"
	case *ast.DeallocateStmt:
		return "dealloc_sql"
	case *ast.ExplainStmt:
		return "explain_other"
	case *ast.DoStmt:
		return "do"
	case *ast.KillStmt:
		return "kill"
	case *ast.FlushStmt:
		return "flush"
	case *ast.CreateTableStmt:
		return "create_table"
	case *ast.AlterTableStmt:
		return "alter_table"
	case *ast.DropTableStmt:
		if x.IsView {
			return "drop_view"
		}
		return "drop_table"
	case *ast.RenameTableStmt:
		return "rename_table"
	case *ast.TruncateTableStmt:
		return "truncate"
	case *ast.CreateIndexStmt:
		return "create_index"
	case *ast.DropIndexStmt:
		return "drop_index"
	case *ast.CreateDatabaseStmt:
		return "create_db"
	case *ast.AlterDatabaseStmt:
		return "alter_db"
	case *ast.DropDatabaseStmt:
		return "drop_db"
	case *ast.CreateViewStmt:
		return "create_view"
	}
	return ""
}

// customKind is statementKind for the first words of a statement that FunDB
// parses itself.
func customKind(verb, object string) string {
	verb = strings.ToLower(verb)
	switch verb {
	case "get":
		return "get_diagnostics"
	case "lock", "unlock":
		return verb + "_tables"
	case "set":
		return "set_option"
	case "xa":
		return "xa_" + object
	case "create", "drop", "alter":
		return verb + "_" + strings.ToLower(object)
	}
	return verb
}

// statusRows are the rows of SHOW STATUS.
func (s *Session) statusRows(global bool) (rows []store.Row) {
	g := s.global.status()
	add := func(name, value string) { rows = append(rows, listed(name, value)) }
	number := func(name string, n int64) { add(name, strconv.FormatInt(n, 10)) }
	for i, name := range counterNames {
		n := g.count(i)
		if !global && i != countConnections {
			n = 0
			if s.counts != nil {
				n = s.counts[i]
			}
		}
		number(name, n)
	}
	number("Max_used_connections", g.most.Load())
	var cipher, version string
	if s.tls != nil && !global {
		state := s.tls.ConnectionState()
		cipher, version = tls.CipherSuiteName(state.CipherSuite), strings.Replace(tls.VersionName(state.Version), "TLS ", "TLSv", 1)
	}
	add("Ssl_cipher", cipher)
	add("Ssl_version", version)
	number("Threads_connected", int64(s.global.sessions.size()))
	running, _ := s.global.Running()
	number("Threads_running", running)
	s.workRows(global, number)
	number("Uptime", int64(time.Since(g.started).Seconds()))
	if global {
		s.usageStatus(number)
		number("Fundb_memory_used", memory.Now().Used)
		number("Fundb_memory_failures", MemoryFailures())
		packed := store.PackingCounts()
		if s.maria() {
			number("Column_compressions", packed.Packed)
			number("Column_decompressions", packed.Unpacked)
		}
		number("Fundb_column_compressions", packed.Packed)
		number("Fundb_column_decompressions", packed.Unpacked)
		s.longStatus(number)
		s.largeStatus(number)
		s.preparedStatus(number)
	}
	scriptStatus(number)
	slices.SortFunc(rows, func(a, b store.Row) int { return strings.Compare(a[0].S, b[0].S) })
	return rows
}
