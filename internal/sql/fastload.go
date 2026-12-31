package sql

import (
	"errors"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// fastLoading is the setting that lets empty tables be filled with a store.Load.
const fastLoading = "fundb_fast_load"

// fastLoad is a table that the session is about to fill: with LOAD DATA, or with the
// statements between DISABLE KEYS and ENABLE KEYS that mysqldump writes. Rows go to load
// after the statement that has them.
type fastLoad struct {
	schema, name string
	id           int64
	load         *store.Load
	refused      bool // the table has to be filled in the ordinary way
	dump         bool // several statements fill it
	rows         []store.Row
}

// dumpStatement is how long the first INSERT of a dump is, at least, if the table is worth
// a load: the statement is not shorter than that unless all rows are in it.
const dumpStatement = 128 << 10

// expectDump is called for DISABLE KEYS. As in a dump, nothing is to be checked.
func (s *Session) expectDump(schema, name string) {
	if s.txn == nil && s.inner == nil && s.autocommit && s.isOn(fastLoading) && !s.isOn("unique_checks") && !s.isOn("foreign_key_checks") {
		s.fast = &fastLoad{schema: schema, name: name, dump: true}
	}
}

// plainInsert tells whether a statement only adds rows to the table of f.
func (f *fastLoad) plainInsert(s *Session, n ast.StmtNode) bool {
	x, isInsert := n.(*ast.InsertStmt)
	if !isInsert || x.IsReplace || x.IgnoreErr || len(x.OnDuplicate) > 0 || x.Select != nil || len(x.PartitionNames) > 0 || x.Table == nil {
		return false
	}
	t, isSource := x.Table.TableRefs.Left.(*ast.TableSource)
	if !isSource || x.Table.TableRefs.Right != nil {
		return false
	}
	at, isName := t.Source.(*ast.TableName)
	return isName && at.Name.O == f.name && (at.Schema.O == f.schema || at.Schema.O == "" && s.schema == f.schema)
}

// beforeStatement ends the load of a dump if st is not part of it.
func (s *Session) beforeStatement(st *statement) error {
	f := s.fast
	if f == nil || !f.dump || s.inner != nil {
		return nil
	}
	switch st.node.(type) {
	case *ast.SetStmt:
		return nil
	case *ast.SelectStmt:
		if !st.tables {
			return nil
		}
	case *ast.InsertStmt:
		if f.plainInsert(s, st.node) && s.txn == nil && s.autocommit && !s.isOn("unique_checks") && !s.isOn("foreign_key_checks") {
			return nil
		}
	}
	return s.endFast(true)
}

// endFast ends the load. With keep the table gets its rows.
func (s *Session) endFast(keep bool) error {
	f := s.fast
	s.fast = nil
	if f == nil || f.load == nil {
		return nil
	}
	if !keep {
		f.load.Abandon()
		return nil
	}
	if _, err := f.load.Finish(); err != nil {
		return toMySQL(err)
	}
	s.count(countFastLoads)
	return nil
}

// fastFor returns the load that is to get the rows of an INSERT, if there is one.
func (x *execution) fastFor(p *insertPlan, w *changer) (*fastLoad, error) {
	s := x.session
	f, t := s.fast, p.table
	if f == nil || f.refused || s.txn != nil || s.inner != nil || !strings.EqualFold(t.Name, f.name) || !strings.EqualFold(t.Schema, f.schema) {
		return nil, nil
	}
	fits := !w.active && !p.history && !p.ignore && !p.replace && p.update == nil && p.from == nil && p.returning == nil && x.measure == nil
	if f.rows = nil; f.load != nil {
		if !fits || t.ID != f.id {
			return nil, store.ErrTableChanged
		}
		return f, nil
	}
	if !fits || f.dump && len(s.received.Text()) < dumpStatement {
		return f.refuse()
	}
	var err error
	if f.load, err = s.db.BeginLoad(t, 0, s.unlogged); err != nil {
		return nil, err
	}
	if f.id = t.ID; f.load == nil {
		return f.refuse()
	}
	f.load.Charge = s.charge
	return f, nil
}

// refuse has the statements of a dump go on in the ordinary way. LOAD DATA has to begin
// again, as only a load may take the lines one after another.
func (f *fastLoad) refuse() (*fastLoad, error) {
	if f.refused = true; f.dump {
		return nil, nil
	}
	return nil, errors.New("the table cannot be loaded at once")
}

// stored hands the rows of a statement that has succeeded to the load.
func (s *Session) stored() error {
	f := s.fast
	if f == nil || f.load == nil || len(f.rows) == 0 {
		return nil
	}
	rows := f.rows
	f.rows = nil
	if err := f.load.Add(rows); err != nil {
		_ = s.endFast(false)
		return err
	}
	return nil
}

// loadsFast prepares a LOAD DATA that fills an empty table, if x may be one.
func (s *Session) loadsFast(insert *ast.InsertStmt) bool {
	if s.txn != nil || !s.autocommit || s.inner != nil || insert.IsReplace || insert.IgnoreErr || len(insert.PartitionNames) > 0 || !s.isOn(fastLoading) {
		return false
	}
	n := insert.Table.TableRefs.Left.(*ast.TableSource).Source.(*ast.TableName)
	s.fast = &fastLoad{schema: n.Schema.O, name: n.Name.O}
	if s.fast.schema == "" {
		s.fast.schema = s.schema
	}
	return true
}

func duplicateRows(e *store.DuplicateRowsError) error {
	return mysql.NewError(mysql.ER_DUP_ENTRY, "Duplicate entry for key '"+e.Table.Name+".PRIMARY': "+e.Error()+". Nothing has been stored")
}
