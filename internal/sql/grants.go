package sql

import (
	"cmp"
	"maps"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// grantSpec is what GRANT and REVOKE are about.
type grantSpec struct {
	all     bool
	static  store.Privilege
	columns []columnGrant
	dynamic []string

	level        byte // *.* 'g', schema.* 's', a table 't' or a routine 'r'
	schema, name string
	kind         string // of the routine
}

type columnGrant struct {
	p    store.Privilege
	name string
}

// staticNames are the privileges as statements write them, longer names first.
var staticNames = func() (out [][]string) {
	for _, name := range (store.GlobalPrivileges | store.GrantOption).Names() {
		out = append(out, strings.Fields(name))
	}
	slices.SortStableFunc(out, func(a, b []string) int { return cmp.Compare(len(b), len(a)) })
	return out
}()

func privilegeNamed(name string) store.Privilege {
	for _, p := range (store.GlobalPrivileges | store.GrantOption).Each() {
		if p.String() == name {
			return p
		}
	}
	return 0
}

// privileges reads a list of privileges or of roles; which of them it is shows
// when it ends with ON.
func (p *spParser) privileges() (g grantSpec, roles []store.AccountName) {
	var words []string // may be dynamic privileges
	static := false
item:
	for {
		if p.accept("ALL") {
			p.accept("PRIVILEGES")
			g.all, static = true, true
		} else if p.accept("USAGE") {
			static = true
		} else if dynamic, one := p.mariaPrivilege(); dynamic != "" || one != 0 {
			static = true
			if g.static |= one; dynamic != "" {
				g.dynamic = append(g.dynamic, dynamic)
			}
		} else {
			for _, name := range staticNames {
				if !p.accept(name...) {
					continue
				}
				one := privilegeNamed(strings.Join(name, " "))
				static = true
				if one&store.ColumnPrivileges == 0 || !p.accept("(") {
					g.static |= one
				} else {
					for {
						g.columns = append(g.columns, columnGrant{one, p.shortName()})
						if !p.accept(",") {
							break
						}
					}
					p.expect(")")
				}
				if p.accept(",") {
					continue item
				}
				break item
			}
			t := p.peek()
			if t.is("PROXY") {
				p.fail(unsupported("proxy users"))
			}
			roles = append(roles, p.accountName())
			words = append(words, strings.ToUpper(t.text))
		}
		if !p.accept(",") {
			break
		}
	}
	if !p.accept("ON") {
		if static {
			if g.all && g.static == store.GrantOption && p.peek().isOne("FROM") {
				return g, nil // REVOKE ALL, GRANT OPTION FROM
			}
			p.syntax()
		}
		return g, roles
	}
	for _, w := range words {
		if w == "SET_USER_ID" && p.s.compat == store.MySQL80 { // has been divided since
			g.dynamic = append(g.dynamic, "SET_ANY_DEFINER", "ALLOW_NONEXISTENT_DEFINER")
			continue
		}
		if !slices.Contains(dynamicPrivileges, w) {
			p.failWith(erDynamicSyntax, "You have an error in your SQL syntax; check the manual that corresponds to your MySQL server version for the right syntax to use")
		}
		g.dynamic = append(g.dynamic, w)
	}
	p.grantLevel(&g)
	return g, nil
}

func (p *spParser) grantLevel(g *grantSpec) {
	switch {
	case p.accept("PROCEDURE"):
		g.level, g.kind = 'r', store.Procedure
	case p.accept("FUNCTION"):
		g.level, g.kind = 'r', store.Function
	case p.peek().is(store.Library) && p.at(1).text != ".":
		p.i++
		g.level, g.kind = 'r', store.Library
	case p.accept("PACKAGE", "BODY"):
		g.level, g.kind = 'r', packageBody
	case p.peek().is("PACKAGE") && !p.at(1).isOne("TO", "FROM") && p.at(1).text != ".":
		p.i++
		g.level, g.kind = 'r', packageSpec
	default:
		g.level = 't'
		if p.accept("*") {
			if p.accept(".") {
				p.expect("*")
				g.level = 'g'
				break
			}
			if g.level, g.schema = 's', p.s.schema; g.schema == "" {
				p.fail(mysql.NewDefaultError(mysql.ER_NO_DB_ERROR))
			}
			break
		}
		if p.accept("TABLE"); p.at(1).text == "." && p.at(2).text == "*" {
			g.level, g.schema = 's', p.shortName()
			p.i += 2
			break
		}
	}
	if g.level == 't' || g.level == 'r' {
		g.schema, g.name = p.qualified()
	}
	bad := func() { p.fail(mysql.NewDefaultError(mysql.ER_ILLEGAL_GRANT_FOR_TABLE)) }
	if g.level == 's' || g.level == 't' {
		n := len(g.dynamic)
		if g.dynamic = slices.DeleteFunc(g.dynamic, func(d string) bool { return d == "DELETE_HISTORY" }); len(g.dynamic) < n {
			g.static |= store.DeleteHistory
		}
	}
	if len(g.dynamic) > 0 && g.level != 'g' {
		p.failWith(erPrivilegeLevel, "Illegal privilege level specified for "+strings.Join(g.dynamic, ","))
	}
	switch g.level {
	case 'g', 's':
		if len(g.columns) > 0 {
			bad()
		}
		if g.level == 's' && g.static&^(store.SchemaPrivileges|store.GrantOption|store.DeleteHistory) != 0 {
			p.fail(mysql.NewDefaultError(mysql.ER_WRONG_USAGE, "DB GRANT", "GLOBAL PRIVILEGES"))
		}
	case 't':
		if g.static&^(store.TablePrivileges|store.GrantOption|store.DeleteHistory) != 0 {
			bad()
		}
	case 'r':
		if g.static&^(store.RoutinePrivileges|store.GrantOption) != 0 || len(g.columns) > 0 {
			bad()
		}
	}
	if g.all {
		g.static |= map[byte]store.Privilege{'g': store.GlobalPrivileges, 's': store.SchemaPrivileges, 't': store.TablePrivileges, 'r': store.RoutinePrivileges}[g.level]
	}
}

func (a *rights) needAdmin(role store.AccountName) error {
	if a.global()&store.Super != 0 || a.dynamic("ROLE_ADMIN") {
		return nil
	}
	for _, x := range a.parts {
		if x.Roles[role] {
			return nil
		}
	}
	return a.needGlobal("WITH ADMIN, ROLE_ADMIN, SUPER", 0)
}

// mayPass checks that whoever runs GRANT or REVOKE has the privileges and may
// give them to others.
func (a *rights) mayPass(g *grantSpec) error {
	want := g.static | store.GrantOption
	switch g.level {
	case 'g':
		if g.static != 0 || g.all || len(g.dynamic) == 0 {
			if a.global()&want != want {
				return mysql.NewDefaultError(mysql.ER_ACCESS_DENIED_ERROR, a.name.User, a.name.Host, "YES")
			}
		}
		for _, d := range g.dynamic {
			if !a.mayGrant(d) {
				return a.needGlobal("GRANT OPTION", 0)
			}
		}
	case 's':
		if a.schema(g.schema)&want != want {
			return a.deniedSchema(g.schema)
		}
	case 't':
		have, columns := a.table(g.schema, g.name)
		lacks := want &^ have
		for _, c := range g.columns {
			got := have
			for _, m := range columns {
				got |= m[strings.ToLower(c.name)]
			}
			lacks |= c.p &^ got
		}
		if lacks&store.GrantOption != 0 {
			return a.deniedTable("GRANT", g.name)
		} else if lacks != 0 {
			return a.deniedTable(lacks.String(), g.name)
		}
	case 'r':
		if a.routine(g.schema, g.kind, g.name)&want != want {
			return mysql.NewError(mysql.ER_PROCACCESS_DENIED_ERROR, "grant command denied to user "+a.name.Quoted()+" for routine '"+g.schema+"."+g.name+"'")
		}
	}
	return nil
}

// exists checks that the object of a GRANT is there.
func (g *grantSpec) exists(c *store.Catalog) error {
	switch g.level {
	case 't':
		t := c.Table(g.schema, g.name)
		if t == nil {
			if g.static&store.Create != 0 {
				return nil
			}
			return mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, g.schema, g.name)
		}
		for _, col := range g.columns {
			if t.Column(col.name) < 0 {
				return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, col.name, g.name)
			}
		}
	case 'r':
		if c.Routine(g.schema, g.kind, g.name) == nil {
			return mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, g.kind, g.name)
		}
	}
	return nil
}

