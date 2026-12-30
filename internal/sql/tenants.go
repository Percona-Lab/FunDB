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
//	CREATE TENANT [IF NOT EXISTS] name ADMIN 'user' IDENTIFIED BY 'password' [option] ...
//	ALTER TENANT name {RENAME TO name | SUSPEND | RESUME | ADMIN 'user' IDENTIFIED BY 'password' | option} ...
//	DROP TENANT [IF EXISTS] name
//	SHOW TENANTS
//
//	option: {PORT | MAX_CONNECTIONS | MAX_STORAGE | MAX_REQUEST_UNITS} [=] number

// firstTenantPort is where ports of tenants begin that do not say one.
const firstTenantPort = 3310

const erTableFull = 1114

// tenantChange is what CREATE TENANT and ALTER TENANT ask for.
type tenantChange struct {
	options         []func(*store.Tenant)
	admin, password string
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
		case p.accept(","):
		case p.accept("ADMIN"):
			if c.admin = p.quoted(); c.admin == "" {
				p.syntax()
			}
			p.expect("IDENTIFIED", "BY")
			if c.password = p.quoted(); c.password == "" {
				p.failWith(mysql.ER_WRONG_ARGUMENTS, "The administrator of a tenant needs a password")
			}
		case p.accept("PORT"):
			n := p.amount()
			if n < 1 || n > 65535 {
				p.failWith(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to PORT")
			}
			option(func(x *store.Tenant) { x.Port = int(n) })
		case p.accept("MAX_CONNECTIONS"):
			n := p.amount()
			option(func(x *store.Tenant) { x.Limits.Connections = int(n) })
		case p.accept("MAX_STORAGE"):
			n := p.amount()
			option(func(x *store.Tenant) { x.Limits.Storage = n })
		case p.accept("MAX_REQUEST_UNITS"):
			n := p.amount()
			option(func(x *store.Tenant) { x.Limits.Units = n })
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
		p.failWith(mysql.ER_WRONG_ARGUMENTS, "CREATE TENANT needs ADMIN 'user' IDENTIFIED BY 'password'")
	}
	if t.is("ALTER") && c.admin == "" && len(c.options) == 0 {
		p.syntax()
	}
	return operatorStatement(func(s *Session) error {
		if t.is("CREATE") {
			return s.createTenant(name, quiet, c)
		}
		var id int64
		err := s.db.ChangeTenant(name, func(x *store.Tenant) error {
			id = x.ID
			for _, fn := range c.options {
				fn(x)
			}
			return nil
		})
		if errors.Is(err, store.ErrTenantExists) {
			name = rename
		}
		if err == nil {
			err = s.tenantAdmin(id, c)
		}
		return tenantError(err, name)
	})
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
	return customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		if err := s.needOperator(); err != nil {
			return nil, err
		}
		if err := run(s); err != nil {
			return nil, toMySQL(err)
		}
		return ok(0, 0), nil
	})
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
	case errors.Is(err, store.ErrTenantClosed):
		text = "Tenant '" + name + "' has been dropped"
	default:
		return err
	}
	return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, text)
}

func (s *Session) createTenant(name string, quiet bool, c tenantChange) error {
	x := store.Tenant{Name: name}
	for _, fn := range c.options {
		fn(&x)
	}
	made, err := s.db.CreateTenant(x, firstTenantPort)
	if quiet && errors.Is(err, store.ErrTenantExists) {
		s.note("Note", mysql.ER_WRONG_ARGUMENTS, "Tenant '"+name+"' exists already")
		return nil
	}
	if err == nil {
		err = s.tenantAdmin(made.ID, c)
	}
	return tenantError(err, name)
}

// tenantAdmin gives a tenant an administrator, or an account of its a new password
// and all privileges.
func (s *Session) tenantAdmin(id int64, c tenantChange) error {
	if c.admin == "" {
		return nil
	}
	plugin := s.global.AuthPlugin
	hash, err := HashPassword(plugin, c.password)
	if err != nil {
		return err
	}
	return s.db.Tenant(id).ChangeAccounts(func(_ *store.Catalog, all *store.Accounts) error {
		all.Put(Administrator(store.AccountName{User: c.admin, Host: "%"}, plugin, hash))
		return nil
	})
}

func limitValue(n int64) any {
	if n == 0 {
		return nil
	}
	return n
}

// tenantList is information_schema.FUNDB_TENANTS.
func (s *Session) tenantList() (*listing, error) {
	const names = "TENANT_NAME TENANT_ID# PORT# STATE MAX_CONNECTIONS# MAX_STORAGE# MAX_REQUEST_UNITS# CONNECTIONS# SERVERS# CREATED"
	if s.needOperator() != nil {
		return fixed(names, nil), nil
	}
	list, err := s.db.Tenants()
	if err != nil {
		return nil, toMySQL(err)
	}
	servers, err := s.db.TenantServers()
	if err != nil {
		return nil, toMySQL(err)
	}
	var rows []store.Row
	for _, x := range list {
		connections := 0
		for _, o := range servers[x.ID] {
			connections += o.Connections
		}
		var port any
		if x.Port > 0 {
			port = x.Port
		}
		rows = append(rows, listed(x.Name, x.ID, port, string(x.State), limitValue(int64(x.Limits.Connections)), limitValue(x.Limits.Storage),
			limitValue(x.Limits.Units), connections, len(servers[x.ID]), x.Created.Format(time.DateTime)))
	}
	return fixed(names, rows), nil
}

// tenantUsage is information_schema.FUNDB_TENANT_USAGE.
func (s *Session) tenantUsage() (*listing, error) {
	const names = "TENANT_ID# TENANT_NAME HOUR REQUEST_UNITS# STATEMENTS# READ_REQUESTS# ROWS_READ# BYTES_READ# WRITE_TRANSACTIONS# BYTES_WRITTEN# STORAGE_BYTES#"
	if s.needOperator() != nil {
		return fixed(names, nil), nil
	}
	list, err := s.db.Tenants()
	if err != nil {
		return nil, toMySQL(err)
	}
	known := map[int64]string{}
	for _, x := range list {
		known[x.ID] = x.Name
	}
	hours, err := s.db.TenantUsage()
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

// metered applies the limits of a tenant before a statement of a client begins.
func (s *Session) metered(node ast.StmtNode) error {
	m := s.global.Meter
	if m == nil {
		return nil
	}
	s.db.CountStatement()
	for s.txn == nil && m.Exhausted() { // an open transaction has locks and little time
		if err := s.interrupted(); err != nil {
			return err
		}
		time.Sleep(5 * time.Millisecond)
	}
	if m.Full() {
		switch node.(type) {
		case *ast.InsertStmt, *ast.UpdateStmt, *ast.CreateTableStmt, *ast.CreateIndexStmt, *ast.AlterTableStmt, *ast.LoadDataStmt:
			return mysql.NewError(erTableFull, "The limit of this tenant's storage is reached. DELETE, DROP and TRUNCATE make space")
		}
	}
	return nil
}
