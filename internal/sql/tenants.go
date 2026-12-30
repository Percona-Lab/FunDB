package sql

import (
	"errors"
	"strconv"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// The operator's instance has statements for tenants, which are FunDB's own:
//
//	CREATE TENANT [IF NOT EXISTS] name {ADMIN | USER} 'user' IDENTIFIED BY 'password' [option] ...
//	ALTER TENANT name {RENAME TO name | SUSPEND | RESUME | {ADMIN | USER} 'user' IDENTIFIED BY 'password' | option} ...
//	DROP TENANT [IF EXISTS] name
//	SHOW TENANTS
//
//	option: {PORT | COMPATIBILITY | MAX_CONNECTIONS | MAX_STORAGE | REQUEST_UNITS | BURST_REQUEST_UNITS | BURST_SECONDS} [=] value
//
// A tenant with an ADMIN has a port of its own and can create accounts. One with a
// USER has only that, who logs in at the port of the operator's instance.

// firstTenantPort is where ports of tenants begin that do not say one.
const firstTenantPort = 3310

const erTableFull = 1114

// tenantChange is what CREATE TENANT and ALTER TENANT ask for.
type tenantChange struct {
	options         []func(*store.Tenant)
	admin, password string
	single          bool // admin is the USER
	ported          bool
	compat          *store.Compat
}

func (p *spParser) tenant(t token) *custom {
	switch {
	case t.is("SHOW"):
		if !p.accept("TENANTS") {
			return nil
		}
		p.end()
		return customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
			l, err := s.tenantList()
			if err != nil {
				return nil, err
			}
			return s.list(l, &ast.ShowStmt{}, nil, binary)
		})
	case t.is("CREATE"), t.is("ALTER"), t.is("DROP"):
		if !p.accept("TENANT") {
			return nil
		}
	default:
		return nil
	}
	var c tenantChange
	if t.is("DROP") {
		quiet := p.accept("IF", "EXISTS")
		name := p.shortName()
		p.end()
		return operatorStatement(func(s *Session) error {
			err := s.db.ChangeTenant(name, func(x *store.Tenant) error {
				x.State = store.TenantDropping
				return nil
			})
			if quiet && errors.Is(err, store.ErrNoTenant) {
				s.note("Note", mysql.ER_UNKNOWN_ERROR, "Unknown tenant '"+name+"'")
				return nil
			}
			return tenantError(err, name)
		})
	}
	quiet := t.is("CREATE") && p.accept("IF", "NOT", "EXISTS")
	name := p.shortName()
	rename := ""
	for p.peek().kind != 0 && p.peek().text != ";" {
		option := func(fn func(*store.Tenant)) { c.options = append(c.options, fn) }
		switch {
		case p.accept(","), p.tenantOption(&c):
		case t.is("ALTER") && p.accept("RENAME", "TO"):
			rename = p.shortName()
			option(func(x *store.Tenant) { x.Name = rename })
		case t.is("ALTER") && p.accept("SUSPEND"):
			option(func(x *store.Tenant) { x.State = store.TenantSuspended })
		case t.is("ALTER") && p.accept("RESUME"):
			option(func(x *store.Tenant) { x.State = store.TenantActive })
		default:
			p.syntax()
		}
	}
	p.end()
	if t.is("CREATE") && c.admin == "" {
		p.failWith(mysql.ER_WRONG_ARGUMENTS, "CREATE TENANT needs ADMIN or USER 'user' IDENTIFIED BY 'password'")
	}
	if c.single && c.ported {
		p.failWith(mysql.ER_WRONG_ARGUMENTS, "A tenant with a USER has no port of its own")
	}
	if t.is("ALTER") && c.admin == "" && len(c.options) == 0 && c.compat == nil {
		p.syntax()
	}
	return operatorStatement(func(s *Session) error {
		if t.is("CREATE") {
			return s.createTenant(name, quiet, c)
		}
		var changed *store.Tenant
		if err := s.freeUser(c); err != nil {
			return err
		}
		err := s.db.ChangeTenant(name, func(x *store.Tenant) error {
			changed = x
			switch single := x.User != ""; {
			case single && (c.ported || c.admin != "" && !c.single):
				return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Tenant '"+x.Name+"' has a USER, and no ADMIN or port")
			case !single && c.single:
				return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Tenant '"+x.Name+"' has an ADMIN, and not a USER")
			case c.single:
				x.User = c.admin
			}
			for _, fn := range c.options {
				fn(x)
			}
			return nil
		})
		if errors.Is(err, store.ErrTenantExists) {
			name = rename
		}
		if err == nil {
			err = s.tenantOwn(changed, c)
		}
		return tenantError(err, name)
	})
}

