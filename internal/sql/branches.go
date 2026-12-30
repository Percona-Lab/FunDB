package sql

import (
	"errors"
	"fmt"
	"log/slog"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Snapshots and branches are managed in the operator's instance:
//
//	CREATE SNAPSHOT [IF NOT EXISTS] name [OF TENANT tenant] [MAX_HISTORY n] [EXPIRE time]
//	ALTER SNAPSHOT name [OF TENANT tenant] [MAX_HISTORY n] [EXPIRE time]
//	DROP SNAPSHOT [IF EXISTS] name [OF TENANT tenant]
//	SHOW SNAPSHOTS
//	CREATE BRANCH [IF NOT EXISTS] name [FROM SNAPSHOT snapshot] [OF TENANT tenant] [MAX_HISTORY n] [EXPIRE time] [RUN 'statements'] [option of CREATE TENANT] ...
//	ALTER BRANCH {name | DEFAULT} [EXPIRE time] [MAX_HISTORY n] [option of ALTER TENANT] ...
//	RESET BRANCH name [TO SNAPSHOT snapshot | TO NOW]
//	PROMOTE BRANCH name [MAX_SLOWDOWN {percent | ANY}]
//	DROP BRANCH [IF EXISTS] name
//	SHOW BRANCHES
//	SHOW BRANCH DEFAULT
//
//	time: {n {MINUTE | HOUR | DAY | WEEK} | NEVER}
//
// A branch is a tenant, so ALTER TENANT and DROP TENANT are good for it too. If
// CREATE BRANCH names neither an ADMIN nor a USER, the accounts of the snapshot can
// log in at the branch's port.

// branchChange is what the statements ask for.
type branchChange struct {
	tenantChange
	snapshot, of string
	now          bool
	lifetime     *time.Duration // 0 for ever
	maxHistory   *int64
	script       string
}

var timeUnits = map[string]time.Duration{"MINUTE": time.Minute, "HOUR": time.Hour, "DAY": 24 * time.Hour, "WEEK": 7 * 24 * time.Hour}

// lifetime reads what follows EXPIRE.
func (p *spParser) lifetime() *time.Duration {
	d := time.Duration(0)
	if p.accept("NEVER") {
		return &d
	}
	n := p.amount()
	for word, unit := range timeUnits {
		if p.accept(word) || p.accept(word+"S") {
			if n < 1 || n > int64(100*365*24*time.Hour/unit) {
				p.failWith(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to EXPIRE")
			}
			d = time.Duration(n) * unit
			return &d
		}
	}
	p.syntax()
	return nil
}

func (p *spParser) branch(t token) *custom {
	snapshot := false
	switch {
	case t.is("SHOW") && p.accept("SNAPSHOTS"):
		return p.lists((*Session).snapshotList)
	case t.is("SHOW") && p.accept("BRANCHES"):
		return p.lists((*Session).branchList)
	case t.is("SHOW") && p.accept("BRANCH", "DEFAULT"):
		return p.lists((*Session).branchDefaults)
	case t.is("PROMOTE") && p.accept("BRANCH"):
		name := p.shortName()
		var slowdown *int
		if p.accept("MAX_SLOWDOWN", "ANY") {
			n := store.AnySlowdown
			slowdown = &n
		} else if p.accept("MAX_SLOWDOWN") {
			n := int(p.amount())
			if slowdown = &n; n < 1 || n > 1000 {
				p.failWith(mysql.ER_WRONG_ARGUMENTS, "MAX_SLOWDOWN is a percentage from 1 to 1000, or ANY")
			}
		}
		p.end()
		return operatorStatement(func(s *Session) error { return s.promoteBranch(name, slowdown) })
	case !t.isOne("CREATE", "ALTER", "DROP", "RESET"):
		return nil
	case !t.is("RESET") && p.accept("SNAPSHOT"):
		snapshot = true
	case !p.accept("BRANCH"):
		return nil
	}
	quiet := t.is("CREATE") && p.accept("IF", "NOT", "EXISTS") || t.is("DROP") && p.accept("IF", "EXISTS")
	if t.is("ALTER") && !snapshot && p.accept("DEFAULT") {
		c := branchChange{}
		p.branchOptions(&c, func() bool { return false })
		if c.admin != "" || c.ported || c.compat != nil || c.script != "" {
			p.failWith(mysql.ER_WRONG_ARGUMENTS, "ALTER BRANCH DEFAULT is about limits")
		}
		return operatorStatement(func(s *Session) error { return s.changeBranchDefaults(c) })
	}
	name := p.shortName()
	c := branchChange{}
	p.branchOptions(&c, func() bool {
		switch {
		case t.is("RESET") && p.accept("TO", "NOW"):
			c.now = true
		case t.is("RESET") && p.accept("TO", "SNAPSHOT"), t.is("CREATE") && !snapshot && p.accept("FROM", "SNAPSHOT"):
			c.snapshot = p.shortName()
		case (snapshot || t.is("CREATE")) && p.accept("OF", "TENANT"):
			c.of = p.shortName()
		case t.is("CREATE") && !snapshot && p.accept("RUN"):
			c.script = p.quoted()
		case t.is("ALTER") && !snapshot && p.accept("SUSPEND"):
			c.options = append(c.options, func(x *store.Tenant) { x.State = store.TenantSuspended })
		case t.is("ALTER") && !snapshot && p.accept("RESUME"):
			c.options = append(c.options, func(x *store.Tenant) { x.State = store.TenantActive })
		default:
			return false
		}
		return true
	})
	tenant := len(c.options) > 0 || c.admin != "" || c.compat != nil
	limited := c.lifetime != nil || c.maxHistory != nil
	if snapshot && tenant || t.isOne("DROP", "RESET") && (tenant || limited) {
		p.syntax()
	}
	if t.is("ALTER") && !tenant && !limited {
		p.syntax()
	}
	if c.maxHistory != nil && !snapshot && (c.snapshot != "" || t.is("ALTER")) {
		p.failWith(mysql.ER_WRONG_ARGUMENTS, "MAX_HISTORY belongs to the snapshot; use CREATE SNAPSHOT or ALTER SNAPSHOT")
	}
	if c.single && c.ported {
		p.failWith(mysql.ER_WRONG_ARGUMENTS, "A branch with a USER has no port of its own")
	}
	if snapshot {
		return operatorStatement(func(s *Session) error {
			err := s.changeSnapshot(t, name, c)
			if quiet && (errors.Is(err, store.ErrSnapshotExists) || errors.Is(err, store.ErrNoSnapshot)) {
				s.note("Note", mysql.ER_WRONG_ARGUMENTS, branchError(err, name).Error())
				return nil
			}
			return branchError(err, name)
		})
	}
	return operatorStatement(func(s *Session) (err error) {
		switch {
		case t.is("CREATE"):
			err = s.createBranch(name, c)
		case t.is("ALTER"):
			err = s.alterBranch(name, c)
		case t.is("RESET"):
			err = s.resetBranch(name, c)
		default:
			err = s.dropBranch(name)
		}
		if quiet && (errors.Is(err, store.ErrTenantExists) || errors.Is(err, store.ErrNoBranch)) {
			s.note("Note", mysql.ER_WRONG_ARGUMENTS, branchError(err, name).Error())
			return nil
		}
		return branchError(err, name)
	})
}

// branchOptions reads options until the end of the statement.
func (p *spParser) branchOptions(c *branchChange, more func() bool) {
	for p.peek().kind != 0 && p.peek().text != ";" {
		switch {
		case p.accept(","), more():
		case p.accept("EXPIRE"):
			c.lifetime = p.lifetime()
		case p.accept("MAX_HISTORY"):
			n := p.amount()
			c.maxHistory = &n
		case p.tenantOption(&c.tenantChange):
		default:
			p.syntax()
		}
	}
	p.end()
}

// lists returns a statement that shows a list.
func (p *spParser) lists(list func(*Session) (*listing, error)) *custom {
	p.end()
	return customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
		l, err := list(s)
		if err != nil {
			return nil, err
		}
		return s.list(l, &ast.ShowStmt{}, nil, binary)
	})
}

