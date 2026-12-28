// Package sql parses, plans and executes MySQL statements.
package sql

import (
	"errors"
	"log/slog"
	"runtime/debug"
	"strings"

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

	prepared map[*stmt.PreparedStmt]*statement
}

// NewSession returns a session with MySQL's default settings.
func NewSession(db *store.DB) *Session {
	return &Session{db: db, parser: parser.New(), autocommit: true, prepared: map[*stmt.PreparedStmt]*statement{}}
}

// Attach gives the session its connection once the client is authenticated.
func (s *Session) Attach(c *server.Conn) { s.conn = c }

// Close abandons the open transaction, if any.
func (s *Session) Close() {
	if s.txn != nil {
		s.txn.Rollback()
		s.txn = nil
	}
}

// statement is a parsed statement and, for DML, its cached plan.
type statement struct {
	node    ast.StmtNode
	params  int
	schema  string
	catalog *store.Catalog
	plan    any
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
	st.params = numberParams(st.node)
	return st, nil
}

// planFor returns the statement's plan for catalog c.
func (st *statement) planFor(c *store.Catalog) (any, error) {
	if st.plan != nil && st.catalog == c {
		return st.plan, nil
	}
	p, err := (&planner{catalog: c, schema: st.schema}).plan(st.node)
	if err != nil {
		return nil, err
	}
	st.plan, st.catalog = p, c
	return p, nil
}

func isDML(n ast.StmtNode) bool {
	switch x := n.(type) {
	case *ast.SelectStmt:
		return x.From != nil
	case *ast.InsertStmt, *ast.UpdateStmt, *ast.DeleteStmt:
		return true
	}
	return false
}

func isRead(n ast.StmtNode) bool {
	_, read := n.(*ast.SelectStmt)
	return read
}

func (s *Session) execute(st *statement, args []store.Value, binary bool) (res *mysql.Result, err error) {
	defer func() {
		if r := recover(); r != nil {
			slog.Error("panic while executing a statement", "panic", r, "stack", string(debug.Stack()))
			s.endTxn(false)
			res, err = nil, mysql.NewError(mysql.ER_UNKNOWN_ERROR, "Internal error; see the server log")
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
	if s.txn == nil && !s.autocommit {
		if err := s.begin(); err != nil {
			return nil, err
		}
	}
	if s.txn != nil {
		res, err := s.runDML(s.txn, st, args, &ids, binary)
		var fe fdb.Error
		if errors.As(err, &fe) {
			s.endTxn(false) // the FoundationDB transaction is unusable now
		}
		return s.finish(res, &ids, err)
	}
	tx, err := s.db.Begin()
	if err != nil {
		return nil, toMySQL(err)
	}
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

func (s *Session) finish(res *mysql.Result, ids *autoIDs, err error) (*mysql.Result, error) {
	if err != nil {
		return nil, toMySQL(err)
	}
	if ids.allocated {
		s.lastInsertID = ids.first
	}
	return res, nil
}

func (s *Session) runDML(tx *store.Txn, st *statement, args []store.Value, ids *autoIDs, binary bool) (*mysql.Result, error) {
	// Send a primary key read right away, planned with the catalog of earlier
	// statements, and use it if that turns out to be current. This saves
	// waiting for the read version before sending the read.
	if c := s.db.CachedCatalog(); c != nil && isRead(st.node) {
		if p, err := st.planFor(c); err == nil {
			if sel := p.(*selectPlan); sel.direct() {
				if pk, err := sel.pointKey(args); err == nil && pk != nil {
					return s.pointSelect(tx, st, sel, c, pk, args, binary)
				}
			}
		}
	}
	c, err := tx.Catalog()
	if err != nil {
		return nil, err
	}
	p, err := st.planFor(c)
	if err != nil {
		return nil, err
	}
	switch p := p.(type) {
	case *selectPlan:
		return p.run(tx, args, s.serializable, binary)
	case *insertPlan:
		return p.run(s.db, tx, args, ids)
	case *updatePlan:
		return p.run(tx, args)
	default:
		return p.(*deletePlan).run(tx, args)
	}
}

func (s *Session) pointSelect(tx *store.Txn, st *statement, p *selectPlan, planned *store.Catalog, pk, args []store.Value, binary bool) (*mysql.Result, error) {
	read := tx.GetRow(p.table, pk, p.locking || s.serializable)
	c, err := tx.Catalog()
	if err != nil {
		return nil, err
	}
	if c != planned {
		read.Cancel()
		fresh, err := st.planFor(c)
		if err != nil {
			return nil, err
		}
		return fresh.(*selectPlan).run(tx, args, s.serializable, binary)
	}
	row, err := read.Wait()
	if err != nil {
		return nil, err
	}
	b := &resultBuilder{fields: p.fields, binary: binary}
	if row != nil {
		b.add(func(i int) store.Value { return row[p.columns[i]] })
	}
	return b.result(), nil
}

func (s *Session) begin() error {
	tx, err := s.db.Begin()
	if err != nil {
		return toMySQL(err)
	}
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
	if !commit {
		tx.Rollback()
		return nil
	}
	return toMySQL(tx.Commit())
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
		tx := s.txn
		if tx == nil {
			if tx, err = s.db.Begin(); err != nil {
				return 0, 0, nil, toMySQL(err)
			}
			defer tx.Rollback()
		}
		c, err := tx.Catalog()
		if err != nil {
			return 0, 0, nil, toMySQL(err)
		}
		p, err := st.planFor(c)
		if err != nil {
			return 0, 0, nil, err
		}
		if sel, isSelect := p.(*selectPlan); isSelect {
			fields = sel.fields
		}
	} else if sel, isSelect := st.node.(*ast.SelectStmt); isSelect {
		r, err := s.selectValues(sel, true)
		if err != nil {
			return 0, 0, nil, err
		}
		fields = r.Fields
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