// tenantOption reads an option that tenants and branches have. It returns false if
// something else comes next.
func (p *spParser) tenantOption(c *tenantChange) bool {
	option := func(fn func(*store.Tenant)) { c.options = append(c.options, fn) }
	switch {
	case p.peek().isOne("ADMIN", "USER"):
		if c.admin != "" {
			p.syntax()
		}
		c.single = p.next().is("USER")
		if c.admin = p.quoted(); c.admin == "" {
			p.syntax()
		}
		if len([]rune(c.admin)) > 32 {
			p.failWith(mysql.ER_WRONG_STRING_LENGTH, "String '"+c.admin+"' is too long for user name (should be no longer than 32)")
		}
		p.expect("IDENTIFIED", "BY")
		if c.password = p.quoted(); c.password == "" {
			p.failWith(mysql.ER_WRONG_ARGUMENTS, "The user of a tenant needs a password")
		}
	case p.accept("PORT"):
		n := p.amount()
		if n < 1 || n > 65535 {
			p.failWith(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to PORT")
		}
		c.ported = true
		option(func(x *store.Tenant) { x.Port = int(n) })
	case p.accept("COMPATIBILITY"):
		p.accept("=")
		m, err := compatNamed(p.quoted())
		if err != nil {
			p.fail(err)
		}
		c.compat = &m
	case p.accept("MAX_CONNECTIONS"):
		n := p.amount()
		option(func(x *store.Tenant) { x.Limits.Connections = int(n) })
	case p.accept("MAX_STORAGE"):
		n := p.amount()
		option(func(x *store.Tenant) { x.Limits.Storage = n })
	case p.accept("REQUEST_UNITS"):
		n := min(p.amount(), 1e9)
		option(func(x *store.Tenant) { x.Limits.Units = n })
	case p.accept("BURST_REQUEST_UNITS"):
		n := min(p.amount(), 1e9)
		option(func(x *store.Tenant) { x.Limits.BurstUnits = n })
	case p.accept("BURST_SECONDS"):
		n := min(p.amount(), 30*24*3600)
		option(func(x *store.Tenant) { x.Limits.BurstSeconds = n })
	default:
		return false
	}
	return true
}

// amount reads a number, which may be a string with one of the units K, M, G and T.
func (p *spParser) amount() int64 {
	p.accept("=")
	text, factor := strings.ToUpper(strings.TrimSpace(p.optionValue())), int64(1)
	if n := len(text); n > 1 {
		if i := strings.IndexByte("KMGT", text[n-1]); i >= 0 {
			text, factor = text[:n-1], 1<<(10*(i+1))
		}
	}
	n, err := strconv.ParseInt(text, 10, 64)
	if err != nil || n < 0 || n > (1<<62)/factor {
		p.failWith(mysql.ER_WRONG_ARGUMENTS, "Incorrect amount '"+text+"'")
	}
	return n * factor
}

func operatorStatement(run func(*Session) error) *custom {
	c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		if err := s.needOperator(); err != nil {
			return nil, err
		}
		if err := run(s); err != nil {
			return nil, toMySQL(err)
		}
		return ok(0, 0), nil
	})
	c.ddl = true
	return c
}

func (s *Session) needOperator() error {
	if s.db.IsTenant() {
		return mysql.NewError(mysql.ER_OPTION_PREVENTS_STATEMENT, "Tenants are managed in the operator's instance")
	}
	a, err := s.rights()
	if err != nil {
		return err
	}
	return a.needGlobal("SUPER", store.Super)
}

func tenantError(err error, name string) error {
	text := ""
	switch {
	case errors.Is(err, store.ErrTenantExists):
		text = "Tenant '" + name + "' exists already"
	case errors.Is(err, store.ErrNoTenant):
		text = "Unknown tenant '" + name + "'"
	case errors.Is(err, store.ErrPortTaken):
		text = "Another tenant has this port"
	case errors.Is(err, store.ErrUserTaken):
		text = "Another tenant has this user"
	case errors.Is(err, store.ErrTenantHasSnapshots):
		text = "Tenant '" + name + "' has branches; drop them first"
	case errors.Is(err, store.ErrTenantClosed):
		text = "Tenant '" + name + "' has been dropped"
	default:
		return err
	}
	return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, text)
}