func (p *spParser) grant() *custom {
	g, roles := p.privileges()
	p.expect("TO")
	if roles == nil && p.s.maria() {
		return p.mariaGrant(g)
	}
	to := p.accountNames()
	if roles != nil {
		admin := p.accept("WITH", "ADMIN", "OPTION")
		p.end()
		return grantRoles(roles, to, admin)
	}
	option := p.accept("WITH", "GRANT", "OPTION")
	if p.accept("AS") {
		p.fail(unsupported("GRANT ... AS"))
	}
	p.end()
	return g.statement(to, option, nil)
}

// statement grants it. ready is called for each account before that.
func (spec *grantSpec) statement(to []store.AccountName, option bool, ready func(s *Session, a *rights, all *store.Accounts, i int) error) *custom {
	return accountStatement(func(s *Session, a *rights, c *store.Catalog, all *store.Accounts) error {
		g := *spec
		g.dynamic = slices.Clone(g.dynamic)
		if option && (g.static != 0 || len(g.dynamic) == 0) {
			g.static |= store.GrantOption
		}
		if err := a.mayPass(&g); err != nil {
			return err
		}
		if g.all && g.level == 'g' {
			for _, d := range dynamicPrivileges {
				if a.mayGrant(d) {
					g.dynamic = append(g.dynamic, d)
				}
			}
		}
		if err := g.exists(c); err != nil {
			return err
		}
		for i, n := range to {
			if ready != nil {
				if err := ready(s, a, all, i); err != nil {
					return err
				}
			}
			if all.Get(n) == nil {
				return mysql.NewDefaultError(mysql.ER_CANT_CREATE_USER_WITH_GRANT)
			}
			if err := mayTouch(a, all.Get(n)); err != nil {
				return err
			}
			g.add(all.Edit(n), option)
		}
		return nil
	})
}

