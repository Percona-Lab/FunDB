package sql

import (
	"cmp"
	"encoding/json"
	"errors"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/auth"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Error numbers of MySQL that the protocol library does not have.
const (
	erUnknownAuthID    = 3523
	erRoleNotGranted   = 3530
	erUserMissing      = 3162
	erUserExists       = 3163
	erNoRoutineGrant   = 1403
	erMustChange       = 1820
	erWrongHash        = 1827
	erPluginNotLoaded  = 1524
	erPrivilegeLevel   = 3619
	erDynamicSyntax    = 1149
	maxUser            = 32
	maxHost            = 255
	digestSize         = 70
	nativePasswordSize = 41
)

// AuthPlugins are the ways to log in that accounts can have.
var AuthPlugins = []string{mysql.AUTH_CACHING_SHA2_PASSWORD, mysql.AUTH_NATIVE_PASSWORD}

// dynamicPrivileges are those of MySQL 9.7, and FunDB's own. Most are about features that
// FunDB does not have; they can be granted so that scripts work.
var dynamicPrivileges = strings.Fields("ALLOW_NONEXISTENT_DEFINER APPLICATION_PASSWORD_ADMIN AUDIT_ABORT_EXEMPT AUDIT_ADMIN AUTHENTICATION_POLICY_ADMIN BACKUP_ADMIN " +
	"BINLOG_ADMIN BINLOG_ENCRYPTION_ADMIN CLONE_ADMIN CONNECTION_ADMIN " + jsPrivilege + " ENCRYPTION_KEY_ADMIN FIREWALL_EXEMPT FLUSH_OPTIMIZER_COSTS FLUSH_PRIVILEGES FLUSH_STATUS " +
	"FLUSH_TABLES FLUSH_USER_RESOURCES GROUP_REPLICATION_ADMIN GROUP_REPLICATION_STREAM INNODB_REDO_LOG_ARCHIVE INNODB_REDO_LOG_ENABLE OPTIMIZE_LOCAL_TABLE " +
	"PASSWORDLESS_USER_ADMIN PERSIST_RO_VARIABLES_ADMIN REPLICATION_APPLIER REPLICATION_SLAVE_ADMIN RESOURCE_GROUP_ADMIN RESOURCE_GROUP_USER ROLE_ADMIN " +
	exportPrivilege + " CREATE_SPATIAL_REFERENCE_SYSTEM SENSITIVE_VARIABLES_OBSERVER SERVICE_CONNECTION_ADMIN SESSION_VARIABLES_ADMIN SET_ANY_DEFINER SHOW_ROUTINE SYSTEM_USER SYSTEM_VARIABLES_ADMIN " +
	"TABLE_ENCRYPTION_ADMIN TELEMETRY_LOG_ADMIN TRANSACTION_GTID_TAG XA_RECOVER_ADMIN")

// HashPassword returns what is stored for a password.
func HashPassword(plugin, password string) ([]byte, error) {
	if password == "" {
		return nil, nil
	}
	switch plugin {
	case mysql.AUTH_NATIVE_PASSWORD:
		return []byte(mysql.EncodePasswordHex(mysql.NativePasswordHash([]byte(password)))), nil
	case mysql.AUTH_CACHING_SHA2_PASSWORD:
		return []byte(auth.NewHashPassword(password, plugin)), nil
	}
	return nil, mysql.NewError(erPluginNotLoaded, "Plugin '"+plugin+"' is not loaded")
}

// Administrator returns an account that may do everything.
func Administrator(name store.AccountName, plugin string, hash []byte) *store.Account {
	a := &store.Account{Name: name, Plugin: plugin, Hash: hash, Changed: time.Now().UTC().Truncate(time.Second),
		Global: store.GlobalPrivileges | store.GrantOption, Dynamic: map[string]bool{}}
	for _, p := range dynamicPrivileges {
		a.Dynamic[p] = true
	}
	return a
}

// passwords are the places where statements have passwords or their hashes.
var passwords = regexp.MustCompile(`(?is)(\bby\s+|\bas\s+|\breplace\s+|\b(?:source_|master_)?password\b[^=']*('[^']*'(@'[^']*')?\s*)?=\s*|\bpassword\s*\(\s*|\bpassword\s+|\busing\s+)('(?:[^'\\]|\\.|'')*'?|"(?:[^"\\]|\\.|"")*"?)`)

// runs are the statements that CREATE BRANCH ... RUN has in a text, where quotes are doubled.
var runs = regexp.MustCompile(`(?is)(\brun\s+)('(?:[^'\\]|\\.|'')*'?|"(?:[^"\\]|\\.|"")*"?)`)

// withoutPasswords is the text of a statement as others may see it.
func withoutPasswords(text string) string {
	text = withoutKeys(text)
	first := (&lexer{text: text}).next()
	if !first.isOne("CREATE", "ALTER", "SET", "GRANT", "CHANGE") {
		return text
	}
	if lower := strings.ToLower(text); !strings.Contains(lower, "identified") && !strings.Contains(lower, "password") {
		return text
	}
	if first.isOne("CREATE") {
		text = runs.ReplaceAllString(text, "$1<secret>")
	}
	return passwords.ReplaceAllString(text, "$1<secret>")
}

// authOption is what follows IDENTIFIED.
type authOption struct {
	given          bool
	plugin         string
	password, hash *string
	retain         bool // RETAIN CURRENT PASSWORD
	discard        bool // DISCARD OLD PASSWORD
}

type accountSpec struct {
	name store.AccountName
	self bool // USER() or CURRENT_USER()
	auth authOption
}

func (p *spParser) accountName() store.AccountName {
	n, _ := p.accountOrSelf()
	return n
}

// accountOrSelf reads user[@host], CURRENT_USER or USER().
func (p *spParser) accountOrSelf() (n store.AccountName, self bool) {
	switch t := p.next(); {
	case t.is("CURRENT_USER"):
		if p.accept("(") {
			p.expect(")")
		}
		return p.s.acting.name, true
	case t.is("USER") && p.accept("(", ")"):
		return p.s.login.Account, true
	case t.kind == 's':
		p.i--
		n.User = p.quoted()
	case t.kind == 'w' || t.kind == 'q':
		n.User = t.name()
	default:
		p.i--
		p.syntax()
	}
	n.Host = "%"
	if t := p.peek(); t.kind == 'v' {
		p.i++
		if n.Host = strings.ToLower(userName(t.text)); n.Host == "" && t.text == "@" {
			p.syntax()
		}
		for strings.IndexAny(t.text, "`'\"") < 0 && p.accept("-") { // the parser takes no names with a -
			n.Host += "-" + p.name()
		}
	}
	if n.Host == "" {
		n.Host = "%"
	}
	if len([]rune(n.User)) > maxUser {
		p.fail(tooLongFor(n.User, "user name", maxUser))
	}
	if len(n.Host) > maxHost {
		p.fail(tooLongFor(n.Host, "host name", maxHost))
	}
	return n, false
}

func tooLongFor(text, what string, limit int) error {
	return mysql.NewDefaultError(mysql.ER_WRONG_STRING_LENGTH, text, what, limit)
}

func (p *spParser) accountNames() (out []store.AccountName) {
	for {
		out = append(out, p.accountName())
		if !p.accept(",") {
			return out
		}
	}
}

func (p *spParser) identified(o *authOption) {
	if !p.accept("IDENTIFIED") {
		if p.accept("DISCARD", "OLD", "PASSWORD") {
			o.discard = true
		}
		return
	}
	o.given = true
	if p.accept("VIA") {
		p.identifiedVia(o)
		return
	}
	if p.accept("BY", "PASSWORD") {
		h := p.quoted()
		o.plugin, o.hash = mysql.AUTH_NATIVE_PASSWORD, &h
		return
	}
	if p.accept("WITH") {
		if t := p.peek(); t.kind == 's' {
			o.plugin = strings.ToLower(p.quoted())
		} else {
			o.plugin = strings.ToLower(p.name())
		}
		if p.accept("AS") {
			h := p.binary()
			o.hash = &h
		}
	}
	if o.hash == nil && p.accept("BY") {
		if p.accept("RANDOM", "PASSWORD") {
			p.fail(unsupported("IDENTIFIED BY RANDOM PASSWORD"))
		}
		text := p.quoted()
		o.password = &text
	} else if o.hash == nil && o.plugin == "" {
		p.syntax()
	}
	if p.accept("REPLACE") {
		p.fail(unsupported("REPLACE in ALTER USER"))
	}
	if p.accept("AND") {
		p.fail(unsupported("logging in with several factors"))
	}
	o.retain = p.accept("RETAIN", "CURRENT", "PASSWORD")
}

// identifiedVia reads MariaDB's plugin [{USING | AS} {PASSWORD('password') | 'hash'}].
func (p *spParser) identifiedVia(o *authOption) {
	if t := p.peek(); t.kind == 's' {
		o.plugin = strings.ToLower(p.quoted())
	} else {
		o.plugin = strings.ToLower(p.name())
	}
	if p.accept("USING") || p.accept("AS") {
		if p.accept("PASSWORD", "(") {
			text := p.quoted()
			p.expect(")")
			o.password = &text
		} else {
			h := p.quoted()
			o.hash = &h
		}
	}
	if p.accept("OR") {
		p.fail(unsupported("several ways to log in"))
	}
}

// binary reads a text or a hexadecimal number.
func (p *spParser) binary() string {
	if t := p.peek(); t.kind == 'w' {
		p.i++
		v, err := p.s.evaluateText(t.text)
		if err != nil {
			p.fail(err)
		}
		return v.String()
	}
	return p.quoted()
}

// options are what follows the names in CREATE USER and ALTER USER.
type accountOptions struct {
	roles     []store.AccountName
	setRoles  bool
	tls       *bool
	locked    *bool
	expired   *bool
	lifetime  *int
	setLife   bool
	attribute *string
	limits    []func(*store.TenantLimits)
}

func (p *spParser) accountOptions() (o accountOptions) {
	yes, no := true, false
	if p.accept("DEFAULT", "ROLE") {
		o.setRoles, o.roles = true, p.accountNames()
	}
	if p.accept("REQUIRE") {
		switch {
		case p.accept("NONE"):
			o.tls = &no
		case p.accept("SSL"):
			o.tls = &yes
		default:
			p.fail(unsupported("this kind of REQUIRE"))
		}
	}
	number := p.wholeNumber
	if p.accept("WITH") {
		for p.perAccount(&o) {
		}
	}
	for {
		switch {
		case p.perAccount(&o):
		case p.accept("PASSWORD", "EXPIRE"):
			switch {
			case p.accept("NEVER"):
				o.lifetime, o.setLife = new(int), true
			case p.accept("DEFAULT"):
				o.lifetime, o.setLife = nil, true
			case p.accept("INTERVAL"):
				n := number()
				p.expect("DAY")
				if n < 1 || n > 65535 {
					p.fail(mysql.NewDefaultError(mysql.ER_WRONG_VALUE, "DAY", itoa(n)))
				}
				o.lifetime, o.setLife = &n, true
			default:
				o.expired = &yes
			}
		case p.accept("ACCOUNT", "LOCK"):
			o.locked = &yes
		case p.accept("ACCOUNT", "UNLOCK"):
			o.locked = &no
		case p.accept("PASSWORD", "HISTORY"), p.accept("PASSWORD", "REUSE", "INTERVAL"):
			if !p.accept("DEFAULT") {
				if number() != 0 {
					p.fail(unsupported("a history of passwords"))
				}
				p.accept("DAY")
			}
		case p.accept("PASSWORD", "REQUIRE", "CURRENT"):
			if !p.accept("DEFAULT") && !p.accept("OPTIONAL") {
				p.fail(unsupported("PASSWORD REQUIRE CURRENT"))
			}
		case p.accept("FAILED_LOGIN_ATTEMPTS"), p.accept("PASSWORD_LOCK_TIME"):
			if number() != 0 {
				p.fail(unsupported("locking accounts after failed logins"))
			}
		case p.accept("COMMENT"):
			b, _ := json.Marshal(map[string]string{"comment": p.quoted()})
			text := spaced(string(b))
			o.attribute = &text
		case p.accept("ATTRIBUTE"):
			text := p.quoted()
			if v, err := p.s.evaluateText("CAST(" + quoteText(text) + " AS JSON)"); err != nil {
				p.fail(err)
			} else {
				text = v.String()
			}
			o.attribute = &text
		default:
			return o
		}
	}
}

func (p *spParser) wholeNumber() int {
	v, err := p.s.evaluateText(p.name())
	if err != nil || !v.IsInteger() {
		p.syntax()
	}
	return int(v.N)
}

// perAccount reads one limit per account. FunDB has its own ones for the work of
// statements, those per hour have to be none.
func (p *spParser) perAccount(o *accountOptions) bool {
	limit := func(fn func(*store.TenantLimits)) { o.limits = append(o.limits, fn) }
	switch t := p.peek(); {
	case t.isOne("MAX_QUERIES_PER_HOUR", "MAX_UPDATES_PER_HOUR", "MAX_CONNECTIONS_PER_HOUR", "MAX_STATEMENT_TIME"):
		p.i++
		if p.wholeNumber() != 0 {
			p.fail(unsupported(strings.ToUpper(t.text) + " for an account"))
		}
	case p.accept("MAX_USER_CONNECTIONS"):
		n := p.wholeNumber()
		limit(func(l *store.TenantLimits) { l.Connections = max(n, 0) })
	case p.accept("REQUEST_UNITS"):
		n := min(p.amount(), 1e9)
		limit(func(l *store.TenantLimits) { l.Units = n })
	case p.accept("BURST_REQUEST_UNITS"):
		n := min(p.amount(), 1e9)
		limit(func(l *store.TenantLimits) { l.BurstUnits = n })
	case p.accept("BURST_SECONDS"):
		n := max(min(p.amount(), 30*24*3600), 1)
		limit(func(l *store.TenantLimits) { l.BurstSeconds = n })
	default:
		return false
	}
	return true
}

// spaced writes a JSON object with one member as MySQL does.
func spaced(text string) string { return strings.Replace(text, `":"`, `": "`, 1) }

func (o *accountOptions) apply(a *store.Account) {
	if o.tls != nil {
		a.TLS = *o.tls
	}
	if o.locked != nil {
		a.Locked = *o.locked
	}
	if o.expired != nil {
		a.Expired = *o.expired
	}
	if o.setLife {
		a.Lifetime = o.lifetime
	}
	if o.attribute != nil {
		a.Comment = merged(a.Comment, *o.attribute)
	}
	for _, fn := range o.limits {
		fn(&a.Limits)
	}
	if a.Limits.Units > 0 && a.Limits.BurstSeconds == 0 {
		a.Limits.BurstSeconds = store.DefaultBurstSeconds
	}
}

// merged adds the members of one JSON object to another; null removes one.
func merged(old, added string) string {
	var a, b map[string]json.RawMessage
	if old == "" || json.Unmarshal([]byte(old), &a) != nil || json.Unmarshal([]byte(added), &b) != nil {
		return added
	}
	for k, v := range b {
		if string(v) == "null" {
			delete(a, k)
		} else {
			a[k] = v
		}
	}
	keys := make([]string, 0, len(a))
	for k := range a {
		keys = append(keys, k)
	}
	slices.SortFunc(keys, func(x, y string) int { return cmp.Or(cmp.Compare(len(x), len(y)), strings.Compare(x, y)) })
	var parts []string
	for _, k := range keys {
		name, _ := json.Marshal(k)
		parts = append(parts, string(name)+": "+string(a[k]))
	}
	return "{" + strings.Join(parts, ", ") + "}"
}

// setPassword changes how an account logs in.
func (o *authOption) setPassword(a *store.Account, dflt string, now time.Time) error {
	if o.discard {
		a.Older = nil
	}
	if !o.given {
		return nil
	}
	plugin := cmp.Or(o.plugin, a.Plugin, dflt)
	if !slices.Contains(AuthPlugins, plugin) {
		return mysql.NewError(erPluginNotLoaded, "Plugin '"+plugin+"' is not loaded")
	}
	var hash []byte
	switch {
	case o.hash != nil:
		hash = []byte(*o.hash)
		if valid := plugin == mysql.AUTH_NATIVE_PASSWORD && len(hash) == nativePasswordSize && hash[0] == '*' ||
			plugin == mysql.AUTH_CACHING_SHA2_PASSWORD && len(hash) == digestSize && strings.HasPrefix(*o.hash, "$A$"); !valid && len(hash) > 0 {
			return mysql.NewError(erWrongHash, "The password hash doesn't have the expected format.")
		}
	case o.password != nil:
		var err error
		if hash, err = HashPassword(plugin, *o.password); err != nil {
			return err
		}
	}
	switch {
	case !o.retain:
		if plugin != a.Plugin {
			a.Older = nil
		}
	case plugin != a.Plugin:
		return mysql.NewError(3894, "Current password can not be retained for user '"+a.Name.User+"'@'"+a.Name.Host+"' because authentication plugin is being changed.")
	case len(hash) == 0:
		return mysql.NewError(3895, "Current password can not be retained for user '"+a.Name.User+"'@'"+a.Name.Host+"' because new password is empty.")
	default:
		a.Older = a.Hash
	}
	a.Plugin, a.Hash, a.Changed, a.Expired = plugin, hash, now, false
	return nil
}

func operationFailed(what string, names []store.AccountName) error {
	var list []string
	for _, n := range names {
		list = append(list, n.Quoted())
	}
	return mysql.NewDefaultError(mysql.ER_CANNOT_USER, what, strings.Join(list, ","))
}

// accountStatement returns a statement that changes accounts. run gets a copy of
// them and may run several times.
func accountStatement(run func(s *Session, a *rights, c *store.Catalog, all *store.Accounts) error) *custom {
	var c *custom
	c = customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		notes := len(s.diag)
		err := s.db.ChangeAccounts(func(c *store.Catalog, all *store.Accounts) error {
			s.diag = s.diag[:min(notes, len(s.diag))]
			return run(s, s.accessIn(c), c, all)
		})
		if errors.Is(err, store.ErrTooManyGrants) {
			err = mysql.NewError(mysql.ER_UNKNOWN_ERROR, "FunDB: "+err.Error())
		}
		if err != nil {
			return nil, toMySQL(err)
		}
		if c.password {
			s.login.Expired = false
		}
		return ok(0, 0), nil
	})
	c.kind, c.ddl = "ACCOUNT", true
	return c
}