// freeUser makes sure that the USER of a tenant is not one of the operator's, who
// log in at the same port.
func (s *Session) freeUser(c tenantChange) error {
	if !c.single {
		return nil
	}
	all, err := s.current()
	if err != nil {
		return err
	}
	if all.HasUser(c.admin) {
		return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "The operator's instance has an account for this user")
	}
	return nil
}

func (s *Session) createTenant(name string, quiet bool, c tenantChange) error {
	x := store.Tenant{Name: name, Limits: store.TenantLimits{BurstSeconds: store.DefaultBurstSeconds}}
	for _, fn := range c.options {
		fn(&x)
	}
	if c.single {
		x.User = c.admin
	}
	if err := s.freeUser(c); err != nil {
		return err
	}
	made, err := s.db.CreateTenant(x, firstTenantPort)
	if quiet && errors.Is(err, store.ErrTenantExists) {
		s.note("Note", mysql.ER_WRONG_ARGUMENTS, "Tenant '"+name+"' exists already")
		return nil
	}
	if err == nil {
		if c.compat == nil { // that of the operator's instance
			m, err := s.db.Compat()
			if err != nil {
				return err
			}
			c.compat = &m
		}
		err = s.tenantOwn(made, c)
	}
	return tenantError(err, name)
}

// singleUserPrivileges are all that are about data. There are no other accounts to
// create or to grant something to.
const singleUserPrivileges = store.GlobalPrivileges &^ (store.CreateUser | store.CreateRole | store.DropRole | store.Super | store.Shutdown | store.File |
	store.CreateTablespace | store.ReplicationSlave | store.ReplicationClient)

// tenantOwn changes what is in a tenant's own instance: its mode, and an
// administrator, who may be there already and gets a new password and all privileges.
func (s *Session) tenantOwn(x *store.Tenant, c tenantChange) error {
	db := s.db.Tenant(x)
	if c.compat != nil {
		if err := db.SetCompat(*c.compat); err != nil {
			return err
		}
	}
	if c.admin == "" {
		return nil
	}
	mode, err := db.Compat()
	if err != nil {
		return err
	}
	plugin := s.global.PluginFor(mode)
	hash, err := HashPassword(plugin, c.password)
	if err != nil {
		return err
	}
	return db.ChangeAccounts(func(_ *store.Catalog, all *store.Accounts) error {
		a := Administrator(store.AccountName{User: c.admin, Host: "%"}, plugin, hash)
		if c.single { // it owns the data and not the instance
			for _, n := range all.Names() {
				all.Drop(n)
			}
			a.Global, a.Dynamic = singleUserPrivileges, nil
		}
		all.Put(a)
		return nil
	})
}

func limitValue(n int64) any {
	if n == 0 {
		return nil
	}
	return n
}

// seenTenants returns where the list of tenants is and whose rows of it the
// session may see: a tenant its own, the operator all. some is false for
// others.
func (s *Session) seenTenants() (system *store.DB, id int64, some bool) {
	if m := s.global.Meter; m != nil {
		system, id = m.Own()
		return system, id, true
	}
	return s.db, store.EveryTenant, s.needOperator() == nil
}

// tenantList is information_schema.FUNDB_TENANTS.
func (s *Session) tenantList() (*listing, error) {
	const names = "TENANT_NAME TENANT_ID# PORT# USER STATE COMPATIBILITY MAX_CONNECTIONS# MAX_STORAGE# REQUEST_UNITS# BURST_REQUEST_UNITS# BURST_SECONDS# SAVED_REQUEST_UNITS# CONNECTIONS# SERVERS# STORAGE_BYTES# CREATED SNAPSHOT_NAME"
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
	compats, err := system.TenantCompats(list)
	if err != nil {
		return nil, toMySQL(err)
	}
	var rows []store.Row
	for _, x := range reports {
		units := []any{nil, nil, nil, nil}
		if l := x.Limits; l.Units > 0 {
			units = []any{l.Units, l.Burst(), l.BurstSeconds, x.Saved}
		}
		var port, user any
		if x.Port > 0 {
			port = x.Port
		}
		if x.User != "" {
			user = x.User
		}
		var snapshot any
		if x.Branch != nil {
			snapshot = x.Branch.Snapshot
		}
		row := append([]any{x.Name, x.ID, port, user, string(x.State), compats[x.ID].String(), limitValue(int64(x.Limits.Connections)), limitValue(x.Limits.Storage)}, units...)
		rows = append(rows, listed(append(row, x.Connections, x.Servers, x.Totals[len(x.Totals)-1], x.Created.Format(time.DateTime), snapshot)...))
	}
	return fixed(names, rows), nil
}