func (g *grantSpec) add(x *store.Account, option bool) {
	switch g.level {
	case 'g':
		if x.Global |= g.static; x.Dynamic == nil {
			x.Dynamic = map[string]bool{}
		}
		for _, d := range g.dynamic {
			x.Dynamic[d] = x.Dynamic[d] || option
		}
	case 's':
		if x.Schemas == nil {
			x.Schemas = map[string]store.Privilege{}
		}
		if g.static != 0 {
			x.Schemas[g.schema] |= g.static
		}
	case 't':
		if x.Tables == nil {
			x.Tables = map[string]map[string]store.TableGrant{}
		}
		if x.Tables[g.schema] == nil {
			x.Tables[g.schema] = map[string]store.TableGrant{}
		}
		t := x.Tables[g.schema][g.name]
		t.All |= g.static
		if t.Columns == nil && len(g.columns) > 0 {
			t.Columns = map[string]store.Privilege{}
		}
		for _, c := range g.columns {
			t.Columns[strings.ToLower(c.name)] |= c.p
		}
		if t.All != 0 || len(t.Columns) > 0 {
			x.Tables[g.schema][g.name] = t
		}
	case 'r':
		x.GrantRoutine(g.schema, g.kind, g.name, g.static)
	}
}

func grantRoles(roles, to []store.AccountName, admin bool) *custom {
	return accountStatement(func(s *Session, a *rights, _ *store.Catalog, all *store.Accounts) error {
		for _, r := range roles {
			if err := a.needAdmin(r); err != nil {
				return err
			}
			if all.Get(r) == nil {
				return unknownID(r)
			}
			// Whoever has a role with SYSTEM_USER has that, too.
			if err := mayTouch(a, all.Get(r)); err != nil {
				return err
			}
		}
		for _, n := range to {
			if all.Get(n) == nil {
				return unknownID(n)
			}
			if err := mayTouch(a, all.Get(n)); err != nil {
				return err
			}
			for _, r := range roles {
				if n == r || includes(all, r, n) {
					return mysql.NewError(4027, "User account "+quotedName(n)+" is directly or indirectly granted to the role "+quotedName(r)+". The GRANT would create a loop")
				}
				all.Edit(n).Hold(r, admin)
			}
		}
		return nil
	})
}

// includes reports whether role is granted to the account, maybe through others.
func includes(all *store.Accounts, account, role store.AccountName) bool {
	x := all.Get(account)
	if x == nil {
		return false
	}
	for r := range x.Roles {
		if r == role || includes(all, r, role) {
			return true
		}
	}
	return false
}