// mayTouch keeps accounts with SYSTEM_USER from those without.
func mayTouch(a *rights, x *store.Account) error {
	if x == nil {
		return nil
	}
	if _, system := x.Dynamic["SYSTEM_USER"]; system && x.Name != a.name {
		return a.needGlobal("SYSTEM_USER", 0, "SYSTEM_USER")
	}
	return nil
}

// accounts parses statements about accounts whose first word is already read. It
// returns nil if the statement is about something else.
func (p *spParser) accounts(first token) *custom {
	switch {
	case first.is("CREATE") && p.accept("USER"):
		return p.createUser()
	case first.is("ALTER") && p.accept("USER"):
		return p.alterUser()
	case first.is("CREATE") && p.accept("ROLE"):
		quiet := p.accept("IF", "NOT", "EXISTS")
		names := p.accountNames()
		var admins []store.AccountName
		if p.accept("WITH", "ADMIN") {
			admins = p.accountNames()
		}
		p.end()
		return accountStatement(func(s *Session, a *rights, _ *store.Catalog, all *store.Accounts) error {
			if err := a.needGlobal("CREATE USER, CREATE ROLE", store.CreateUser|store.CreateRole); err != nil {
				return err
			}
			err := s.addAccounts("CREATE ROLE", names, quiet, all, func(int) (*store.Account, error) {
				return &store.Account{Plugin: s.authPlugin(), Locked: true, Expired: true}, nil
			})
			for _, n := range admins {
				x := all.Edit(n)
				if err == nil && x == nil {
					return unknownID(n)
				}
				for _, r := range names {
					if err == nil && n != r {
						x.Hold(r, true)
					}
				}
			}
			return err
		})
	case first.is("DROP") && p.peek().isOne("USER", "ROLE"):
		return p.dropAccounts(strings.ToUpper(p.next().text))
	case first.is("RENAME") && p.accept("USER"):
		return p.renameUser()
	case first.is("GRANT"):
		return p.grant()
	case first.is("REVOKE"):
		return p.revoke()
	case first.is("SET") && p.accept("PASSWORD"):
		return p.setPassword()
	case first.is("SET") && p.accept("ROLE"):
		return p.setRole()
	case first.is("SET") && p.accept("DEFAULT", "ROLE"):
		return p.setDefaultRole()
	case first.is("SHOW"):
		return p.showAccount()
	}
	return nil
}

