package store

import (
	"cmp"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"net/netip"
	"slices"
	"strings"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Privilege is a set of MySQL's static privileges, in the order in which SHOW
// GRANTS lists them. The numbers are stored: new ones can only be added at the
// end.
type Privilege uint64

// The static privileges.
const (
	Select Privilege = 1 << iota
	Insert
	Update
	Delete
	Create
	Drop
	Reload
	Shutdown
	Process
	File
	References
	IndexPrivilege
	Alter
	ShowDatabases
	Super
	CreateTemporary
	LockTables
	Execute
	ReplicationSlave
	ReplicationClient
	CreateView
	ShowView
	CreateRoutine
	AlterRoutine
	CreateUser
	EventPrivilege
	TriggerPrivilege
	CreateTablespace
	CreateRole
	DropRole
	GrantOption
	DeleteHistory // of schemas and tables; there is a dynamic privilege for all of them
	lastPrivilege
)

// What can be granted on each level, apart from GrantOption.
const (
	GlobalPrivileges  = GrantOption - 1
	TablePrivileges   = Select | Insert | Update | Delete | Create | Drop | References | IndexPrivilege | Alter | CreateView | ShowView | TriggerPrivilege
	SchemaPrivileges  = TablePrivileges | CreateTemporary | LockTables | RoutinePrivileges | CreateRoutine | EventPrivilege
	ColumnPrivileges  = Select | Insert | Update | References
	RoutinePrivileges = Execute | AlterRoutine
)

var privilegeNames = []string{"SELECT", "INSERT", "UPDATE", "DELETE", "CREATE", "DROP", "RELOAD", "SHUTDOWN", "PROCESS", "FILE", "REFERENCES", "INDEX", "ALTER",
	"SHOW DATABASES", "SUPER", "CREATE TEMPORARY TABLES", "LOCK TABLES", "EXECUTE", "REPLICATION SLAVE", "REPLICATION CLIENT", "CREATE VIEW", "SHOW VIEW",
	"CREATE ROUTINE", "ALTER ROUTINE", "CREATE USER", "EVENT", "TRIGGER", "CREATE TABLESPACE", "CREATE ROLE", "DROP ROLE", "GRANT OPTION", "DELETE HISTORY"}

// Each lists the single privileges of p.
func (p Privilege) Each() (out []Privilege) {
	for one := Select; one < lastPrivilege; one <<= 1 {
		if p&one != 0 {
			out = append(out, one)
		}
	}
	return out
}

// Names lists the privileges as MySQL spells them.
func (p Privilege) Names() (out []string) {
	for i, name := range privilegeNames {
		if p&(1<<i) != 0 {
			out = append(out, name)
		}
	}
	return out
}

func (p Privilege) String() string { return strings.Join(p.Names(), ", ") }

// AccountName identifies an account: 'user'@'host'. Several accounts may have
// the same user.
type AccountName struct{ User, Host string }

func (n AccountName) String() string { return n.User + "@" + n.Host }

// Quoted returns the name as it appears in error messages.
func (n AccountName) Quoted() string { return "'" + n.User + "'@'" + n.Host + "'" }

// MarshalText makes names usable as keys in JSON.
func (n AccountName) MarshalText() ([]byte, error) { return []byte(n.String()), nil }

// UnmarshalText is the reverse of MarshalText.
func (n *AccountName) UnmarshalText(b []byte) error {
	*n = ParseAccountName(string(b))
	return nil
}

// ParseAccountName splits user@host. Hosts have no @, users may.
func ParseAccountName(text string) AccountName {
	i := strings.LastIndex(text, "@")
	if i < 0 {
		return AccountName{text, "%"}
	}
	return AccountName{text[:i], text[i+1:]}
}

// Account is a user or role with its privileges. Raw passwords are never stored.
type Account struct {
	Name AccountName `json:"-"`

	Plugin string `json:"plugin"`
	Hash   []byte `json:"hash,omitempty"`     // empty: no password
	Older  []byte `json:"retained,omitempty"` // of RETAIN CURRENT PASSWORD

	Locked   bool      `json:"locked,omitempty"`
	Expired  bool      `json:"expired,omitempty"`
	Lifetime *int      `json:"lifetime,omitempty"` // of the password in days, 0: for ever, nil: the default
	Changed  time.Time `json:"changed"`            // the password
	TLS      bool      `json:"tls,omitempty"`      // REQUIRE SSL
	Comment  string    `json:"attribute,omitempty"`
	// Limits are the quotas of the account, which has none for storage.
	Limits TenantLimits `json:"limits,omitzero"`

	Global       Privilege                        `json:"global,omitempty"`
	Dynamic      map[string]bool                  `json:"dynamic,omitempty"` // true: WITH GRANT OPTION
	Schemas      map[string]Privilege             `json:"schemas,omitempty"` // names may be patterns
	Tables       map[string]map[string]TableGrant `json:"tables,omitempty"`
	Routines     map[string]map[string]Privilege  `json:"routines,omitempty"` // by "KIND name"
	Roles        map[AccountName]bool             `json:"roles,omitempty"`    // true: WITH ADMIN OPTION
	DefaultRoles []AccountName                    `json:"default_roles,omitempty"`
}

// TableGrant is what an account may do with a table.
type TableGrant struct {
	All     Privilege            `json:"all,omitempty"`
	Columns map[string]Privilege `json:"columns,omitempty"` // for single columns
}

// IsPattern reports whether the name of a schema in a GRANT stands for several.
func IsPattern(name string) bool {
	for i := 0; i < len(name); i++ {
		switch name[i] {
		case '\\':
			i++
		case '%', '_':
			return true
		}
	}
	return false
}

func withoutEscapes(name string) string {
	return strings.NewReplacer(`\_`, "_", `\%`, "%").Replace(name)
}

// OnSchema returns the privileges granted for a schema. If several patterns
// fit, only the most specific one counts, as in MySQL.
func (a *Account) OnSchema(name string) Privilege {
	if p, found := a.Schemas[name]; found && !IsPattern(name) {
		return p
	}
	best, found := "", false
	for pattern := range a.Schemas {
		if IsPattern(pattern) {
			if !LikePattern(pattern, '\\', Binary)(name) || found && !narrower(pattern, best) {
				continue
			}
		} else if withoutEscapes(pattern) != name {
			continue
		}
		best, found = pattern, true
	}
	return a.Schemas[best]
}

// narrower reports whether pattern a is more specific than b: its first wildcard
// comes later.
func narrower(a, b string) bool {
	first := func(s string) int {
		if !IsPattern(s) {
			return len(s) + 1<<16
		}
		return strings.IndexAny(strings.NewReplacer(`\_`, "xx", `\%`, "xx").Replace(s), "%_")
	}
	return cmp.Or(cmp.Compare(first(b), first(a)), strings.Compare(a, b)) < 0
}

// hostFits reports whether a client from one of the hosts, which are the names
// and addresses of one machine, may use an account of pattern.
func hostFits(pattern string, hosts []string) bool {
	if pattern == "%" || pattern == "" {
		return true
	}
	if base, mask, isNet := strings.Cut(pattern, "/"); isNet {
		return slices.ContainsFunc(hosts, func(h string) bool { return inNetwork(base, mask, h) })
	}
	like := LikePattern(strings.ToLower(pattern), '\\', Binary)
	return slices.ContainsFunc(hosts, func(h string) bool { return like(strings.ToLower(h)) })
}

// inNetwork checks 10.0.0.0/8 and 10.0.0.0/255.0.0.0.
func inNetwork(base, mask, host string) bool {
	ip, err := netip.ParseAddr(host)
	if err != nil {
		return false
	}
	net, err := netip.ParseAddr(base)
	if err != nil || net.Is4() != ip.Is4() {
		return false
	}
	if m, err := netip.ParseAddr(mask); err == nil && m.Is4() && net.Is4() {
		a, b, c := ip.As4(), net.As4(), m.As4()
		for i := range a {
			if a[i]&c[i] != b[i] {
				return false
			}
		}
		return true
	}
	p, err := netip.ParsePrefix(base + "/" + mask)
	return err == nil && p.Contains(ip)
}

// before sorts accounts so that the first one that fits a client is the one it
// gets: exact hosts, then networks, patterns and at last any host.
func (a *Account) before(b *Account) int {
	rank := func(host string) (int, int) {
		switch {
		case host == "%" || host == "":
			return 3, 0
		case strings.Contains(host, "/"):
			return 1, 0
		case IsPattern(host):
			return 2, -strings.IndexAny(host, "%_")
		}
		return 0, 0
	}
	ka, na := rank(a.Name.Host)
	kb, nb := rank(b.Name.Host)
	anonymous := func(n AccountName) int {
		if n.User == "" {
			return 1
		}
		return 0
	}
	return cmp.Or(cmp.Compare(ka, kb), cmp.Compare(na, nb), cmp.Compare(anonymous(a.Name), anonymous(b.Name)),
		strings.Compare(a.Name.Host, b.Name.Host), strings.Compare(a.Name.User, b.Name.User))
}

// Account returns an account, or nil.
func (c *Catalog) Account(n AccountName) *Account {
	for _, a := range c.Accounts {
		if a.Name == n {
			return a
		}
	}
	return nil
}

// Login returns the account for a user from a machine with the given names and
// addresses, or nil.
func (c *Catalog) Login(user string, hosts []string) *Account {
	for _, a := range c.Accounts {
		if (a.Name.User == user || a.Name.User == "") && hostFits(a.Name.Host, hosts) {
			return a
		}
	}
	return nil
}

func (k keyspace) accounts() fdb.Key             { return k.key("m", "u") }
func (k keyspace) account(n AccountName) fdb.Key { return k.key("m", "u", n.User, n.Host) }
func sortAccounts(list []*Account)               { slices.SortFunc(list, (*Account).before) }
func (d *DB) loadAccounts(c *Catalog, kvs []fdb.KeyValue) error {
	for _, kv := range kvs {
		t, err := tuple.Unpack(kv.Key[len(d.ks.accounts()):])
		if err != nil {
			return err
		}
		a := &Account{Name: AccountName{t[0].(string), t[1].(string)}}
		if err := json.Unmarshal(kv.Value, a); err != nil {
			return fmt.Errorf("definition of account %s: %w", a.Name, err)
		}
		c.Accounts = append(c.Accounts, a)
	}
	sortAccounts(c.Accounts)
	return nil
}

// ErrTooManyGrants tells that an account has more privileges than fit in a value
// of FoundationDB.
var ErrTooManyGrants = errors.New("an account cannot have that many privileges on single tables and routines")

// maxAccountSize is below FoundationDB's limit of 100,000 bytes.
const maxAccountSize = 98_000

// Accounts is what ChangeAccounts lets its caller change.
type Accounts struct {
	all     map[AccountName]*Account
	changed map[AccountName]bool
}

// Get returns an account to look at, or nil.
func (a *Accounts) Get(n AccountName) *Account { return a.all[n] }

// Names lists all accounts.
func (a *Accounts) Names() []AccountName {
	return slices.SortedFunc(maps.Keys(a.all), func(a, b AccountName) int {
		return cmp.Or(strings.Compare(a.User, b.User), strings.Compare(a.Host, b.Host))
	})
}

// Edit returns an account to change, or nil.
func (a *Accounts) Edit(n AccountName) *Account {
	old := a.all[n]
	if old == nil || a.changed[n] {
		return old
	}
	b, err := json.Marshal(old)
	own := &Account{Name: n}
	if err == nil {
		err = json.Unmarshal(b, own)
	}
	if err != nil {
		panic(err) // it came from JSON
	}
	a.Put(own)
	return own
}

// Put adds an account.
func (a *Accounts) Put(x *Account) { a.all[x.Name], a.changed[x.Name] = x, true }

// Drop removes an account and, if it is a role, takes it from the others.
func (a *Accounts) Drop(n AccountName) {
	delete(a.all, n)
	a.changed[n] = true
	a.replaceRole(n, nil)
}

// Rename gives an account another name.
func (a *Accounts) Rename(from, to AccountName) {
	x := a.Edit(from)
	delete(a.all, from)
	x.Name = to
	a.Put(x)
	a.replaceRole(from, &to)
}

func (a *Accounts) replaceRole(from AccountName, to *AccountName) {
	for _, n := range a.Names() {
		admin, has := a.all[n].Roles[from]
		if !has {
			continue
		}
		x := a.Edit(n)
		delete(x.Roles, from)
		i := slices.Index(x.DefaultRoles, from)
		if to != nil {
			x.Roles[*to] = admin
			if i >= 0 {
				x.DefaultRoles[i] = *to
			}
		} else if i >= 0 {
			x.DefaultRoles = slices.Delete(x.DefaultRoles, i, i+1)
		}
	}
}

// ChangeAccounts runs fn, maybe several times, and stores what it changes in a
// single transaction.
func (d *DB) ChangeAccounts(fn func(*Catalog, *Accounts) error) error {
	return d.ddl(func(t *Txn, c *Catalog) error { return t.changeAccounts(c, fn) })
}

func (t *Txn) changeAccounts(c *Catalog, fn func(*Catalog, *Accounts) error) error {
	a := &Accounts{map[AccountName]*Account{}, map[AccountName]bool{}}
	for _, x := range c.Accounts {
		a.all[x.Name] = x
	}
	if err := fn(c, a); err != nil {
		return err
	}
	for n := range a.changed {
		x := a.all[n]
		if x == nil {
			t.clear(t.db.ks.account(n))
			t.forgetUnits(n)
			continue
		}
		b, err := json.Marshal(x)
		if err != nil {
			return err
		}
		if len(b) > maxAccountSize {
			return ErrTooManyGrants
		}
		t.set(t.db.ks.account(n), b)
	}
	return nil
}

// forgetRoutines takes away the privileges on dropped routines, so that new ones
// of the same name start without. An empty key stands for all of the schema.
func (t *Txn) forgetRoutines(c *Catalog, schema, key string) error {
	return t.changeAccounts(c, func(_ *Catalog, a *Accounts) error {
		for _, n := range a.Names() {
			of := a.Get(n).Routines[schema]
			if _, has := of[key]; !has && (key != "" || of == nil) {
				continue
			}
			x := a.Edit(n)
			if delete(x.Routines[schema], key); key == "" || len(x.Routines[schema]) == 0 {
				delete(x.Routines, schema)
			}
		}
		return nil
	})
}

// RoutineKey is how Account.Routines names a routine.
func RoutineKey(kind, name string) string { return routineKey(kind, name) }

// Current returns the catalog as of now.
func (d *DB) Current() (*Catalog, error) {
	t, err := d.Begin()
	if err != nil {
		return nil, err
	}
	defer t.Close()
	return t.Catalog()
}

// HasUser reports whether there is an account for a user, from whatever host.
func (c *Catalog) HasUser(user string) bool {
	return slices.ContainsFunc(c.Accounts, func(a *Account) bool { return a.Name.User == user })
}

// GrantRoutine adds privileges on a routine.
func (a *Account) GrantRoutine(schema, kind, name string, p Privilege) {
	if a.Routines == nil {
		a.Routines = map[string]map[string]Privilege{}
	}
	if a.Routines[schema] == nil {
		a.Routines[schema] = map[string]Privilege{}
	}
	a.Routines[schema][routineKey(kind, name)] |= p
}

// IsRole tells whether it was made by CREATE ROLE, as far as one can see: it has
// no password and is locked.
func (a *Account) IsRole() bool { return a.Locked && a.Expired && len(a.Hash) == 0 }

// Hold gives a role to an account, which may pass it on if admin is set.
func (a *Account) Hold(role AccountName, admin bool) {
	if a.Roles == nil {
		a.Roles = map[AccountName]bool{}
	}
	a.Roles[role] = a.Roles[role] || admin
}