func (p *spParser) revoke() *custom {
	quiet := p.accept("IF", "EXISTS")
	g, roles := p.privileges()
	p.expect("FROM")
	from := p.accountNames()
	lenient := p.accept("IGNORE", "UNKNOWN", "USER")
	p.end()
	return accountStatement(func(s *Session, a *rights, _ *store.Catalog, all *store.Accounts) error {
		if roles == nil && g.level != 0 {
			if err := a.mayPass(&g); err != nil {
				return err
			}
		} else if roles == nil && a.needGlobal("", store.CreateUser) != nil && a.needSchema(store.Update, "mysql") != nil {
			return a.needGlobal("CREATE USER", 0)
		}
		for _, r := range roles {
			if err := a.needAdmin(r); err != nil {
				return err
			}
		}
		for _, n := range from {
			x := all.Get(n)
			if x == nil {
				var err error
				switch {
				case roles != nil:
					err = unknownID(n)
				case g.level == 0:
					err = mysql.NewDefaultError(mysql.ER_REVOKE_GRANTS)
				default:
					err = mysql.NewDefaultError(mysql.ER_NONEXISTING_GRANT, n.User, n.Host)
				}
				if !lenient {
					return err
				}
				s.note("Warning", erUserMissing, "Authorization ID "+n.User+" does not exist.")
				continue
			}
			if err := mayTouch(a, x); err != nil {
				return err
			}
			x = all.Edit(n)
			if roles != nil {
				for _, r := range roles {
					delete(x.Roles, r)
					x.DefaultRoles = slices.DeleteFunc(x.DefaultRoles, func(o store.AccountName) bool { return o == r })
				}
				continue
			}
			if g.level == 0 {
				x.Global, x.Dynamic, x.Schemas, x.Tables, x.Routines = 0, nil, nil, nil, nil
				continue
			}
			if err := g.remove(x); err != nil {
				if !quiet {
					return err
				}
				s.noteError("Warning", err)
			}
		}
		return nil
	})
}

func (s *Session) noteError(level string, err error) {
	var my *mysql.MyError
	if asMySQL(err, &my) {
		s.note(level, my.Code, my.Message)
	}
}

func (g *grantSpec) remove(x *store.Account) error {
	n := x.Name
	if g.all && (g.level == 's' || g.level == 't') {
		g.static |= store.DeleteHistory
	}
	switch g.level {
	case 'g':
		x.Global &^= g.static
		for _, d := range g.dynamic {
			delete(x.Dynamic, d)
		}
		if g.all {
			x.Dynamic = nil
		} else if g.static&store.GrantOption != 0 {
			for d := range x.Dynamic {
				x.Dynamic[d] = false
			}
		}
	case 's':
		have, there := x.Schemas[g.schema]
		if have&^g.static != 0 {
			x.Schemas[g.schema] = have &^ g.static
		} else {
			delete(x.Schemas, g.schema)
		}
		if !there || !g.all && g.static&^have != 0 {
			return mysql.NewDefaultError(mysql.ER_NONEXISTING_GRANT, n.User, n.Host)
		}
	case 't':
		t, there := x.Tables[g.schema][g.name]
		have := t.All
		for _, p := range t.Columns {
			have |= p
		}
		missing := !there || !g.all && g.static&^have != 0
		for _, c := range g.columns {
			missing = missing || t.Columns[strings.ToLower(c.name)]&c.p == 0
		}
		if !there {
			return mysql.NewDefaultError(mysql.ER_NONEXISTING_TABLE_GRANT, n.User, n.Host, g.name)
		}
		t.All &^= g.static
		for _, c := range g.columns {
			if name := strings.ToLower(c.name); t.Columns[name] != 0 {
				t.Columns[name] &^= c.p
			}
		}
		for name := range t.Columns {
			if t.Columns[name] &^= g.static; t.Columns[name] == 0 {
				delete(t.Columns, name)
			}
		}
		if x.Tables[g.schema][g.name] = t; t.All == 0 && len(t.Columns) == 0 {
			if delete(x.Tables[g.schema], g.name); len(x.Tables[g.schema]) == 0 {
				delete(x.Tables, g.schema)
			}
		}
		if missing {
			return mysql.NewDefaultError(mysql.ER_NONEXISTING_TABLE_GRANT, n.User, n.Host, g.name)
		}
	case 'r':
		key := store.RoutineKey(g.kind, g.name)
		have, there := x.Routines[g.schema][key]
		if p := have &^ g.static; p != 0 {
			x.Routines[g.schema][key] = p
		} else if delete(x.Routines[g.schema], key); len(x.Routines[g.schema]) == 0 {
			delete(x.Routines, g.schema)
		}
		if !there || !g.all && g.static&^have != 0 {
			return mysql.NewError(erNoRoutineGrant, "There is no such grant defined for user '"+n.User+"' on host '"+n.Host+"' on routine '"+g.name+"'")
		}
	}
	return nil
}

// union adds up the privileges of several accounts. It has the roles of the
// first only.
func union(parts []*store.Account) *store.Account {
	out := &store.Account{Dynamic: map[string]bool{}, Schemas: map[string]store.Privilege{}, Roles: parts[0].Roles}
	for _, x := range parts {
		out.Global |= x.Global
		for d, option := range x.Dynamic {
			out.Dynamic[d] = out.Dynamic[d] || option
		}
		for name, p := range x.Schemas {
			out.Schemas[name] |= p
		}
		for schema, tables := range x.Tables {
			for name, t := range tables {
				g := grantSpec{level: 't', schema: schema, name: name, static: t.All}
				for c, p := range t.Columns {
					g.columns = append(g.columns, columnGrant{p, c})
				}
				g.add(out, false)
			}
		}
		for schema, routines := range x.Routines {
			for key, p := range routines {
				kind, name, _ := strings.Cut(key, " ")
				out.GrantRoutine(schema, kind, name, p)
			}
		}
	}
	return out
}

