// Package sql parses, plans and executes MySQL statements.
package sql

import (
	"errors"
	"log/slog"
	"runtime/debug"
	"strings"
	"sync/atomic"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/server"
	"github.com/go-mysql-org/go-mysql/stmt"
	"github.com/pingcap/tidb/pkg/parser"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

const maxStatementRetries = 30

// Session is one client connection. It implements server.Handler; the
// protocol library calls it from a single goroutine.
type Session struct {
	db     *store.DB
	conn   *server.Conn // nil during the handshake
	parser *parser.Parser

	schema       string
	autocommit   bool
	serializable bool
	lastInsertID uint64
	txn          *store.Txn // open explicit transaction
	temps        *store.Temporaries
	userVars     map[string]store.Value
	// switches are settings that are kept but change nothing here.
	switches  map[string]int64
	global    *Settings
	bulkLoad  bool
	modes     *modes
	collation string // as SET NAMES gave it, for collation_connection only

	foundRows uint64 // for FOUND_ROWS()
	rowCount  int64  // for ROW_COUNT()

	prepared map[*stmt.PreparedStmt]*statement
}

// Settings are shared by all sessions of a server.
type Settings struct {
	// BulkLoad is the initial value of fundb_bulk_load in new sessions.
	BulkLoad atomic.Bool
}

// NewSession returns a session with MySQL's default settings.
func NewSession(db *store.DB, global *Settings) *Session {
	modes, err := parseModes(DefaultMode)
	if err != nil {
		panic(err)
	}
	return &Session{db: db, temps: db.Temporaries(), collation: collationName, global: global, modes: modes, bulkLoad: global.BulkLoad.Load(), parser: parser.New(), autocommit: true,
		prepared: map[*stmt.PreparedStmt]*statement{}, userVars: map[string]store.Value{},
		switches: map[string]int64{"foreign_key_checks": 1, "unique_checks": 1, "sql_notes": 1}}
}

// Attach gives the session its connection once the client is authenticated.
func (s *Session) Attach(c *server.Conn) { s.conn = c }

// Close abandons the open transaction, if any.
func (s *Session) Close() {
	if s.txn != nil {
		s.txn.Rollback()
		s.txn = nil
	}
	if err := s.temps.Close(); err != nil {
		slog.Warn("temporary tables were not removed", "error", err)
	}
}

// statement is a parsed statement and, for DML, its cached plan.
type statement struct {
	node   ast.StmtNode
	params int
	tables bool // it reads or changes tables
	schema string

	catalog *store.Catalog // what the plan was made for
	types   []typ
	plan    plan
}

func (s *Session) parse(query string) (*statement, error) {
	nodes, _, err := s.parser.ParseSQL(query)
	if err != nil {
		return nil, mysql.NewError(mysql.ER_PARSE_ERROR, "You have an error in your SQL syntax; "+err.Error())
	}
	switch len(nodes) {
	case 0:
		return nil, mysql.NewDefaultError(mysql.ER_EMPTY_QUERY)
	case 1:
	default:
		return nil, unsupported("several statements in one query")
	}
	st := &statement{node: nodes[0], schema: s.schema}
	st.params, st.tables = inspect(st.node)
	return st, nil
}

// planFor returns the statement's plan for catalog c and parameters args,
// which are nil while the statement is being prepared.
func (s *Session) planFor(st *statement, c *store.Catalog, args []store.Value) (plan, error) {
	current := st.plan != nil && st.catalog == c && len(st.types) == len(args)
	for i, a := range args {
		current = current && (a.IsNull() || a.K == st.types[i].kind && int(a.Scale) == st.types[i].scale)
	}
	if current {
		return st.plan, nil
	}
	types := make([]typ, len(args))
	for i, a := range args {
		if types[i] = typeOf(a); a.IsNull() && len(st.types) == len(args) {
			types[i] = st.types[i] // a NULL fits whatever was there before
		}
		types[i].notNull = false
	}
	p, err := (&planner{session: s, catalog: c, schema: st.schema, params: types}).plan(st.node)
	if err != nil {
		return nil, err
	}
	st.plan, st.catalog, st.types = p, c, types
	return p, nil
}

func isDML(n ast.StmtNode) bool {
	switch n.(type) {
	case *ast.SelectStmt, *ast.SetOprStmt, *ast.InsertStmt, *ast.UpdateStmt, *ast.DeleteStmt:
		return true
	}
	return false
}

func (s *Session) execute(st *statement, args []store.Value, binary bool) (res *mysql.Result, err error) {
	defer func() {
		if r := recover(); r != nil {
			slog.Error("panic while executing a statement", "panic", r, "stack", string(debug.Stack()))
			s.endTxn(false)
			res, err = nil, mysql.NewError(mysql.ER_UNKNOWN_ERROR, "Internal error; see the server log")
		}
	}()
	defer func() {
		if s.rowCount = -1; err == nil && res != nil && (res.Resultset == nil || len(res.Fields) == 0) {
			s.rowCount = int64(res.AffectedRows)
		}
	}()
	if isDML(st.node) {
		return s.dml(st, args, binary)
	}
	if len(args) > 0 {
		return nil, unsupported("parameters in this statement")
	}
	return s.other(st.node, binary)
}

// dml runs a statement in the open transaction, or in one of its own that is
// retried when it conflicts with others.
func (s *Session) dml(st *statement, args []store.Value, binary bool) (*mysql.Result, error) {
	var ids autoIDs
	if !st.tables { // such as SELECT @@version
		p, err := s.planFor(st, &store.Catalog{}, args)
		if err != nil {
			return nil, err
		}
		x := s.execution(nil, args)
		res, _, err := p.run(x, &ids, binary)
		if err == nil {
			s.foundRows = x.found
		}
		return res, toMySQL(err)
	}
	if s.txn == nil && !s.autocommit {
		if err := s.begin(); err != nil {
			return nil, err
		}
	}
	if s.txn != nil {
		if err := s.splitBulkLoad(); err != nil {
			return nil, err
		}
		res, err := s.runDML(s.txn, st, args, &ids, binary)
		var fe fdb.Error
		if errors.As(err, &fe) {
			s.endTxn(false) // the FoundationDB transaction is unusable now
		}
		if err == nil {
			err = s.splitBulkLoad()
		}
		return s.finish(res, &ids, err)
	}
	tx, err := s.db.Begin()
	if err != nil {
		return nil, toMySQL(err)
	}
	defer tx.Close()
	for try := 1; ; try++ {
		res, err := s.runDML(tx, st, args, &ids, binary)
		if err == nil {
			err = tx.Commit()
		}
		var fe fdb.Error
		if err == nil || !errors.As(err, &fe) || !retryable(fe) || try == maxStatementRetries ||
			// A statement too slow for the 5 second limit will not get faster.
			fe.Code == store.ErrTransactionTooOld && try >= 3 {
			return s.finish(res, &ids, err)
		}
		if tx.Retry(fe) != nil {
			return nil, toMySQL(err)
		}
	}
}

// splitBulkLoad continues in a new transaction if the session is loading data
// and the current one is getting too large or too old.
func (s *Session) splitBulkLoad() error {
	if !s.bulkLoad || !s.txn.Spent() {
		return nil
	}
	if err := s.endTxn(true); err != nil {
		return err
	}
	return s.begin()
}

func (s *Session) finish(res *mysql.Result, ids *autoIDs, err error) (*mysql.Result, error) {
	if err != nil {
		return nil, toMySQL(err)
	}
	if ids.count > 0 && !ids.hidden && !ids.unused {
		s.lastInsertID = ids.first
	}
	return res, nil
}

func (s *Session) execution(tx *store.Txn, args []store.Value) *execution {
	return &execution{session: s, tx: tx, args: args, now: time.Now().UTC(), locking: s.serializable}
}

// runDML runs a statement in tx. It starts with the catalog of earlier
// statements, whose check arrives along with the first data that is read, and
// starts over in the rare case that a DDL statement has changed the catalog.
func (s *Session) runDML(tx *store.Txn, st *statement, args []store.Value, ids *autoIDs, binary bool) (*mysql.Result, error) {
	c := s.temps.View(s.db.CachedCatalog())
	if _, inserts := st.node.(*ast.InsertStmt); inserts || c == nil {
		// Allocating ids is a write of its own and needs the right table.
		var err error
		if c, err = tx.Catalog(); err != nil {
			return nil, err
		}
		c = s.temps.View(c)
	}
	for {
		var res *mysql.Result
		var writes *store.Batch
		p, err := s.planFor(st, c, args)
		if err == nil {
			x := s.execution(tx, args)
			if res, writes, err = p.run(x, ids, binary); writes == nil && err == nil {
				s.foundRows = x.found
			}
		}
		if errors.Is(err, store.ErrStale) {
			if err = tx.Refresh(); err != nil {
				return nil, err
			}
			continue
		}
		current, checkErr := tx.Catalog()
		if checkErr != nil {
			return nil, checkErr
		}
		if current = s.temps.View(current); current != c {
			c = current
			tx.ForgetReads()
			continue
		}
		if err := tx.KeepReads(); err != nil {
			return nil, err
		}
		if err == nil && writes != nil {
			writes.Apply()
		}
		return res, err
	}
}

func (s *Session) begin() error {
	tx, err := s.db.Begin()
	if err != nil {
		return toMySQL(err)
	}
	tx.Several()
	s.txn = tx
	s.conn.SetInTransaction()
	return nil
}

// endTxn finishes the open transaction, if there is one.
func (s *Session) endTxn(commit bool) error {
	tx := s.txn
	if tx == nil {
		return nil
	}
	s.txn = nil
	s.conn.ClearInTransaction()
	defer tx.Close()
	if !commit {
		tx.Rollback()
		return toMySQL(s.temps.Clean())
	}
	if err := tx.Commit(); err != nil {
		return toMySQL(err)
	}
	return toMySQL(s.temps.Clean())
}

// UseDB implements server.Handler.
func (s *Session) UseDB(name string) error {
	tx, err := s.db.Begin()
	if err != nil {
		return toMySQL(err)
	}
	defer tx.Rollback()
	c, err := tx.Catalog()
	if err != nil {
		return toMySQL(err)
	}
	if c.Schemas[name] == nil && !strings.EqualFold(name, "information_schema") {
		return mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, name)
	}
	s.schema = name
	return nil
}