func (s *Session) authPlugin() string { return s.global.PluginFor(s.compat) }

func (s *Session) addAccounts(what string, names []store.AccountName, quiet bool, all *store.Accounts, make func(i int) (*store.Account, error)) error {
	var there []store.AccountName
	for i, n := range names {
		if all.Get(n) != nil {
			if there = append(there, n); quiet {
				s.note("Note", erUserExists, "Authorization ID "+n.Quoted()+" already exists.")
			}
			continue
		}
		x, err := make(i)
		if err != nil {
			return err
		}
		x.Name, x.Changed = n, s.now().UTC().Truncate(time.Second)
		all.Put(x)
	}
	if len(there) > 0 && !quiet {
		return operationFailed(what, there)
	}
	return nil
}

func (p *spParser) accountSpecs(alter bool) (specs []accountSpec, names []store.AccountName) {
	for {
		var u accountSpec
		if u.name, u.self = p.accountOrSelf(); u.self && !alter {
			p.i--
			p.syntax()
		}
		p.identified(&u.auth)
		specs, names = append(specs, u), append(names, u.name)
		if !p.accept(",") {
			return specs, names
		}
	}
}

func (p *spParser) createUser() *custom {
	quiet := p.accept("IF", "NOT", "EXISTS")
	specs, names := p.accountSpecs(false)
	o := p.accountOptions()
	p.end()
	return accountStatement(func(s *Session, a *rights, c *store.Catalog, all *store.Accounts) error {
		if err := a.needGlobal("CREATE USER", store.CreateUser); err != nil {
			return err
		}
		return s.addAccounts("CREATE USER", names, quiet, all, func(i int) (*store.Account, error) {
			x := &store.Account{Name: names[i], Plugin: cmp.Or(specs[i].auth.plugin, s.authPlugin())}
			if err := specs[i].auth.setPassword(x, x.Plugin, s.now().UTC()); err != nil {
				return nil, err
			}
			o.apply(x)
			for _, r := range o.roles {
				if all.Get(r) == nil {
					return nil, unknownID(r)
				}
				if err := a.needAdmin(r); err != nil {
					return nil, err
				}
				if x.Roles == nil {
					x.Roles = map[store.AccountName]bool{}
				}
				x.Roles[r] = false
			}
			x.DefaultRoles = o.roles
			return x, nil
		})
	})
}