func sortedKeys[V any](m map[string]V) []string { return slices.Sorted(maps.Keys(m)) }

// columnsWith lists the columns for which p is granted, quoted.
func columnsWith(columns map[string]store.Privilege, p store.Privilege) (out []string) {
	for _, name := range sortedKeys(columns) {
		if columns[name]&p != 0 {
			out = append(out, quoteName(name))
		}
	}
	return out
}

// grantTexts are the statements that SHOW GRANTS lists.
func (s *Session) grantTexts(to *store.Account, parts []*store.Account) (out []string) {
	x := union(parts)
	if s.maria() {
		out = mariaGrants(to, x)
	}
	add := func(what string, on string, option bool) {
		text := "GRANT " + what
		if on != "" {
			text += " ON " + on
		}
		if text += " TO " + s.accountText(to); option {
			text += " WITH GRANT OPTION"
		}
		out = append(out, text)
	}
	names := func(p, all store.Privilege) string {
		if p &^= store.GrantOption; all != 0 && p&all == all {
			return "ALL PRIVILEGES"
		}
		return cmp.Or(p.String(), "USAGE")
	}
	if !s.maria() {
		add(names(x.Global, 0), "*.*", x.Global&store.GrantOption != 0)
	}
	for _, option := range []bool{false, true} {
		var list []string
		for _, d := range sortedKeys(x.Dynamic) {
			if x.Dynamic[d] == option {
				list = append(list, d)
			}
		}
		if list != nil && !s.maria() {
			add(strings.Join(list, ","), "*.*", option)
		}
	}
	for _, schema := range sortedKeys(x.Schemas) {
		p := x.Schemas[schema]
		add(names(p, store.SchemaPrivileges), quoteName(schema)+".*", p&store.GrantOption != 0)
	}
	for _, schema := range sortedKeys(x.Tables) {
		for _, table := range sortedKeys(x.Tables[schema]) {
			t := x.Tables[schema][table]
			text := names(t.All, store.TablePrivileges)
			if len(t.Columns) > 0 && text != "ALL PRIVILEGES" {
				var list []string
				for _, p := range (store.TablePrivileges | store.DeleteHistory).Each() {
					if t.All&p != 0 {
						list = append(list, p.String())
					} else if columns := columnsWith(t.Columns, p); columns != nil {
						list = append(list, p.String()+" ("+strings.Join(columns, ", ")+")")
					}
				}
				text = strings.Join(list, ", ")
			}
			add(text, quoteName(schema)+"."+quoteName(table), t.All&store.GrantOption != 0)
		}
	}
	for _, kind := range []string{store.Procedure, store.Function, store.Library} {
		for _, schema := range sortedKeys(x.Routines) {
			for _, key := range sortedKeys(x.Routines[schema]) {
				if name, is := strings.CutPrefix(key, kind+" "); is {
					p := x.Routines[schema][key]
					add(names(p, 0), kind+" "+quoteName(schema)+"."+quoteName(name), p&store.GrantOption != 0)
				}
			}
		}
	}
	if s.maria() {
		return out
	}
	for _, admin := range []bool{false, true} {
		var list []string
		for _, r := range sortedNames(x.Roles) {
			if x.Roles[r] == admin {
				list = append(list, quotedName(r))
			}
		}
		if list != nil {
			text := "GRANT " + strings.Join(list, ",") + " TO " + quotedName(to.Name)
			if admin {
				text += " WITH ADMIN OPTION"
			}
			out = append(out, text)
		}
	}
	return out
}

func yn(b bool) string {
	if b {
		return "Y"
	}
	return "N"
}

