package sql

import (
	"cmp"
	"maps"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Privileges are part of the catalog, so a statement that uses a table checks
// them in its own transaction at no extra cost: whoever changes them makes all
// servers plan their statements anew. Plans are made for an access, which is
// what an account may do; executing a plan again needs no check.

// identity is whose privileges count.
type identity struct {
	name store.AccountName
	// roles are the active ones as SET ROLE lists them. Definers of views and
	// programs have their default roles.
	roles string
	own   bool // roles is set
	// system is FunDB itself, which may do everything.
	system bool
}

// Login is who has connected.
type Login struct {
	User    string // that the client gave
	Host    string // that it comes from
	Account store.AccountName
	// Expired tells that the password has to be changed before anything else.
	Expired bool
	// Meter is that of the account and has counted this client. The session tells it when
	// the client leaves.
	Meter *store.AccountMeter
}

// rights are what an identity may do as of one catalog.
type rights struct {
	identity
	from  string // the host the client comes from
	all   bool   // everything but maybe granting
	parts []*store.Account
	shown *store.Catalog // what visible returned
	of    *store.Catalog // for which catalog
}

// SignIn sets who the session belongs to.
func (s *Session) SignIn(l Login) {
	s.signOut()
	s.login, s.acting, s.accesses, s.lastAccess = l, identity{name: l.Account}, nil, nil
}

func (s *Session) signOut() {
	if m := s.login.Meter; m != nil {
		s.login.Meter = nil
		m.Disconnect()
	}
}

// accessIn returns the rights of whoever runs the current statement.
func (s *Session) accessIn(c *store.Catalog) *rights { return s.accessOf(c, s.acting) }

func (s *Session) accessOf(c *store.Catalog, who identity) *rights {
	c = c.Shared()
	if s.accessFor != c || s.accesses == nil {
		s.accessFor, s.accesses, s.lastAccess = c, map[identity]*rights{}, nil
	}
	if a := s.lastAccess; a != nil && a.identity == who {
		return a
	}
	a := s.accesses[who]
	if a == nil {
		a = newAccess(c, who, s.login.Host)
		s.accesses[who] = a
	}
	s.lastAccess = a
	return a
}

// definer returns the rights of a definer, whose account has to exist.
func (s *Session) definer(c *store.Catalog, name string) (*rights, error) {
	n := store.ParseAccountName(name)
	a := definerAccount(c, n)
	if a == nil {
		return nil, mysql.NewError(mysql.ER_NO_SUCH_USER, "The user specified as a definer ("+n.Quoted()+") does not exist")
	}
	return s.accessOf(c, identity{name: a.Name}), nil
}

// definerAccount returns the account of a definer, or nil. Dumps of MySQL are full of
// root@localhost, while the first account here is root@'%'. So a user at localhost without
// an account of that name is the one at any host, as when that user logs in from there.
func definerAccount(c *store.Catalog, n store.AccountName) *store.Account {
	a := c.Account(n)
	if a == nil && n.Host == "localhost" {
		a = c.Account(store.AccountName{User: n.User, Host: "%"})
	}
	return a
}

func newAccess(c *store.Catalog, who identity, from string) *rights {
	a := &rights{identity: who, from: from}
	if who.system {
		a.parts, a.all = []*store.Account{Administrator(who.name, "", nil)}, true
		return a
	}
	own := c.Account(who.name)
	if own == nil {
		return a
	}
	roles := own.DefaultRoles
	if who.own {
		roles = nil
		for _, r := range splitRoles(who.roles) {
			if _, granted := own.Roles[r]; granted {
				roles = append(roles, r)
			}
		}
	}
	a.parts = append([]*store.Account{own}, rolesWithin(c, roles)...)
	a.all = a.global()&store.GlobalPrivileges == store.GlobalPrivileges
	return a
}

// rolesWithin lists the roles and those granted to them.
func rolesWithin(c *store.Catalog, roles []store.AccountName) (out []*store.Account) {
	seen := map[store.AccountName]bool{}
	var add func(n store.AccountName)
	add = func(n store.AccountName) {
		r := c.Account(n)
		if r == nil || seen[n] {
			return
		}
		seen[n] = true
		out = append(out, r)
		for _, in := range sortedNames(r.Roles) {
			add(in)
		}
	}
	for _, n := range roles {
		add(n)
	}
	return out
}

func sortedNames[V any](m map[store.AccountName]V) []store.AccountName {
	return slices.SortedFunc(maps.Keys(m), compareNames)
}

func compareNames(a, b store.AccountName) int {
	return cmp.Or(strings.Compare(a.User, b.User), strings.Compare(a.Host, b.Host))
}

// joinRoles writes a list of roles like CURRENT_ROLE().
func joinRoles(list []store.AccountName) string {
	var parts []string
	for _, n := range list {
		parts = append(parts, quotedName(n))
	}
	return strings.Join(parts, ",")
}

func splitRoles(text string) (out []store.AccountName) {
	l := &lexer{text: text}
	for t := l.next(); t.kind != 0; t = l.next() {
		if t.kind == 'q' {
			n := store.AccountName{User: t.name()}
			host := l.next()
			n.Host = token{kind: 'q', text: host.text[1:]}.name()
			out = append(out, n)
		}
	}
	return out
}

func quotedName(n store.AccountName) string { return quoteName(n.User) + "@" + quoteName(n.Host) }

func (a *rights) global() (p store.Privilege) {
	for _, x := range a.parts {
		p |= x.Global
	}
	return p
}

// dynamic reports whether one of the dynamic privileges is there.
func (a *rights) dynamic(names ...string) bool {
	return slices.ContainsFunc(a.parts, func(x *store.Account) bool {
		return slices.ContainsFunc(names, func(n string) bool { _, has := x.Dynamic[n]; return has })
	})
}

// anywhere reports whether one of the privileges is there for anything at all.
func (a *rights) anywhere(p store.Privilege) bool {
	return a.all || slices.ContainsFunc(a.parts, func(x *store.Account) bool {
		has := x.Global
		for _, g := range x.Schemas {
			has |= g
		}
		for _, tables := range x.Tables {
			for _, g := range tables {
				has |= g.All
			}
		}
		return has&p != 0
	})
}

func (a *rights) mayGrant(dynamic string) bool {
	return slices.ContainsFunc(a.parts, func(x *store.Account) bool { return x.Dynamic[dynamic] })
}

func (a *rights) schema(name string) (p store.Privilege) {
	for _, x := range a.parts {
		if p |= x.Global | x.OnSchema(name); x.Dynamic["DELETE_HISTORY"] || x.Global&store.TablePrivileges == store.TablePrivileges {
			p |= store.DeleteHistory
		}
	}
	return p
}

// table returns the privileges on all of a table, and for some of its columns.
func (a *rights) table(schema, name string) (all store.Privilege, columns []map[string]store.Privilege) {
	all = a.schema(schema)
	for _, x := range a.parts {
		if g, found := x.Tables[schema][name]; found {
			all |= g.All
			if len(g.Columns) > 0 {
				columns = append(columns, g.Columns)
			}
		}
	}
	return all, columns
}

func (a *rights) routine(schema, kind, name string) store.Privilege {
	p := a.schema(schema)
	for _, x := range a.parts {
		p |= x.Routines[schema][store.RoutineKey(kind, name)]
	}
	return p & (store.RoutinePrivileges | store.GrantOption)
}

// sees reports whether the identity has any privilege for a schema or a part
// of it.
func (a *rights) sees(schema string) bool {
	if a.all || strings.EqualFold(schema, "information_schema") || a.schema(schema)&(store.SchemaPrivileges|store.ShowDatabases) != 0 {
		return true
	}
	return slices.ContainsFunc(a.parts, func(x *store.Account) bool { return len(x.Tables[schema]) > 0 || len(x.Routines[schema]) > 0 })
}

// client is how error messages about tables name who is denied.
func (a *rights) client() string { return "'" + a.name.User + "'@'" + a.from + "'" }

func (a *rights) needGlobal(names string, p store.Privilege, dynamic ...string) error {
	if a.global()&p != 0 || a.dynamic(dynamic...) {
		return nil
	}
	return mysql.NewDefaultError(mysql.ER_SPECIFIC_ACCESS_DENIED_ERROR, names)
}

func (a *rights) deniedSchema(schema string) error {
	return mysql.NewDefaultError(mysql.ER_DBACCESS_DENIED_ERROR, a.name.User, a.name.Host, schema)
}

func (a *rights) needSchema(p store.Privilege, schema string) error {
	if a.all || a.schema(schema)&p == p {
		return nil
	}
	return a.deniedSchema(schema)
}

// needAny checks for any privilege in a schema.
func (a *rights) needAny(schema string) error {
	if a.sees(schema) {
		return nil
	}
	return a.deniedSchema(schema)
}

func (a *rights) needTable(p store.Privilege, schema, name string) error {
	if a.all {
		return nil
	}
	have, _ := a.table(schema, name)
	if have&p == p {
		return nil
	}
	return a.deniedTable((p &^ have).String(), name)
}

func (a *rights) deniedTable(command, table string) error {
	return mysql.NewError(mysql.ER_TABLEACCESS_DENIED_ERROR, command+" command denied to user "+a.client()+" for table '"+table+"'")
}

func (a *rights) needRoutine(p store.Privilege, schema, kind, name string) error {
	if a.all || a.routine(schema, kind, name)&p == p {
		return nil
	}
	return mysql.NewError(mysql.ER_PROCACCESS_DENIED_ERROR, strings.ToLower(p.String())+" command denied to user "+a.name.Quoted()+" for routine '"+schema+"."+name+"'")
}

// readsRoutine reports whether the identity may see the text of a routine.
func (a *rights) readsRoutine(r *store.Routine) bool {
	return a.all || a.global()&store.Select != 0 || a.dynamic("SHOW_ROUTINE") || r.Definer == a.name.String()
}

// guard is what an identity may do with a table or view that a statement names.
type guard struct {
	*rights
	schema, name string
	all          store.Privilege
	columns      []map[string]store.Privilege
	names        []string     // of the source's columns in this table; none: ""
	within       *store.Table // the view that refers to it, if any
}

// guard returns nil if everything is allowed.
func (a *rights) guard(schema, name string, t *store.Table) *guard {
	if a.all || t != nil && t.Temporary {
		return nil
	}
	g := &guard{rights: a, schema: schema, name: name}
	g.all, g.columns = a.table(schema, name)
	return g
}

func (g *guard) error(err error) error {
	if g.within != nil {
		return mysql.NewDefaultError(mysql.ER_VIEW_INVALID, g.within.Schema, g.within.Name)
	}
	return err
}

func (g *guard) column(p store.Privilege, name string) bool {
	if g.all&p == p {
		return true
	}
	have := g.all
	for _, m := range g.columns {
		have |= m[strings.ToLower(name)]
	}
	return have&p == p
}

// some reports whether p is allowed for the table or at least one column.
func (g *guard) some(p store.Privilege) bool {
	return g.all&p == p || slices.ContainsFunc(g.columns, func(m map[string]store.Privilege) bool {
		for _, have := range m {
			if have&p == p {
				return true
			}
		}
		return false
	})
}

func (g *guard) need(p store.Privilege) error {
	if g == nil || g.some(p) {
		return nil
	}
	return g.error(g.deniedTable(p.String(), g.name))
}

func (a *rights) deniedColumn(p store.Privilege, column, table string) error {
	return mysql.NewError(mysql.ER_COLUMNACCESS_DENIED_ERROR, p.String()+" command denied to user "+a.client()+" for column '"+column+"' in table '"+table+"'")
}

// protect notes on the columns of src which ones cannot be read.
func (src *source) protect(g *guard) {
	if g == nil {
		return
	}
	g.names = make([]string, len(src.cols))
	for i := range src.cols {
		c := &src.cols[i]
		if c.hidden {
			continue
		}
		if g.names[i] = c.name; !g.column(store.Select, c.name) && c.secret == nil {
			c.secret = g.error(g.deniedColumn(store.Select, c.name, g.name))
		}
	}
	src.guards = append(src.guards, g)
}

// need checks a privilege on the table and the views through which it is named.
func (src *source) need(p store.Privilege) error {
	for i := len(src.guards) - 1; i >= 0; i-- {
		if err := src.guards[i].need(p); err != nil {
			return err
		}
	}
	return nil
}

func (src *source) needColumn(p store.Privilege, col int) error {
	for i := len(src.guards) - 1; i >= 0; i-- {
		g := src.guards[i]
		if col < len(g.names) && g.names[col] != "" && !g.column(p, g.names[col]) {
			return g.error(g.deniedColumn(p, g.names[col], g.name))
		}
	}
	return nil
}

// may checks what a statement does with a table that is not there, so that the
// error does not tell who has no rights.
func (p *planner) may(n *ast.TableName, want store.Privilege) error {
	if schema := cmp.Or(n.Schema.O, p.schema); schema != "" && p.access != nil {
		return p.access.guard(schema, n.Name.O, nil).need(want)
	}
	return nil
}

// visible returns the part of a catalog that SHOW and information_schema list:
// that for which there is any privilege.
func (a *rights) visible(c *store.Catalog) *store.Catalog {
	if a.all {
		return c
	}
	if a.of == c {
		return a.shown
	}
	out := &store.Catalog{Schemas: map[string]*store.Schema{}, Accounts: c.Accounts, Compat: c.Compat}
	for name, s := range c.Schemas {
		if !a.sees(name) && a.global()&store.ShowDatabases == 0 {
			continue
		}
		in := &store.Schema{Name: name, Collation: s.Collation, Tables: map[string]*store.Table{}, Routines: map[string]*store.Routine{}}
		out.Schemas[name] = in
		for n, t := range s.Tables {
			if t = a.shownTable(t); t != nil {
				in.Tables[n] = t
			}
		}
		for key, r := range s.Routines {
			if a.readsRoutine(r) {
				in.Routines[key] = r
			} else if a.routine(name, r.Kind, r.Name) != 0 || a.schema(name)&store.CreateRoutine != 0 {
				closed := *r
				closed.Closed = true
				in.Routines[key] = &closed
			}
		}
	}
	a.of, a.shown = c, out
	return out
}

// shownTable returns what may be known about a table, or nil.
func (a *rights) shownTable(t *store.Table) *store.Table {
	g := a.guard(t.Schema, t.Name, t)
	if g == nil {
		return t
	}
	some := g.all&store.TablePrivileges != 0
	out := *t
	if !some {
		out.Columns = slices.Clone(t.Columns)
		for i, c := range t.Columns {
			if columnsAllowed(g, c.Name) != 0 {
				some = true
			} else if !c.Hidden {
				own := *c
				own.Hidden = true
				out.Columns[i] = &own
			}
		}
	}
	if !some {
		return nil
	}
	if g.all&store.TriggerPrivilege == 0 {
		out.Triggers = nil
	}
	if t.View != nil && g.all&store.ShowView == 0 {
		v := *t.View
		v.Query, out.View = "", &v
	}
	return &out
}

func columnsAllowed(g *guard, name string) store.Privilege {
	if g == nil {
		return store.ColumnPrivileges
	}
	p := g.all
	for _, m := range g.columns {
		p |= m[strings.ToLower(name)]
	}
	return p & store.ColumnPrivileges
}

// columnPrivileges is the column "Privileges" of SHOW FULL COLUMNS.
func (a *rights) columnPrivileges(t *store.Table) func(column string) string {
	g := a.guard(t.Schema, t.Name, t)
	return func(column string) string {
		return strings.ToLower(strings.Join(columnsAllowed(g, column).Names(), ","))
	}
}

// routineBody is what the reader may see of a routine.
func routineBody(r *store.Routine) any {
	if r.Closed {
		return nil
	}
	return r.Body
}

// rights returns what the current identity may do now.
func (s *Session) rights() (*rights, error) {
	c, err := s.current()
	if err != nil {
		return nil, err
	}
	return s.accessIn(c), nil
}

// authorize checks the privileges for a statement other than DML, as far as they
// do not depend on what it does in detail.
func (s *Session) authorize(n ast.StmtNode) error {
	switch n.(type) {
	case ast.DDLNode, *ast.FlushStmt, *ast.AnalyzeTableStmt:
	default:
		return nil // the statement itself knows, or needs none
	}
	a, err := s.rights()
	if err != nil || a.all {
		return err
	}
	table := func(n *ast.TableName, p store.Privilege) error {
		schema, name, err := s.tableName(n)
		if err != nil || s.temps.Table(schema, name) != nil {
			return err
		}
		return a.needTable(p, schema, name)
	}
	referred := func(list []*ast.Constraint) error {
		for _, k := range list {
			if k != nil && k.Tp == ast.ConstraintForeignKey && k.Refer != nil {
				if err := table(k.Refer.Table, store.References); err != nil {
					return err
				}
			}
		}
		return nil
	}
	switch x := n.(type) {
	case *ast.CreateDatabaseStmt:
		return a.needSchema(store.Create, x.Name.O)
	case *ast.DropDatabaseStmt:
		return a.needSchema(store.Drop, x.Name.O)
	case *ast.CreateSequenceStmt:
		return table(x.Name, store.Create)
	case *ast.AlterSequenceStmt:
		return table(x.Name, store.Alter)
	case *ast.DropSequenceStmt:
		for _, t := range x.Sequences {
			if err := table(t, store.Drop); err != nil {
				return err
			}
		}
		return nil
	case *ast.AlterDatabaseStmt:
		if x.AlterDefaultDatabase {
			return a.needSchema(store.Alter, s.schema)
		}
		return a.needSchema(store.Alter, x.Name.O)
	case *ast.CreateTableStmt:
		schema, name, err := s.tableName(x.Table)
		if err != nil {
			return err
		}
		if temporary(n) {
			err = a.needSchema(store.CreateTemporary, schema)
		} else if x.Select != nil {
			err = a.needTable(store.Create|store.Insert, schema, name)
		} else {
			err = a.needTable(store.Create, schema, name)
		}
		if err == nil && x.ReferTable != nil {
			err = table(x.ReferTable, store.Select)
		}
		return cmp.Or(err, referred(x.Constraints))
	case *ast.DropTableStmt:
		for _, t := range x.Tables {
			if temporary(n) {
				break
			}
			if err := table(t, store.Drop); err != nil {
				return err
			}
		}
		return nil
	case *ast.CreateViewStmt:
		p := store.CreateView
		if x.OrReplace {
			p |= store.Drop
		}
		return table(x.ViewName, p)
	case *ast.CreateIndexStmt:
		return table(x.Table, store.IndexPrivilege)
	case *ast.DropIndexStmt:
		return table(x.Table, store.IndexPrivilege)
	case *ast.TruncateTableStmt:
		return table(x.Table, store.Drop)
	case *ast.AnalyzeTableStmt:
		return table(x.TableNames[0], store.Select|store.Insert)
	case *ast.AlterTableStmt:
		need := partitionPrivileges(x)
		if err := table(x.Table, need); err != nil {
			return err
		}
		for _, spec := range x.Specs {
			var err error
			if spec.Tp == ast.AlterTableRenameTable {
				if err = table(x.Table, store.Drop); err == nil {
					err = table(spec.NewTable, store.Create|store.Insert)
				}
			} else if spec.Tp == ast.AlterTableExchangePartition {
				err = table(spec.NewTable, need)
			} else if with := convertedTable(spec); with != nil {
				err = table(with, need)
			} else if spec.Constraint != nil {
				err = referred([]*ast.Constraint{spec.Constraint})
			}
			if err != nil {
				return err
			}
			if err := referred(spec.NewConstraints); err != nil {
				return err
			}
		}
		return nil
	case *ast.RenameTableStmt:
		for _, r := range x.TableToTables {
			if err := table(r.OldTable, store.Alter|store.Drop); err != nil {
				return err
			}
			if err := table(r.NewTable, store.Create|store.Insert); err != nil {
				return err
			}
		}
		return nil
	case *ast.FlushStmt:
		what := "FLUSH_TABLES"
		switch x.Tp {
		case ast.FlushPrivileges:
			what = "FLUSH_PRIVILEGES"
		case ast.FlushStatus:
			what = "FLUSH_STATUS"
		}
		return a.needGlobal("RELOAD or "+what, store.Reload, what)
	}
	return a.needGlobal("SUPER", store.Super)
}

// mayDefine checks whether the current identity can create something that runs
// with the rights of another account.
func (s *Session) mayDefine(definer string) error {
	a, err := s.rights()
	if err != nil {
		return err
	}
	n := store.ParseAccountName(definer)
	if n == a.name {
		return nil
	}
	if err := a.needGlobal("SUPER or SET_ANY_DEFINER", store.Super, "SET_ANY_DEFINER"); err != nil {
		return err
	}
	c, err := s.current()
	if err != nil {
		return err
	}
	other := definerAccount(c, n)
	if other != nil && other.Name == a.name {
		return nil
	}
	if other == nil {
		if err := a.needGlobal("SUPER or ALLOW_NONEXISTENT_DEFINER", store.Super, "ALLOW_NONEXISTENT_DEFINER"); err != nil {
			return err
		}
		code := uint16(mysql.ER_NO_SUCH_USER)
		if s.maria() {
			code = 1446
		}
		s.note("Note", code, "The user specified as a definer ("+n.Quoted()+") does not exist")
		return nil
	}
	if _, system := other.Dynamic["SYSTEM_USER"]; system {
		return a.needGlobal("SYSTEM_USER", 0, "SYSTEM_USER")
	}
	return nil
}