func (p *spParser) alterUser() *custom {
	quiet := p.accept("IF", "EXISTS")
	specs, names := p.accountSpecs(true)
	if len(specs) == 1 && p.accept("DEFAULT", "ROLE") {
		return p.defaultRole(names)
	}
	o := p.accountOptions()
	p.end()
	own := true // only the password of whoever runs it
	for _, u := range specs {
		own = own && (u.self || u.name == p.s.login.Account) && !u.auth.retain && !u.auth.discard
	}
	own = own && o.none()
	st := accountStatement(func(s *Session, a *rights, _ *store.Catalog, all *store.Accounts) error {
		if !own {
			if err := a.needGlobal("CREATE USER", store.CreateUser); err != nil {
				return err
			}
		}
		var missing []store.AccountName
		for _, u := range specs {
			if err := mayTouch(a, all.Get(u.name)); err != nil {
				return err
			}
			x := all.Edit(u.name)
			if x == nil {
				if missing = append(missing, u.name); quiet {
					s.note("Note", erUserMissing, "Authorization ID "+u.name.Quoted()+" does not exist.")
				}
				continue
			}
			if err := u.auth.setPassword(x, s.authPlugin(), s.now().UTC()); err != nil {
				return err
			}
			o.apply(x)
		}
		if len(missing) > 0 && !quiet {
			return operationFailed("ALTER USER", missing)
		}
		return nil
	})
	st.password = own
	return st
}