// privilegeColumns are the names of privileges as columns of mysql.user and
// mysql.db, in the order there.
var privilegeColumns = []struct {
	p    store.Privilege
	name string
}{{store.Select, "Select"}, {store.Insert, "Insert"}, {store.Update, "Update"}, {store.Delete, "Delete"}, {store.Create, "Create"}, {store.Drop, "Drop"},
	{store.Reload, "Reload"}, {store.Shutdown, "Shutdown"}, {store.Process, "Process"}, {store.File, "File"}, {store.GrantOption, "Grant"}, {store.References, "References"},
	{store.IndexPrivilege, "Index"}, {store.Alter, "Alter"}, {store.ShowDatabases, "Show_db"}, {store.Super, "Super"}, {store.CreateTemporary, "Create_tmp_table"},
	{store.LockTables, "Lock_tables"}, {store.Execute, "Execute"}, {store.ReplicationSlave, "Repl_slave"}, {store.ReplicationClient, "Repl_client"},
	{store.CreateView, "Create_view"}, {store.ShowView, "Show_view"}, {store.CreateRoutine, "Create_routine"}, {store.AlterRoutine, "Alter_routine"},
	{store.CreateUser, "Create_user"}, {store.EventPrivilege, "Event"}, {store.TriggerPrivilege, "Trigger"}, {store.CreateTablespace, "Create_tablespace"}}

func flags(have, of store.Privilege) (names []string, vals []any) {
	for _, c := range privilegeColumns {
		if of&c.p != 0 {
			names, vals = append(names, c.name+"_priv"), append(vals, yn(have&c.p != 0))
		}
	}
	return names, vals
}

// setText lists privileges as in the SET columns of MySQL's tables.
func setText(p store.Privilege) string {
	var list []string
	for _, one := range p.Each() {
		name := strings.ToLower(one.String())
		if one == store.GrantOption {
			name = "grant"
		}
		words := strings.Fields(name)
		for i, w := range words {
			words[i] = strings.ToUpper(w[:1]) + w[1:]
		}
		list = append(list, strings.Join(words, " "))
	}
	return strings.Join(list, ",")
}

// accountTable returns one of MySQL's tables about accounts, which can only be
// read, or nil.
func (p *planner) accountTable(schema, name string) *listing {
	if schema != "mysql" || p.catalog.Table(schema, name) != nil {
		return nil
	}
	accounts := p.catalog.Accounts
	var rows []store.Row
	orNil := func(s string) any {
		if s == "" {
			return nil
		}
		return s
	}
	switch strings.ToLower(name) {
	case "user":
		maria, more := p.session.maria(), ""
		if maria {
			more = " Password is_role default_role max_statement_time#"
		}
		names, _ := flags(0, store.GlobalPrivileges|store.GrantOption)
		for _, a := range accounts {
			_, vals := flags(a.Global, store.GlobalPrivileges|store.GrantOption)
			kind, lifetime := "", any(nil)
			if a.TLS {
				kind = "ANY"
			}
			if a.Lifetime != nil {
				lifetime = *a.Lifetime
			}
			attributes := ""
			if a.Comment != "" {
				attributes = `{"metadata": ` + a.Comment + "}"
			}
			vals = append(append([]any{a.Name.Host, a.Name.User}, vals...), kind, "", "", "", 0, 0, 0, a.Limits.Connections, a.Plugin, string(a.Hash), yn(a.Expired), timeOf(a.Changed), lifetime,
				yn(a.Locked), yn(a.Global&store.CreateRole != 0), yn(a.Global&store.DropRole != 0), nil, nil, nil, orNil(attributes))
			if maria {
				vals = append(vals, string(a.Hash), yn(a.IsRole()), joinRoleNames(a.DefaultRoles), "0.000000")
			}
			rows = append(rows, listed(vals...))
		}
		return fixed("Host User "+strings.Join(names, " ")+" ssl_type ssl_cipher x509_issuer x509_subject max_questions# max_updates# max_connections# max_user_connections# plugin "+
			"authentication_string password_expired password_last_changed password_lifetime# account_locked Create_role_priv Drop_role_priv Password_reuse_history# "+
			"Password_reuse_time# Password_require_current User_attributes"+more, rows)
	case "db":
		names, _ := flags(0, store.SchemaPrivileges|store.GrantOption)
		for _, a := range accounts {
			for _, schema := range sortedKeys(a.Schemas) {
				_, vals := flags(a.Schemas[schema], store.SchemaPrivileges|store.GrantOption)
				rows = append(rows, listed(append([]any{a.Name.Host, schema, a.Name.User}, vals...)...))
			}
		}
		return fixed("Host Db User "+strings.Join(names, " "), rows)
	case "tables_priv", "columns_priv":
		var columns []store.Row
		for _, a := range accounts {
			for _, schema := range sortedKeys(a.Tables) {
				for _, table := range sortedKeys(a.Tables[schema]) {
					t := a.Tables[schema][table]
					some := store.Privilege(0)
					for _, c := range sortedKeys(t.Columns) {
						some |= t.Columns[c]
						columns = append(columns, listed(a.Name.Host, schema, a.Name.User, table, c, timeOf(a.Changed), setText(t.Columns[c])))
					}
					rows = append(rows, listed(a.Name.Host, schema, a.Name.User, table, "", timeOf(a.Changed), setText(t.All), setText(some)))
				}
			}
		}
		if strings.EqualFold(name, "columns_priv") {
			return fixed("Host Db User Table_name Column_name Timestamp Column_priv", columns)
		}
		return fixed("Host Db User Table_name Grantor Timestamp Table_priv Column_priv", rows)
	case "procs_priv":
		for _, a := range accounts {
			for _, schema := range sortedKeys(a.Routines) {
				for _, key := range sortedKeys(a.Routines[schema]) {
					kind, routine, _ := strings.Cut(key, " ")
					rows = append(rows, listed(a.Name.Host, schema, a.Name.User, routine, kind, "", setText(a.Routines[schema][key]), timeOf(a.Changed)))
				}
			}
		}
		return fixed("Host Db User Routine_name Routine_type Grantor Proc_priv Timestamp", rows)
	case "global_grants":
		for _, a := range accounts {
			for _, d := range sortedKeys(a.Dynamic) {
				rows = append(rows, listed(a.Name.User, a.Name.Host, d, yn(a.Dynamic[d])))
			}
		}
		return fixed("USER HOST PRIV WITH_GRANT_OPTION", rows)
	case "role_edges":
		for _, a := range accounts {
			for _, r := range sortedNames(a.Roles) {
				rows = append(rows, listed(r.Host, r.User, a.Name.Host, a.Name.User, yn(a.Roles[r])))
			}
		}
		return fixed("FROM_HOST FROM_USER TO_HOST TO_USER WITH_ADMIN_OPTION", rows)
	case "servers":
		return p.session.locationTable()
	case "default_roles":
		for _, a := range accounts {
			for _, r := range a.DefaultRoles {
				rows = append(rows, listed(a.Name.Host, a.Name.User, r.Host, r.User))
			}
		}
		return fixed("HOST USER DEFAULT_ROLE_HOST DEFAULT_ROLE_USER", rows)
	}
	return nil
}