// branchError is tenantError for snapshots and branches.
func branchError(err error, name string) error {
	text := ""
	switch {
	case errors.Is(err, store.ErrSnapshotExists):
		text = "Snapshot '" + name + "' exists already"
	case errors.Is(err, store.ErrNoSnapshot):
		text = "Unknown snapshot"
	case errors.Is(err, store.ErrSnapshotUsed):
		text = "Snapshot '" + name + "' has branches; drop or reset them first"
	case errors.Is(err, store.ErrSnapshotLost):
		text = "This snapshot is gone, because its history had become larger than MAX_HISTORY"
	case errors.Is(err, store.ErrManySnapshots):
		text = "The oldest snapshot has too many later ones; drop it first"
	case errors.Is(err, store.ErrOfBranch):
		text = "A branch cannot have snapshots and branches"
	case errors.Is(err, store.ErrPromoting):
		text = "Branch '" + name + "' is being promoted"
	case errors.Is(err, store.ErrNoBranch):
		text = "Unknown branch '" + name + "'"
	case errors.Is(err, store.ErrTenantExists):
		text = "A branch or tenant '" + name + "' exists already"
	default:
		return tenantError(err, name)
	}
	return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, text)
}

func expiry(d time.Duration) *time.Time {
	if d == 0 {
		return nil
	}
	at := time.Now().UTC().Truncate(time.Second).Add(d)
	return &at
}