func (o *accountOptions) none() bool {
	return !o.setRoles && o.tls == nil && o.locked == nil && o.expired == nil && !o.setLife && o.attribute == nil && len(o.limits) == 0
}

func (p *spParser) dropAccounts(what string) *custom {
	quiet := p.accept("IF", "EXISTS")
	names := p.accountNames()
	p.end()
	return accountStatement(func(s *Session, a *rights, _ *store.Catalog, all *store.Accounts) error {
		needs, p := "CREATE USER", store.CreateUser
		if what == "ROLE" {
			needs, p = "CREATE USER, DROP ROLE", store.CreateUser|store.DropRole
		}
		if err := a.needGlobal(needs, p); err != nil {
			return err
		}
		var missing []store.AccountName
		for _, n := range names {
			x := all.Get(n)
			if err := mayTouch(a, x); err != nil {
				return err
			}
			if x == nil {
				if missing = append(missing, n); quiet {
					s.note("Note", erUserMissing, "Authorization ID "+n.Quoted()+" does not exist.")
				}
				continue
			}
			all.Drop(n)
		}
		if len(missing) > 0 && !quiet {
			return operationFailed("DROP "+what, missing)
		}
		return nil
	})
}

func (p *spParser) renameUser() *custom {
	var from, to []store.AccountName
	for {
		from = append(from, p.accountName())
		p.expect("TO")
		to = append(to, p.accountName())
		if !p.accept(",") {
			break
		}
	}
	p.end()
	return accountStatement(func(s *Session, a *rights, _ *store.Catalog, all *store.Accounts) error {
		if err := a.needGlobal("CREATE USER", store.CreateUser); err != nil {
			return err
		}
		var failed []store.AccountName
		for i, n := range from {
			x := all.Get(n)
			if err := mayTouch(a, x); err != nil {
				return err
			}
			if x == nil || all.Get(to[i]) != nil {
				failed = append(failed, n)
				continue
			}
			all.Rename(n, to[i])
		}
		if len(failed) > 0 {
			return operationFailed("RENAME USER", failed)
		}
		return nil
	})
}

