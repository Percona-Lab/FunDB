package sql

import (
	"cmp"
	"maps"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// tableLocks are those of LOCK TABLES. They exclude other sessions of the same
// server only.
type tableLocks struct {
	mu      sync.Mutex
	count   atomic.Int64
	held    map[[2]string]*tableLock
	changed chan struct{} // closed when locks are given up
}

type tableLock struct {
	writer  *Session
	readers map[*Session]bool
}

const tableLockTimeout = 50 * time.Second

// blocks tells whether another session keeps s from reading or writing.
func (l *tableLock) blocks(s *Session, write bool) bool {
	if l == nil {
		return false
	}
	if l.writer != nil && l.writer != s {
		return true
	}
	for r := range l.readers {
		if write && r != s {
			return true
		}
	}
	return false
}

// wait waits until none of the tables is locked by others and then calls take,
// if there is one, before anybody else can lock them.
func (l *tableLocks) wait(s *Session, tables map[[2]string]bool, take func()) (waited bool, err error) {
	timer := time.NewTimer(tableLockTimeout)
	defer timer.Stop()
	for {
		l.mu.Lock()
		free := true
		for t, write := range tables {
			if l.held[t].blocks(s, write) {
				free = false
			}
		}
		if free {
			if take != nil {
				take()
			}
			l.mu.Unlock()
			return waited, nil
		}
		if l.changed == nil {
			l.changed = make(chan struct{})
		}
		again := l.changed
		l.mu.Unlock()
		waited = true
		select {
		case <-again:
		case <-timer.C:
			return true, mysql.NewDefaultError(mysql.ER_LOCK_WAIT_TIMEOUT)
		}
	}
}

type lockedTable struct {
	schema, name, alias string
	write               bool
}

func (s *Session) lockTables(list []lockedTable) error {
	if err := s.endTxn(true); err != nil {
		return err
	}
	s.unlockTables()
	c, err := s.catalog()
	if err != nil {
		return err
	}
	want, aliases := map[[2]string]bool{}, map[string]bool{}
	for _, l := range list {
		if aliases[l.alias] {
			return mysql.NewDefaultError(mysql.ER_NONUNIQ_TABLE, l.alias)
		}
		aliases[l.alias] = true
		t := c.Table(l.schema, l.name)
		if a := s.accessIn(c); t == nil || !t.Temporary {
			if err := cmp.Or(a.needSchema(store.LockTables, l.schema), a.needTable(store.Select, l.schema, l.name)); err != nil {
				return err
			}
		}
		if t == nil {
			return mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, l.schema, l.name)
		}
		if !t.Temporary && t.View == nil {
			at := [2]string{l.schema, l.name}
			want[at] = want[at] || l.write
		}
		if t.View != nil {
			for _, n := range s.viewTables(c, t, nil) {
				want[n] = want[n] || l.write
			}
		}
	}
	l := &s.global.locks
	_, err = l.wait(s, want, func() {
		if l.held == nil {
			l.held = map[[2]string]*tableLock{}
		}
		for t, write := range want {
			if l.held[t] == nil {
				l.held[t] = &tableLock{readers: map[*Session]bool{}}
			}
			if write {
				l.held[t].writer = s
			} else {
				l.held[t].readers[s] = true
			}
		}
		l.count.Add(1)
	})
	if err == nil {
		s.locked = want
	}
	return err
}

func (s *Session) unlockTables() {
	if s.locked != nil {
		s.unlock(slices.Collect(maps.Keys(s.locked)))
	}
}

// unlock takes tables, such as dropped ones, off the list of LOCK TABLES. Without
// the last one the session is as after UNLOCK TABLES.
func (s *Session) unlock(tables [][2]string) {
	l := &s.global.locks
	l.mu.Lock()
	defer l.mu.Unlock()
	for _, t := range tables {
		if _, held := s.locked[t]; !held {
			continue
		}
		delete(s.locked, t)
		h := l.held[t]
		if delete(h.readers, s); h.writer == s {
			h.writer = nil
		}
		if h.writer == nil && len(h.readers) == 0 {
			delete(l.held, t)
		}
	}
	if len(s.locked) == 0 {
		l.count.Add(-1)
		s.locked = nil
	}
	if l.changed != nil {
		close(l.changed)
		l.changed = nil
	}
}

// renameLock keeps a table on the list of LOCK TABLES under its new name.
func (s *Session) renameLock(from, to [2]string) {
	if _, held := s.locked[from]; !held || from == to {
		return
	}
	l := &s.global.locks
	l.mu.Lock()
	defer l.mu.Unlock()
	s.locked[to], l.held[to] = s.locked[from], l.held[from]
	delete(s.locked, from)
	delete(l.held, from)
	if l.changed != nil {
		close(l.changed)
		l.changed = nil
	}
}