func (s *Session) changeSnapshot(t token, name string, c branchChange) error {
	db, _, err := s.db.SnapshotsOf(c.of)
	if err != nil {
		if c.of != "" && errors.Is(err, store.ErrNoTenant) {
			return tenantError(err, c.of)
		}
		return err
	}
	change := func(x *store.Snapshot) {
		if c.maxHistory != nil {
			x.MaxHistory = *c.maxHistory
		}
		if c.lifetime != nil {
			x.Expires = expiry(*c.lifetime)
		}
	}
	switch {
	case t.is("DROP"):
		return db.DropSnapshot(s.db, name)
	case t.is("ALTER"):
		return db.ChangeSnapshot(name, change)
	}
	d, err := s.db.BranchDefaults()
	if err != nil {
		return err
	}
	x := store.Snapshot{Name: name, MaxHistory: d.MaxHistory}
	change(&x)
	_, err = db.CreateSnapshot(x)
	return err
}

func (s *Session) createBranch(name string, c branchChange) error {
	d, err := s.db.BranchDefaults()
	if err != nil {
		return err
	}
	parent, id, err := s.db.SnapshotsOf(c.of)
	if err != nil {
		if errors.Is(err, store.ErrNoTenant) {
			return tenantError(err, c.of)
		}
		return err
	}
	b := &store.Branch{Parent: id, Snapshot: c.snapshot, Lifetime: d.Lifetime, Script: c.script}
	if c.lifetime != nil {
		b.Lifetime = *c.lifetime
	}
	x := store.Tenant{Name: name, Limits: d.Limits, State: store.TenantPreparing, Branch: b}
	for _, fn := range c.options {
		fn(&x)
	}
	if c.single {
		x.User = c.admin
	}
	if err := s.freeUser(c.tenantChange); err != nil {
		return err
	}
	if c.snapshot == "" {
		list, err := s.db.Tenants()
		if err != nil {
			return err
		}
		for _, o := range list {
			if strings.EqualFold(o.Name, name) {
				return store.ErrTenantExists // before there is a snapshot for nothing
			}
		}
		most := d.MaxHistory
		if c.maxHistory != nil {
			most = *c.maxHistory
		}
		if b.Snapshot, err = implicitSnapshot(parent, name, most); err != nil {
			return err
		}
	}
	made, err := s.db.CreateTenant(x, firstTenantPort)
	if err != nil {
		return err
	}
	return s.prepareBranch(made, c.tenantChange)
}

func implicitSnapshot(parent *store.DB, branch string, most int64) (string, error) {
	x, err := parent.CreateSnapshot(store.Snapshot{Name: store.ImplicitName(branch), MaxHistory: most, Implicit: true})
	if err != nil {
		return "", err
	}
	return x.Name, nil
}

// prepareBranch does what is to be done before anybody can log in.
func (s *Session) prepareBranch(x *store.Tenant, c tenantChange) error {
	err := s.tenantOwn(x, c)
	if err == nil && x.Branch.Script != "" {
		err = s.runScript(s.db.Tenant(x), x.Branch.Script)
	}
	if err == nil {
		err = s.db.Activate(x.ID)
	}
	if err != nil {
		if e := s.dropBranch(x.Name); e != nil {
			slog.Warn("cannot drop a branch that is not ready", "branch", x.Name, "error", e)
		}
	}
	return err
}