// tenantUsage is information_schema.FUNDB_TENANT_USAGE.
func (s *Session) tenantUsage() (*listing, error) {
	const names = "TENANT_ID# TENANT_NAME HOUR REQUEST_UNITS# STATEMENTS# READ_REQUESTS# ROWS_READ# BYTES_READ# WRITE_TRANSACTIONS# BYTES_WRITTEN# THROTTLED_MILLISECONDS# STORAGE_BYTES#"
	system, id, some := s.seenTenants()
	if !some {
		return fixed(names, nil), nil
	}
	known := map[int64]string{}
	if id == store.EveryTenant {
		list, err := system.Tenants()
		if err != nil {
			return nil, toMySQL(err)
		}
		for _, x := range list {
			known[x.ID] = x.Name
		}
	} else if x, err := system.TenantByID(id); err != nil {
		return nil, toMySQL(err)
	} else if x != nil {
		known[id] = x.Name
	}
	hours, err := system.TenantUsage(id)
	if err != nil {
		return nil, toMySQL(err)
	}
	var rows []store.Row
	for _, h := range hours {
		var name any
		if n, found := known[h.Tenant]; found {
			name = n
		}
		row := []any{h.Tenant, name, h.Hour.Format(time.DateTime), (h.Counts[0] + 500) / 1000}
		for _, n := range h.Counts[1:] {
			row = append(row, n)
		}
		rows = append(rows, listed(row...))
	}
	return fixed(names, rows), nil
}

// usageNames are the status variables for store.UsageKinds.
var usageNames = []string{"Request_units", "Statements", "Read_requests", "Rows_read", "Bytes_read", "Write_transactions", "Bytes_written", "Throttled_milliseconds", "Storage_bytes"}

// usageStatus calls add with the status variables about the tenant that the
// session belongs to. They are about all servers together.
func (s *Session) usageStatus(add func(name string, n int64)) {
	if s.global.Meter == nil {
		return
	}
	r := s.global.Meter.Report()
	if r == nil {
		return
	}
	for i, n := range r.Totals {
		if i == 0 {
			n /= 1000
		}
		add("Fundb_tenant_"+strings.ToLower(usageNames[i]), n)
	}
	add("Fundb_tenant_connections", int64(r.Connections))
	add("Fundb_tenant_max_connections", int64(r.Limits.Connections))
	add("Fundb_tenant_max_storage", r.Limits.Storage)
	add("Fundb_tenant_max_request_units", r.Limits.Units)
	if r.Limits.Units > 0 {
		add("Fundb_tenant_saved_request_units", r.Saved)
	}
}

// metered applies the limits of a tenant before a statement of a client begins.
func (s *Session) metered(node ast.StmtNode) error {
	m := s.global.Meter
	if m == nil {
		return nil
	}
	s.db.CountStatement()
	if s.txn == nil && !m.Admit() { // an open transaction has locks and little time
		begin := time.Now()
		defer func() { s.throttled = time.Since(begin); s.db.CountWait(s.throttled) }()
		for again := true; again; again = !m.Admit() {
			if err := s.interrupted(); err != nil {
				return err
			}
			time.Sleep(5 * time.Millisecond)
		}
	}
	if m.Full() {
		switch node.(type) {
		case *ast.InsertStmt, *ast.UpdateStmt, *ast.CreateTableStmt, *ast.CreateIndexStmt, *ast.AlterTableStmt, *ast.LoadDataStmt:
			return mysql.NewError(erTableFull, "The limit of this tenant's storage is reached. DELETE, DROP and TRUNCATE make space")
		}
	}
	return nil
}