func (p *spParser) setPassword() *custom {
	n, self := p.s.login.Account, true
	if p.accept("FOR") {
		n, self = p.accountOrSelf()
	}
	if p.accept("TO") {
		p.fail(unsupported("SET PASSWORD TO RANDOM"))
	}
	p.expect("=")
	o := authOption{given: true}
	if hashed := p.accept("PASSWORD", "("); hashed || !p.s.maria() {
		text := p.quoted()
		if o.password = &text; hashed {
			p.expect(")")
		}
	} else if h := p.quoted(); h != "" && (len(h) != nativePasswordSize || h[0] != '*') {
		p.fail(mysql.NewDefaultError(mysql.ER_PASSWD_LENGTH, nativePasswordSize))
	} else {
		o.plugin, o.hash = mysql.AUTH_NATIVE_PASSWORD, &h
	}
	if p.accept("REPLACE") {
		p.fail(unsupported("REPLACE in SET PASSWORD"))
	}
	o.retain = p.accept("RETAIN", "CURRENT", "PASSWORD")
	p.end()
	own := (self || n == p.s.login.Account) && !o.retain
	st := accountStatement(func(s *Session, a *rights, _ *store.Catalog, all *store.Accounts) error {
		x := all.Get(n)
		if !own {
			if a.needGlobal("", store.CreateUser) != nil {
				if err := a.needSchema(store.Update, "mysql"); err != nil {
					return err
				}
			}
			if err := mayTouch(a, x); err != nil {
				return err
			}
		}
		if x == nil {
			return mysql.NewDefaultError(mysql.ER_PASSWORD_NO_MATCH)
		}
		return o.setPassword(all.Edit(n), s.authPlugin(), s.now().UTC())
	})
	st.password = own
	return st
}

func unknownID(n store.AccountName) error {
	return mysql.NewError(erUnknownAuthID, "Unknown authorization ID "+quotedName(n))
}

func notGranted(role, to store.AccountName) error {
	return mysql.NewError(erRoleNotGranted, quotedName(role)+" is not granted to "+quotedName(to))
}

