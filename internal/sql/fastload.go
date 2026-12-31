package sql

import (
	"cmp"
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
	ignore       bool // it is a LOAD DATA with IGNORE
	rows         []store.Row
}

// dumpStatement is how long the first INSERT of a dump is, at least, if the table is worth
// a load: the statement is not shorter than that unless all rows are in it.
const dumpStatement = 128 << 10

// maxTransaction is how much a transaction of FoundationDB can change.
const maxTransaction = 10_000_000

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

// dividable tells whether st may be stored in several transactions: it is an INSERT with
// autocommit that belongs to a dump, or for which fundb_bulk_load says so.
func (s *Session) dividable(st *statement, args []store.Value) bool {
	x, isInsert := st.node.(*ast.InsertStmt)
	return isInsert && len(x.Lists) > 1 && len(args) == 0 && s.txn == nil && s.autocommit && s.inner == nil &&
		(s.bulkLoad || s.fast != nil && s.fast.dump && s.fast.plainInsert(s, x))
}

// divided stores the rows of an INSERT that is too large for a transaction in two or more.
func (s *Session) divided(st *statement) (*mysql.Result, error) {
	x := *st.node.(*ast.InsertStmt)
	total, all, rows := ok(0, 0), len(x.Lists), x.Lists
	var notes []diagnostic
	for n := (len(rows) + 1) / 2; len(rows) > 0; {
		n = min(n, len(rows))
		x.Lists = rows[:n]
		s.diag = nil
		res, err := s.dml(&statement{node: &x, schema: st.schema, names: st.names, tables: true}, nil, false)
		if err != nil {
			if n > 1 && exceedsTransaction(err) {
				n = (n + 1) / 2
				continue
			}
			return nil, err
		}
		if total.AffectedRows += res.AffectedRows; total.InsertId == 0 {
			total.InsertId = res.InsertId
		}
		notes = append(notes, s.diag...)
		rows = rows[n:]
	}
	s.diag = notes
	return informed(total, insertedRows, all, 0), nil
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
	fits := !w.active && !p.history && p.ignore == f.ignore && !p.replace && p.update == nil && p.from == nil && p.returning == nil && x.measure == nil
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

// loadsFast prepares a LOAD DATA that fills an empty table. It returns nil if insert cannot
// be one.
//
// With IGNORE, which LOCAL implies, the first of several rows with the same key counts, and a
// load does not know which was the first. So that is only for files that one transaction
// cannot take.
func (s *Session) loadsFast(insert *ast.InsertStmt, parts loadParts) (*fastLoad, error) {
	// Whoever says after how many rows to commit wants to go on there after an error.
	if parts.rows > 0 || parts.seconds > 0 || s.txn != nil || !s.autocommit || s.inner != nil || insert.IsReplace || len(insert.PartitionNames) > 0 || !s.isOn(fastLoading) {
		return nil, nil
	}
	if insert.IgnoreErr {
		if parts.split {
			return nil, nil
		}
		if l, err := s.db.Long(); err != nil || l.Large {
			return nil, toMySQL(err)
		}
	}
	n := insert.Table.TableRefs.Left.(*ast.TableSource).Source.(*ast.TableName)
	return &fastLoad{schema: cmp.Or(n.Schema.O, s.schema), name: n.Name.O, ignore: insert.IgnoreErr}, nil
}

// exceedsTransaction tells whether err is that of a transaction with too many changes, or one
// that has taken too long.
func exceedsTransaction(err error) bool {
	var my *mysql.MyError
	return errors.As(toMySQL(err), &my) && (my.Code == mysql.ER_TRANS_CACHE_FULL || strings.Contains(my.Message, "5 second"))
}

func duplicateRows(e *store.DuplicateRowsError) error {
	return mysql.NewError(mysql.ER_DUP_ENTRY, "Duplicate entry for key '"+e.Table.Name+".PRIMARY': "+e.Error()+". Nothing has been stored")
}