// runScript executes statements in a branch with all privileges.
func (s *Session) runScript(db *store.DB, script string) error {
	n := NewSession(db, s.global)
	n.acting = identity{system: true}
	defer n.Close()
	for _, q := range n.split(script) {
		if (&lexer{text: q, mode: n.modes.parser}).next().kind == 0 {
			continue
		}
		if err := s.interrupted(); err != nil {
			return err
		}
		if _, err := n.HandleQuery(q); err != nil {
			if len(q) > 80 {
				q = q[:80] + "..."
			}
			return mysql.NewError(mysql.ER_UNKNOWN_ERROR, fmt.Sprintf("RUN has failed, so there is no branch: %v (in %s)", err, q))
		}
	}
	return nil
}

func (s *Session) alterBranch(name string, c branchChange) error {
	if err := s.freeUser(c.tenantChange); err != nil {
		return err
	}
	var changed *store.Tenant
	err := s.db.ChangeTenant(name, func(x *store.Tenant) error {
		changed = x
		switch single := x.User != ""; {
		case x.Branch == nil:
			return store.ErrNoBranch
		case x.State == store.TenantPreparing:
			return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Branch '"+x.Name+"' is not ready yet")
		case single != c.single && c.admin != "" || single && c.ported:
			return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "A branch has either a USER, or an ADMIN and a port")
		case c.single:
			x.User = c.admin
		}
		for _, fn := range c.options {
			fn(x)
		}
		if c.lifetime != nil {
			x.Branch.Lifetime, x.Branch.Expires = *c.lifetime, expiry(*c.lifetime)
		}
		return nil
	})
	if errors.Is(err, store.ErrNoTenant) {
		return store.ErrNoBranch
	}
	if err != nil {
		return err
	}
	return s.tenantOwn(changed, c.tenantChange)
}

// promoteBranch has servers make an independent tenant of a branch.
func (s *Session) promoteBranch(name string, slowdown *int) error {
	need, err := s.db.StartPromotion(name, slowdown)
	if errors.Is(err, store.ErrTooSmall) {
		return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, fmt.Sprintf("Branch '%s' would store about %d MB, which is more than its MAX_STORAGE; change that with ALTER BRANCH first", name, need>>20+1))
	}
	return branchError(err, name)
}

func (s *Session) dropBranch(name string) error {
	var b *store.Branch
	err := s.db.ChangeTenant(name, func(x *store.Tenant) error {
		if b = x.Branch; b == nil {
			return store.ErrNoBranch
		}
		x.State = store.TenantDropping
		return nil
	})
	if errors.Is(err, store.ErrNoTenant) {
		return store.ErrNoBranch
	}
	if err == nil {
		err = s.db.DropImplicit(b)
	}
	return err
}

// resetBranch gives a branch the state of its snapshot, or another one.
func (s *Session) resetBranch(name string, c branchChange) error {
	list, err := s.db.Tenants()
	if err != nil {
		return err
	}
	var old *store.Tenant
	for _, x := range list {
		if x.Branch != nil && strings.EqualFold(x.Name, name) && x.State != store.TenantDropping {
			old = x
		}
	}
	if old == nil {
		return store.ErrNoBranch
	}
	if c.now {
		d, err := s.db.BranchDefaults()
		if err != nil {
			return err
		}
		parent, most := s.db.Parent(old.Branch), d.MaxHistory
		states, err := parent.Snapshots()
		if err != nil {
			return err
		}
		for _, x := range states {
			if x.Epoch == old.Branch.Epoch {
				most = x.MaxHistory
			}
		}
		if c.snapshot, err = implicitSnapshot(parent, old.Name, most); err != nil {
			return err
		}
	}
	made, err := s.db.ResetBranch(name, c.snapshot)
	if err != nil {
		return err
	}
	if made.Branch.Epoch != old.Branch.Epoch {
		if err := s.db.DropImplicit(old.Branch); err != nil {
			return err
		}
	}
	return s.prepareBranch(made, tenantChange{})
}

func (s *Session) changeBranchDefaults(c branchChange) error {
	return s.db.ChangeBranchDefaults(func(b *store.BranchDefaults) {
		x := store.Tenant{Limits: b.Limits}
		for _, fn := range c.options {
			fn(&x)
		}
		b.Limits = x.Limits
		if c.lifetime != nil {
			b.Lifetime = *c.lifetime
		}
		if c.maxHistory != nil {
			b.MaxHistory = *c.maxHistory
		}
	})
}