// currentRoles is CURRENT_ROLE().
func (s *Session) currentRoles() string {
	c, err := s.current()
	if err != nil {
		return "NONE"
	}
	own := c.Account(s.acting.name)
	if own == nil {
		return "NONE"
	}
	list := own.DefaultRoles
	if s.acting.own {
		list = splitRoles(s.acting.roles)
	}
	list = slices.DeleteFunc(slices.Clone(list), func(n store.AccountName) bool { _, has := own.Roles[n]; return !has })
	slices.SortFunc(list, compareNames)
	return cmp.Or(joinRoles(list), "NONE")
}

// roleList reads the roles of SET ROLE and SET DEFAULT ROLE.
func (p *spParser) roleList() (kind string, names []store.AccountName) {
	switch {
	case p.accept("NONE"):
		return "NONE", nil
	case p.accept("ALL", "EXCEPT"):
		return "EXCEPT", p.accountNames()
	case p.accept("ALL"):
		return "ALL", nil
	case p.accept("DEFAULT"):
		return "DEFAULT", nil
	}
	return "", p.accountNames()
}

func (p *spParser) setRole() *custom {
	kind, names := p.roleList()
	p.end()
	return customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		a, err := s.rights()
		if err != nil {
			return nil, err
		}
		if len(a.parts) == 0 {
			return nil, unknownID(a.name)
		}
		own := a.parts[0]
		var list []store.AccountName
		switch kind {
		case "DEFAULT":
			s.acting = identity{name: a.name}
			return ok(0, 0), nil
		case "ALL", "EXCEPT":
			for _, n := range sortedNames(own.Roles) {
				if !slices.Contains(names, n) {
					list = append(list, n)
				}
			}
		case "":
			for _, n := range names {
				if _, granted := own.Roles[n]; !granted {
					return nil, notGranted(n, a.name)
				}
			}
			list = names
		}
		s.acting = identity{name: a.name, roles: joinRoles(list), own: true}
		return ok(0, 0), nil
	})
}

func (p *spParser) setDefaultRole() *custom {
	kind, names := p.roleList()
	to := []store.AccountName{p.s.acting.name}
	if p.accept("FOR") || !p.s.maria() && p.accept("TO") {
		to = p.accountNames()
	} else if !p.s.maria() {
		p.expect("TO")
	}
	return p.setDefaults(kind, names, to)
}

// defaultRole reads the end of ALTER USER ... DEFAULT ROLE.
func (p *spParser) defaultRole(to []store.AccountName) *custom {
	kind, names := p.roleList()
	return p.setDefaults(kind, names, to)
}

func (p *spParser) setDefaults(kind string, names, to []store.AccountName) *custom {
	if kind == "DEFAULT" || kind == "EXCEPT" {
		p.syntax()
	}
	p.end()
	return accountStatement(func(s *Session, a *rights, _ *store.Catalog, all *store.Accounts) error {
		if len(to) > 1 || to[0] != a.name {
			if err := a.needGlobal("CREATE USER", store.CreateUser); err != nil {
				return err
			}
		}
		for _, n := range to {
			if all.Get(n) == nil {
				return operationFailed("SET DEFAULT ROLE", []store.AccountName{n})
			}
			if err := mayTouch(a, all.Get(n)); err != nil {
				return err
			}
			x := all.Edit(n)
			list := names
			if kind == "ALL" {
				list = sortedNames(x.Roles)
			}
			for _, r := range list {
				if _, granted := x.Roles[r]; !granted {
					return notGranted(r, n)
				}
			}
			x.DefaultRoles = slices.Clone(list)
		}
		return nil
	})
}