// privilegeInformation returns the tables of information_schema about accounts,
// or nil. Who cannot read those of mysql sees only what concerns the own account.
func (p *planner) privilegeInformation(name string) *listing {
	const catalog = "def"
	a := p.access
	accounts := slices.Clone(p.catalog.Accounts)
	slices.SortFunc(accounts, func(x, y *store.Account) int { return compareNames(x.Name, y.Name) })
	if a.schema("mysql")&store.Select == 0 {
		accounts = slices.DeleteFunc(accounts, func(x *store.Account) bool { return x.Name != a.name })
	}
	var rows []store.Row
	each := func(p store.Privilege, add func(name, option string)) {
		option := yesNo(p&store.GrantOption != 0)
		list := (p &^ store.GrantOption).Names()
		if list == nil {
			list = []string{"USAGE"}
		}
		for _, name := range list {
			add(name, option)
		}
	}
	switch name {
	case "USER_PRIVILEGES":
		for _, x := range accounts {
			each(x.Global, func(name, option string) { rows = append(rows, listed(x.Name.Quoted(), catalog, name, option)) })
			for _, d := range sortedKeys(x.Dynamic) {
				rows = append(rows, listed(x.Name.Quoted(), catalog, d, yesNo(x.Dynamic[d])))
			}
		}
		return fixed("GRANTEE TABLE_CATALOG PRIVILEGE_TYPE IS_GRANTABLE", rows)
	case "SCHEMA_PRIVILEGES":
		for _, x := range accounts {
			for _, schema := range sortedKeys(x.Schemas) {
				each(x.Schemas[schema], func(name, option string) { rows = append(rows, listed(x.Name.Quoted(), catalog, schema, name, option)) })
			}
		}
		return fixed("GRANTEE TABLE_CATALOG TABLE_SCHEMA PRIVILEGE_TYPE IS_GRANTABLE", rows)
	case "TABLE_PRIVILEGES", "COLUMN_PRIVILEGES":
		var columns []store.Row
		for _, x := range accounts {
			for _, schema := range sortedKeys(x.Tables) {
				for _, table := range sortedKeys(x.Tables[schema]) {
					t := x.Tables[schema][table]
					if t.All != 0 {
						each(t.All, func(name, option string) {
							rows = append(rows, listed(x.Name.Quoted(), catalog, schema, table, name, option))
						})
					}
					for _, c := range sortedKeys(t.Columns) {
						each(t.Columns[c]|t.All&store.GrantOption, func(name, option string) {
							columns = append(columns, listed(x.Name.Quoted(), catalog, schema, table, c, name, option))
						})
					}
				}
			}
		}
		if name == "COLUMN_PRIVILEGES" {
			return fixed("GRANTEE TABLE_CATALOG TABLE_SCHEMA TABLE_NAME COLUMN_NAME PRIVILEGE_TYPE IS_GRANTABLE", columns)
		}
		return fixed("GRANTEE TABLE_CATALOG TABLE_SCHEMA TABLE_NAME PRIVILEGE_TYPE IS_GRANTABLE", rows)
	case "USER_ATTRIBUTES":
		for _, x := range accounts {
			var attribute any
			if x.Comment != "" {
				attribute = x.Comment
			}
			rows = append(rows, listed(x.Name.User, x.Name.Host, attribute))
		}
		return fixed("USER HOST ATTRIBUTE", rows)
	case "ENABLED_ROLES", "APPLICABLE_ROLES", "ADMINISTRABLE_ROLE_AUTHORIZATIONS", "ROLE_TABLE_GRANTS", "ROLE_COLUMN_GRANTS", "ROLE_ROUTINE_GRANTS":
		return p.roleInformation(name)
	}
	return nil
}