func moment(t *time.Time) any {
	if t == nil {
		return nil
	}
	return t.Format(time.DateTime)
}

// snapshotList is information_schema.FUNDB_SNAPSHOTS. TENANT_NAME is NULL for those
// of the operator's instance.
func (s *Session) snapshotList() (*listing, error) {
	const names = "SNAPSHOT_NAME TENANT_NAME STATE CREATED EXPIRES BRANCHES# HISTORY_BYTES# MAX_HISTORY#"
	if s.db.IsTenant() || s.needOperator() != nil {
		return fixed(names, nil), nil
	}
	list, err := s.db.Tenants()
	if err != nil {
		return nil, toMySQL(err)
	}
	all, err := s.db.AllSnapshots(list)
	if err != nil {
		return nil, toMySQL(err)
	}
	var rows []store.Row
	for _, in := range all {
		for _, x := range in.List {
			branches, state := 0, "ACTIVE"
			for _, b := range list {
				if b.Branch != nil && b.State != store.TenantDropping && b.Branch.Parent == in.Tenant && b.Branch.Epoch == x.Epoch {
					branches++
				}
			}
			if x.Lost != nil {
				state = "LOST"
			}
			rows = append(rows, listed(x.Name, tenantNamed(list, in.Tenant), state, x.Created.Format(time.DateTime), moment(x.Expires), branches, x.History, limitValue(x.MaxHistory)))
		}
	}
	return fixed(names, rows), nil
}

func tenantNamed(list []*store.Tenant, id int64) any {
	for _, x := range list {
		if x.ID == id {
			return x.Name
		}
	}
	return nil
}

// branchList is information_schema.FUNDB_BRANCHES.
func (s *Session) branchList() (*listing, error) {
	const names = "BRANCH_NAME TENANT_ID# SNAPSHOT_NAME TENANT_NAME STATE PORT# USER CREATED EXPIRES CONNECTIONS# STORAGE_BYTES# MAX_STORAGE# MAX_CONNECTIONS# REQUEST_UNITS# COPIED_PERCENT#"
	system, id, some := s.seenTenants()
	if !some {
		return fixed(names, nil), nil
	}
	reports, err := system.TenantReports(id)
	if err != nil {
		return nil, toMySQL(err)
	}
	list := make([]*store.Tenant, len(reports))
	for i, x := range reports {
		list[i] = x.Tenant
	}
	var rows []store.Row
	for _, x := range reports {
		if x.Branch == nil || x.State == store.TenantDropping {
			continue
		}
		var port, user any
		if x.Port > 0 {
			port = x.Port
		}
		if x.User != "" {
			user = x.User
		}
		state, copied := string(x.State), any(nil)
		if x.Branch.Promoting {
			n, err := system.PromotionPercent(x.ID)
			if err != nil {
				return nil, toMySQL(err)
			}
			state, copied = "PROMOTING", n
		}
		rows = append(rows, listed(x.Name, x.ID, x.Branch.Snapshot, tenantNamed(list, x.Branch.Parent), state, port, user, x.Created.Format(time.DateTime), moment(x.Branch.Expires),
			x.Connections, x.Totals[len(x.Totals)-1], limitValue(x.Limits.Storage), limitValue(int64(x.Limits.Connections)), limitValue(x.Limits.Units), copied))
	}
	return fixed(names, rows), nil
}

func (s *Session) branchDefaults() (*listing, error) {
	const names = "MAX_HISTORY# EXPIRE_SECONDS# MAX_STORAGE# MAX_CONNECTIONS# REQUEST_UNITS# BURST_REQUEST_UNITS# BURST_SECONDS#"
	if err := s.needOperator(); err != nil {
		return nil, err
	}
	d, err := s.db.BranchDefaults()
	if err != nil {
		return nil, toMySQL(err)
	}
	units := []any{nil, nil, nil}
	if l := d.Limits; l.Units > 0 {
		units = []any{l.Units, l.Burst(), l.BurstSeconds}
	}
	return fixed(names, []store.Row{listed(append([]any{limitValue(d.MaxHistory), limitValue(int64(d.Lifetime / time.Second)), limitValue(d.Limits.Storage), limitValue(int64(d.Limits.Connections))}, units...)...)}), nil
}