func (p *spParser) showAccount() *custom {
	switch {
	case p.accept("GRANTS"):
		n, self := p.s.acting.name, true
		var using []store.AccountName
		if p.accept("FOR") {
			n, self = p.accountOrSelf()
			if p.accept("USING") {
				using = p.accountNames()
			}
		}
		p.end()
		return customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
			a, err := s.rights()
			if err != nil {
				return nil, err
			}
			own := self || n == a.name
			if !own {
				if err := a.needTable(store.Select, "mysql", "user"); err != nil {
					return nil, err
				}
			}
			c := s.accessFor
			x := c.Account(n)
			if x == nil {
				return nil, mysql.NewDefaultError(mysql.ER_NONEXISTING_GRANT, n.User, n.Host)
			}
			for _, r := range using {
				if _, granted := x.Roles[r]; !granted {
					return nil, notGranted(r, n)
				}
			}
			parts := append([]*store.Account{x}, rolesWithin(c, using)...)
			if self && using == nil {
				parts = a.parts
			}
			rows := []store.Row{}
			for _, g := range s.grantTexts(x, parts) {
				rows = append(rows, listed(g))
			}
			return s.list(fixed("Grants", rows).rename(0, "Grants for "+n.String()), &ast.ShowStmt{}, nil, binary)
		})
	case p.accept("CREATE", "USER"):
		n := p.accountName()
		p.end()
		return customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
			a, err := s.rights()
			if err != nil {
				return nil, err
			}
			if n != a.name {
				if err := a.needTable(store.Select, "mysql", "user"); err != nil {
					return nil, err
				}
			}
			x := s.accessFor.Account(n)
			if x == nil {
				return nil, operationFailed("SHOW CREATE USER", []store.AccountName{n})
			}
			return s.list(fixed("Create", []store.Row{listed(s.createUserText(x))}).rename(0, "CREATE USER for "+n.String()), &ast.ShowStmt{}, nil, binary)
		})
	case p.accept("PRIVILEGES"):
		p.end()
		return customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
			var rows []store.Row
			for _, line := range strings.Split(privilegeList, "\n") {
				f := strings.Split(line, "|")
				rows = append(rows, listed(f[0], f[1], f[2]))
			}
			for _, name := range dynamicPrivileges {
				rows = append(rows, listed(name, "Server Admin", ""))
			}
			return s.list(fixed("Privilege Context Comment", rows), &ast.ShowStmt{}, nil, binary)
		})
	}
	return nil
}

// privilegeList is what SHOW PRIVILEGES tells about the static ones.
const privilegeList = `Alter|Tables|To alter the table
Alter routine|Functions,Procedures|To alter or drop stored functions/procedures
Create|Databases,Tables,Indexes|To create new databases and tables
Create routine|Databases|To use CREATE FUNCTION/PROCEDURE
Create role|Server Admin|To create new roles
Create temporary tables|Databases|To use CREATE TEMPORARY TABLE
Create view|Tables|To create new views
Create user|Server Admin|To create new users
Delete|Tables|To delete existing rows
Drop|Databases,Tables|To drop databases, tables, and views
Drop role|Server Admin|To drop roles
Event|Server Admin|To create, alter, drop and execute events
Execute|Functions,Procedures|To execute stored routines
File|File access on server|To read and write files on the server
Grant option|Databases,Tables,Functions,Procedures|To give to other users those privileges you possess
Index|Tables|To create or drop indexes
Insert|Tables|To insert data into tables
Lock tables|Databases|To use LOCK TABLES (together with SELECT privilege)
Process|Server Admin|To view the plain text of currently executing queries
References|Databases,Tables|To have references on tables
Reload|Server Admin|To reload or refresh tables, logs and privileges
Replication client|Server Admin|To ask where the slave or master servers are
Replication slave|Server Admin|To read binary log events from the master
Select|Tables|To retrieve rows from table
Show databases|Server Admin|To see all databases with SHOW DATABASES
Show view|Tables|To see views with SHOW CREATE VIEW
Shutdown|Server Admin|To shut down the server
Super|Server Admin|To use KILL thread, SET GLOBAL, CHANGE REPLICATION SOURCE, etc.
Trigger|Tables|To use triggers
Create tablespace|Server Admin|To create/alter/drop tablespaces
Update|Tables|To update existing rows
Usage|Server Admin|No privileges - allow connect only`

func (s *Session) createUserText(a *store.Account) string {
	if s.maria() {
		return mariaUserText(a)
	}
	text := "CREATE USER " + quotedName(a.Name) + " IDENTIFIED WITH '" + a.Plugin + "'"
	if len(a.Hash) > 0 {
		text += " AS " + quotedBinary(a.Hash)
	}
	if len(a.DefaultRoles) > 0 {
		text += " DEFAULT ROLE " + joinRoles(a.DefaultRoles)
	}
	text += " REQUIRE "
	if a.TLS {
		text += "SSL"
	} else {
		text += "NONE"
	}
	text += limitText(a) + " PASSWORD EXPIRE"
	switch {
	case a.Expired:
	case a.Lifetime == nil:
		text += " DEFAULT"
	case *a.Lifetime == 0:
		text += " NEVER"
	default:
		text += " INTERVAL " + itoa(*a.Lifetime) + " DAY"
	}
	text += " ACCOUNT "
	if !a.Locked {
		text += "UN"
	}
	text += "LOCK PASSWORD HISTORY DEFAULT PASSWORD REUSE INTERVAL DEFAULT PASSWORD REQUIRE CURRENT DEFAULT"
	if a.Comment != "" {
		text += " ATTRIBUTE " + quoteText(a.Comment)
	}
	return text + quotaText(a)
}

// quotedBinary writes a hash so that it can be used in a statement again.
func quotedBinary(b []byte) string {
	return "'" + strings.NewReplacer(`\`, `\\`, "'", `\'`, "\n", `\n`, "\r", `\r`, "\x00", `\0`, "\x1a", `\Z`).Replace(string(b)) + "'"
}