// roleInformation returns the tables of information_schema about the roles of the
// current account and about the roles granted to those.
func (p *planner) roleInformation(name string) *listing {
	const catalog = "def"
	columns, ok := informationOf[p.session.compat].columns[name]
	if !ok {
		return nil
	}
	if len(p.access.parts) == 0 {
		return fixed(columns, nil)
	}
	own, active := p.access.parts[0], p.access.parts[1:]
	var rows []store.Row
	add := func(vals ...any) { rows = append(rows, listed(vals...)) }
	maria := p.session.maria()
	grants := func(p store.Privilege) string {
		var out []string
		for _, n := range p.Names() {
			words := strings.Fields(strings.ToLower(n))
			for i, w := range words {
				words[i] = strings.ToUpper(w[:1]) + w[1:]
			}
			out = append(out, strings.Join(words, " "))
		}
		return strings.TrimSuffix(strings.Join(out, ","), " Option")
	}
	option := func(p store.Privilege) string { return yesNo(p&store.GrantOption != 0) }
	switch name {
	case "ENABLED_ROLES":
		if maria && len(active) == 0 {
			add(nil)
		}
		for _, r := range active {
			_, direct := own.Roles[r.Name]
			switch {
			case maria:
				add(r.Name.User)
			case direct:
				add(r.Name.User, r.Name.Host, yesNo(slices.Contains(own.DefaultRoles, r.Name)), "NO")
			}
		}
	case "APPLICABLE_ROLES", "ADMINISTRABLE_ROLE_AUTHORIZATIONS":
		for i, x := range append([]*store.Account{own}, rolesWithin(p.catalog, sortedNames(own.Roles))...) {
			for _, r := range sortedNames(x.Roles) {
				isDefault := slices.Contains(own.DefaultRoles, r)
				switch {
				case maria && i == 0:
					add(x.Name.String(), r.User, yesNo(x.Roles[r]), yesNo(isDefault))
				case maria:
					add(x.Name.User, r.User, yesNo(x.Roles[r]), nil)
				case x.Roles[r] || name == "APPLICABLE_ROLES":
					add(own.Name.User, own.Name.Host, x.Name.User, x.Name.Host, r.User, r.Host, yesNo(x.Roles[r]), yesNo(isDefault), "NO")
				}
			}
		}
	default: // who granted something is not known
		for _, r := range active {
			for _, schema := range sortedKeys(r.Tables) {
				for _, table := range sortedKeys(r.Tables[schema]) {
					t := r.Tables[schema][table]
					if name == "ROLE_TABLE_GRANTS" && t.All != 0 {
						add(nil, nil, r.Name.User, r.Name.Host, catalog, schema, table, grants(t.All), option(t.All))
					}
					for _, c := range sortedKeys(t.Columns) {
						if name == "ROLE_COLUMN_GRANTS" {
							add(nil, nil, r.Name.User, r.Name.Host, catalog, schema, table, c, grants(t.Columns[c]), option(t.All))
						}
					}
				}
			}
			for _, schema := range sortedKeys(r.Routines) {
				for _, n := range sortedKeys(r.Routines[schema]) {
					if _, routine, _ := strings.Cut(n, " "); name == "ROLE_ROUTINE_GRANTS" {
						g := r.Routines[schema][n]
						add(nil, nil, r.Name.User, r.Name.Host, catalog, schema, routine, catalog, schema, routine, grants(g), option(g))
					}
				}
			}
		}
	}
	return fixed(columns, rows)
}
