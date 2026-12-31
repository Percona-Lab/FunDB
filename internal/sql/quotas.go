package sql

import (
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// A statement needs request units of the account that has logged in and of the tenant that
// it belongs to. Either can be used up, and then it waits. Stored programs and views use
// those of the account that called them, whoever their DEFINER is.

// charge has the transaction count for the statement and the account.
func (s *Session) charge(tx *store.Txn) {
	tx.Work, tx.Session = &s.work, s.id()
	if m := s.login.Meter; m != nil {
		tx.Account = &m.Usage
	}
	if x := s.event; x != nil {
		tx.Fence = func(t *store.Txn) error { return t.HoldEvent(x) }
	}
}

// allowances are those that the statements of the session need units from, the one of the
// account first.
func (s *Session) allowances() (list []*store.Allowance) {
	if m := s.login.Meter; m != nil {
		list = append(list, &m.Allowance)
	}
	if m := s.global.Meter; m != nil {
		list = append(list, &m.Allowance)
	}
	return list
}

// waited counts time without units.
func (s *Session) waited(t time.Duration) {
	s.db.CountWait(t)
	if m := s.login.Meter; m != nil {
		m.Usage.Wait(t)
	}
}

const askAgain = 5 * time.Millisecond

// metered applies the limits of the account and the tenant before a statement of a client
// begins.
func (s *Session) metered(node ast.StmtNode) error {
	s.db.CountStatement()
	if m := s.login.Meter; m != nil {
		m.Usage.Statements.Add(1)
		if c := s.db.CachedCatalog(); c != nil && c != s.quotasOf {
			s.quotasOf = c
			if a := c.Account(m.Name); a != nil {
				m.SetLimits(a.Limits)
			}
		}
	}
	if s.txn == nil { // an open transaction has locks and little time
		var begin time.Time
		for _, a := range s.allowances() {
			for !a.Admit() {
				if begin.IsZero() {
					begin = time.Now()
					defer func() { s.throttled = time.Since(begin); s.waited(s.throttled) }()
				}
				if err := s.interrupted(); err != nil {
					return err
				}
				time.Sleep(askAgain)
			}
		}
	}
	if m := s.global.Meter; m != nil && m.Full() {
		switch node.(type) {
		case *ast.InsertStmt, *ast.UpdateStmt, *ast.CreateTableStmt, *ast.CreateIndexStmt, *ast.AlterTableStmt, *ast.LoadDataStmt:
			return mysql.NewError(erTableFull, "The limit of this tenant's storage is reached. DELETE, DROP and TRUNCATE make space")
		}
	}
	return nil
}

// pace returns what holds back a query under way that has used up the units. That is only
// for those that hold no locks and have the time: the others have to end within 5 seconds.
func (s *Session) pace(tx *store.Txn, node ast.StmtNode) func() {
	switch x := node.(type) {
	case *ast.SelectStmt:
		if x.LockInfo != nil {
			return nil
		}
	case *ast.SetOprStmt:
	default:
		return nil
	}
	list := s.allowances()
	if len(list) == 0 {
		return nil
	}
	var waiting atomic.Bool // several goroutines may do so at the same time, which counts once
	return func() {
		for _, a := range list {
			if a.Limits().Units == 0 || !a.Spent() || !tx.Lasts() {
				continue
			}
			if begin := time.Now(); waiting.CompareAndSwap(false, true) {
				defer func() { waiting.Store(false); s.waited(time.Since(begin)) }()
			}
			for a.Spent() && s.interrupted() == nil {
				time.Sleep(askAgain)
			}
		}
	}
}

// limitText is what CREATE USER says about the limits that MySQL has too.
func limitText(a *store.Account) string {
	if a.Limits.Connections == 0 {
		return ""
	}
	return " WITH MAX_USER_CONNECTIONS " + itoa(a.Limits.Connections)
}

// quotaText is what it says about those that only FunDB has.
func quotaText(a *store.Account) string {
	l := a.Limits
	if l.Units == 0 {
		return ""
	}
	return " " + ownComment + " REQUEST_UNITS " + itoa(int(l.Units)) + " BURST_REQUEST_UNITS " + itoa(int(l.Burst())) + " BURST_SECONDS " + itoa(int(l.BurstSeconds)) + " */"
}

// seenAccount returns whose usage the session may see: nil for that of all accounts.
func (s *Session) seenAccount() (*store.AccountName, error) {
	a, err := s.rights()
	if err != nil {
		return nil, err
	}
	if a.global()&(store.CreateUser|store.Process) != 0 {
		return nil, nil
	}
	return &s.login.Account, nil
}

const usageColumns = "REQUEST_UNITS# STATEMENTS# READ_REQUESTS# ROWS_READ# BYTES_READ# WRITE_TRANSACTIONS# BYTES_WRITTEN# THROTTLED_MILLISECONDS#"

func usageValues(counts []int64) (row []any) {
	row = append(row, (counts[0]+500)/1000)
	for _, n := range counts[1:] {
		row = append(row, n)
	}
	return row
}

// accountList is information_schema.FUNDB_ACCOUNTS.
func (s *Session) accountList() (*listing, error) {
	only, err := s.seenAccount()
	if err != nil {
		return nil, err
	}
	list, err := s.db.AccountReports(only)
	if err != nil {
		return nil, toMySQL(err)
	}
	var rows []store.Row
	for _, x := range list {
		row := []any{x.Name.User, x.Name.Host, limitValue(int64(x.Limits.Connections)), x.Connections}
		if l := x.Limits; l.Units > 0 {
			row = append(row, l.Units, l.Burst(), l.BurstSeconds, x.Saved)
		} else {
			row = append(row, nil, nil, nil, nil)
		}
		rows = append(rows, listed(append(row, usageValues(x.Totals)...)...))
	}
	return fixed("USER HOST MAX_USER_CONNECTIONS# CONNECTIONS# MAX_REQUEST_UNITS# BURST_REQUEST_UNITS# BURST_SECONDS# SAVED_REQUEST_UNITS# "+usageColumns, rows), nil
}

// accountUsage is information_schema.FUNDB_ACCOUNT_USAGE.
func (s *Session) accountUsage() (*listing, error) {
	only, err := s.seenAccount()
	if err != nil {
		return nil, err
	}
	list, err := s.db.AccountUsage(only)
	if err != nil {
		return nil, toMySQL(err)
	}
	var rows []store.Row
	for _, x := range list {
		rows = append(rows, listed(append([]any{x.Name.User, x.Name.Host, x.Hour.Format(time.DateTime)}, usageValues(x.Counts)...)...))
	}
	return fixed("USER HOST HOUR "+usageColumns, rows), nil
}