// checkLocks makes a statement respect the locks of LOCK TABLES. It returns
// store.ErrStale if it had to wait, as the data may be different now.
func (s *Session) checkLocks(st *statement, p plan) error {
	if s.locked == nil && s.global.locks.count.Load() == 0 {
		return nil
	}
	want := map[[2]string]bool{}
	for _, t := range st.uses {
		if !t.Temporary && t.View == nil {
			want[[2]string{t.Schema, t.Name}] = false
		}
	}
	for _, t := range changes(p) {
		if !t.Temporary {
			want[[2]string{t.Schema, t.Name}] = true
		}
	}
	if s.locked != nil {
		if s.inner != nil {
			return nil
		}
		for _, t := range st.uses {
			at := [2]string{t.Schema, t.Name}
			write, held := s.locked[at]
			switch {
			case t.Temporary || t.View != nil:
			case !held && !viewed(st):
				return mysql.NewError(mysql.ER_TABLE_NOT_LOCKED, "Table '"+t.Name+"' was not locked with LOCK TABLES")
			case held && want[at] && !write:
				return mysql.NewError(mysql.ER_TABLE_NOT_LOCKED_FOR_WRITE, "Table '"+t.Name+"' was locked with a READ lock and can't be updated")
			}
		}
		return nil
	}
	waited, err := s.global.locks.wait(s, want, nil)
	if err == nil && waited {
		err = store.ErrStale
	}
	return err
}

// viewTables returns the tables that a view reads.
func (s *Session) viewTables(c *store.Catalog, v *store.Table, out [][2]string) [][2]string {
	nodes, err := s.parseSQL(v.View.Query)
	if err != nil || len(nodes) != 1 {
		return out
	}
	f := &nameFinder{}
	nodes[0].Accept(f)
	for _, n := range f.names {
		schema := n.Schema.O
		if schema == "" {
			schema = v.View.Schema
		}
		if t := c.Table(schema, n.Name.O); t != nil && t.View != nil {
			out = s.viewTables(c, t, out)
		} else if t != nil && !t.Temporary {
			out = append(out, [2]string{schema, n.Name.O})
		}
	}
	return out
}

type nameFinder struct{ names []*ast.TableName }

func (f *nameFinder) Enter(n ast.Node) (ast.Node, bool) {
	if t, isTable := n.(*ast.TableName); isTable {
		f.names = append(f.names, t)
	}
	return n, false
}

func (f *nameFinder) Leave(n ast.Node) (ast.Node, bool) { return n, true }

// lockedOut checks that a DDL statement is possible after LOCK TABLES.
func (s *Session) lockedOut(n ast.Node) error {
	if s.locked == nil {
		return nil
	}
	forbidden := false
	switch x := n.(type) {
	case *custom:
		forbidden = x.ddl && (x.kind == store.Procedure || x.kind == store.Function || x.kind == "VIEW" || x.kind == eventKind)
	case *ast.CreateViewStmt, *ast.CreateDatabaseStmt, *ast.DropDatabaseStmt:
		forbidden = true
	case *ast.DropTableStmt:
		forbidden = x.IsView
	case *ast.CreateTableStmt:
		if x.TemporaryKeyword == ast.TemporaryNone {
			schema, name, err := s.tableName(x.Table)
			if err != nil {
				return err
			}
			return s.changeLocked(schema, name)
		}
	}
	if forbidden {
		return mysql.NewError(mysql.ER_LOCK_OR_ACTIVE_TRANSACTION, "Can't execute the given command because you have active locked tables or an active transaction")
	}
	return nil
}

// viewed reports whether the statement reads views, whose tables are locked
// along with them.
func viewed(st *statement) bool {
	for _, t := range st.uses {
		if t.View != nil {
			return true
		}
	}
	return false
}

// changeLocked checks that a DDL statement may change a table while the session
// has locked some.
func (s *Session) changeLocked(schema, name string) error {
	if s.locked == nil || strings.HasPrefix(name, unfinished) || s.temps.Table(schema, name) != nil {
		return nil
	}
	write, held := s.locked[[2]string{schema, name}]
	if !held {
		return mysql.NewError(mysql.ER_TABLE_NOT_LOCKED, "Table '"+name+"' was not locked with LOCK TABLES")
	}
	if !write {
		return mysql.NewError(mysql.ER_TABLE_NOT_LOCKED_FOR_WRITE, "Table '"+name+"' was locked with a READ lock and can't be updated")
	}
	return nil
}

type savepoint struct {
	name string
	mark store.Mark
}

func (s *Session) savepoint(name string) error {
	tx := s.txn
	if s.inner != nil {
		tx = s.inner.tx
	}
	if tx == nil {
		if s.autocommit {
			return nil // there is no transaction to go back in
		}
		if err := s.begin(); err != nil {
			return err
		}
		tx = s.txn
	}
	s.forgetSavepoint(name)
	s.savepoints = append(s.savepoints, savepoint{name, tx.Mark()})
	return nil
}

func (s *Session) findSavepoint(name string) int {
	for i, p := range s.savepoints {
		if strings.EqualFold(p.name, name) {
			return i
		}
	}
	return -1
}

func (s *Session) forgetSavepoint(name string) {
	if i := s.findSavepoint(name); i >= 0 {
		s.savepoints = append(s.savepoints[:i:i], s.savepoints[i+1:]...)
	}
}

func (s *Session) backTo(name string, release bool) error {
	i, tx := s.findSavepoint(name), s.txn
	if s.inner != nil {
		tx = s.inner.tx
	}
	if i < 0 || tx == nil {
		return mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, "SAVEPOINT", name)
	}
	if release {
		s.savepoints = s.savepoints[:i]
		return nil
	}
	if s.inner != nil {
		if err := tx.Inner(func() error { return tx.RollbackTo(s.savepoints[i].mark) }); err != nil {
			return err
		}
	} else if err := tx.RollbackTo(s.savepoints[i].mark); err != nil {
		s.endTxn(false)
		return toMySQL(err)
	}
	s.savepoints = s.savepoints[:i+1]
	return nil
}