// HandleQuery implements server.Handler.
func (s *Session) HandleQuery(query string) (*mysql.Result, error) {
	st, err := s.parse(query)
	if err != nil {
		return nil, err
	}
	if st.params > 0 {
		return nil, mysql.NewError(mysql.ER_PARSE_ERROR, "You have an error in your SQL syntax; unexpected '?'")
	}
	return s.execute(st, nil, false)
}

// HandleStmtPrepare implements server.Handler.
func (s *Session) HandleStmtPrepare(query string) (int, int, any, error) {
	// The protocol library reuses the packet buffer, and the parsed statement
	// refers to its text.
	st, err := s.parse(strings.Clone(query))
	if err != nil {
		return 0, 0, nil, err
	}
	h := &stmt.PreparedStmt{Params: st.params}
	var fields []*mysql.Field
	if isDML(st.node) {
		c := &store.Catalog{}
		if st.tables {
			tx := s.txn
			if tx == nil {
				if tx, err = s.db.Begin(); err != nil {
					return 0, 0, nil, toMySQL(err)
				}
				defer tx.Rollback()
			}
			if c, err = tx.Catalog(); err != nil {
				return 0, 0, nil, toMySQL(err)
			}
			c = s.temps.View(c)
		}
		p, err := s.planFor(st, c, nil)
		if err != nil {
			return 0, 0, nil, err
		}
		if sel, isSelect := p.(*selectPlan); isSelect {
			fields = sel.fields
		}
	}
	for _, f := range fields {
		h.RawColumnFields = append(h.RawColumnFields, f.Data)
	}
	s.prepared[h] = st
	return st.params, len(fields), h, nil
}

// HandleStmtExecute implements server.Handler.
func (s *Session) HandleStmtExecute(context any, _ string, params []any) (*mysql.Result, error) {
	st := s.prepared[context.(*stmt.PreparedStmt)]
	args := make([]store.Value, len(params))
	for i, p := range params {
		v, err := fromArg(p)
		if err != nil {
			return nil, err
		}
		args[i] = v
	}
	return s.execute(st, args, true)
}

// HandleStmtClose implements server.Handler.
func (s *Session) HandleStmtClose(context any) error {
	if h, isPrepared := context.(*stmt.PreparedStmt); isPrepared {
		delete(s.prepared, h)
	}
	return nil
}

// HandleFieldList implements server.Handler.
func (s *Session) HandleFieldList(string, string) ([]*mysql.Field, error) {
	return nil, unsupported("COM_FIELD_LIST")
}

// HandleOtherCommand implements server.Handler.
func (s *Session) HandleOtherCommand(cmd byte, _ []byte) error {
	if cmd == mysql.COM_SET_OPTION {
		return unsupported("multiple statements")
	}
	return mysql.NewDefaultError(mysql.ER_UNKNOWN_COM_ERROR)
}
