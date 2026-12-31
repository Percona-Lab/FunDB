package sql

import (
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// mariaPrivileges are the global privileges of MariaDB that MySQL does not have
// or calls otherwise, in the order of SHOW GRANTS. Those with the same meaning are
// stored as in MySQL.
var mariaPrivileges = []struct {
	name    string
	static  store.Privilege
	dynamic string
}{
	{"BINLOG MONITOR", store.ReplicationClient, ""}, {"DELETE HISTORY", 0, "DELETE_HISTORY"}, {"SET USER", 0, "SET_ANY_DEFINER"}, {"FEDERATED ADMIN", 0, "FEDERATED_ADMIN"},
	{"CONNECTION ADMIN", 0, "CONNECTION_ADMIN"}, {"READ_ONLY ADMIN", 0, "READ_ONLY_ADMIN"}, {"REPLICATION SLAVE ADMIN", 0, "REPLICATION_SLAVE_ADMIN"},
	{"REPLICATION MASTER ADMIN", 0, "REPLICATION_MASTER_ADMIN"}, {"BINLOG ADMIN", 0, "BINLOG_ADMIN"}, {"BINLOG REPLAY", 0, "REPLICATION_APPLIER"},
	{"SLAVE MONITOR", 0, slaveMonitor}, {"SHOW CREATE ROUTINE", 0, "SHOW_ROUTINE"},
	{"REPLICA MONITOR", 0, slaveMonitor}, {"REPLICATION REPLICA ADMIN", 0, "REPLICATION_SLAVE_ADMIN"}, {"REPLICATION REPLICA", store.ReplicationSlave, ""}, // synonyms
}

const slaveMonitor = "SLAVE_MONITOR"

// mariaPrivilege reads one of them.
func (p *spParser) mariaPrivilege() (dynamic string, static store.Privilege) {
	if p.s.maria() {
		for _, x := range mariaPrivileges {
			if p.accept(strings.Fields(x.name)...) {
				return x.dynamic, x.static
			}
		}
	}
	return "", 0
}

// mariaGrant reads the end of GRANT, which can create users and change them.
func (p *spParser) mariaGrant(g grantSpec) *custom {
	specs, names := p.accountSpecs(true)
	yes, no := true, false
	var o accountOptions
	switch {
	case p.accept("REQUIRE", "NONE"):
		o.tls = &no
	case p.accept("REQUIRE", "SSL"):
		o.tls = &yes
	case p.accept("REQUIRE"):
		p.fail(unsupported("this kind of REQUIRE"))
	}
	option := false
	if p.accept("WITH") {
		for option = p.accept("GRANT", "OPTION"); p.perAccount(&o); {
			option = p.accept("GRANT", "OPTION") || option
		}
	}
	p.end()
	for i, u := range specs {
		if u.auth.given && u.auth.plugin == "" { // the usual way, also for users that had another one
			specs[i].auth.plugin = p.s.authPlugin()
		}
	}
	return g.statement(names, option, func(s *Session, a *rights, all *store.Accounts, i int) error {
		x, auth := all.Get(names[i]), specs[i].auth
		if x != nil && !auth.given && o.tls == nil && len(o.limits) == 0 {
			return nil
		}
		if x == nil && !auth.given && s.refusesUsers() {
			return mysql.NewDefaultError(mysql.ER_PASSWORD_NO_MATCH)
		}
		if err := a.needGlobal("CREATE USER", store.CreateUser); err != nil {
			return err
		}
		if x == nil {
			all.Put(&store.Account{Name: names[i], Plugin: s.authPlugin(), Changed: s.now().UTC()})
		} else if err := mayTouch(a, x); err != nil {
			return err
		}
		x = all.Edit(names[i])
		o.apply(x)
		return auth.setPassword(x, s.authPlugin(), s.now().UTC())
	})
}

// refusesUsers tells whether GRANT creates only users with a password.
func (s *Session) refusesUsers() bool {
	mode, err := s.systemVar("sql_mode", false)
	return err != nil || strings.Contains(mode.String(), "NO_AUTO_CREATE_USER")
}

// accountText is the name of an account in statements. Roles have no host in
// MariaDB.
func (s *Session) accountText(a *store.Account) string {
	if s.maria() && a.IsRole() {
		return quoteName(a.Name.User)
	}
	return quotedName(a.Name)
}

func joinRoleNames(roles []store.AccountName) string {
	var list []string
	for _, r := range roles {
		list = append(list, r.User)
	}
	return strings.Join(list, ",")
}

// mariaIdentified is how an account logs in.
func mariaIdentified(a *store.Account) string {
	switch {
	case a.IsRole() || a.Plugin == mysql.AUTH_NATIVE_PASSWORD && len(a.Hash) == 0:
		return ""
	case a.Plugin == mysql.AUTH_NATIVE_PASSWORD:
		return " IDENTIFIED BY PASSWORD '" + string(a.Hash) + "'"
	case len(a.Hash) == 0:
		return " IDENTIFIED VIA " + a.Plugin
	}
	return " IDENTIFIED VIA " + a.Plugin + " USING " + quotedBinary(a.Hash)
}

func mariaUserText(a *store.Account) string {
	text := "CREATE USER " + quotedName(a.Name) + mariaIdentified(a)
	if a.TLS {
		text += " REQUIRE SSL"
	}
	text += limitText(a)
	if a.Locked {
		text += " ACCOUNT LOCK"
	}
	switch {
	case a.Expired:
		text += " PASSWORD EXPIRE"
	case a.Lifetime == nil:
	case *a.Lifetime == 0:
		text += " PASSWORD EXPIRE NEVER"
	default:
		text += " PASSWORD EXPIRE INTERVAL " + itoa(*a.Lifetime) + " DAY"
	}
	return text + quotaText(a)
}

// mariaGrants are the first lines of SHOW GRANTS: the roles, and in one line all
// that is global. x has the privileges of the account to and of its roles.
func mariaGrants(to, x *store.Account) (out []string) {
	name := quotedName(to.Name)
	if to.IsRole() {
		name = quoteName(to.Name.User)
	}
	for _, r := range sortedNames(x.Roles) {
		text := "GRANT " + quoteName(r.User) + " TO " + name
		if x.Roles[r] {
			text += " WITH ADMIN OPTION"
		}
		out = append(out, text)
	}
	const other = store.GrantOption | store.CreateRole | store.DropRole // not in MariaDB's list
	have, all := x.Global&^other, store.GlobalPrivileges&^other
	var list []string
	for _, p := range (have &^ store.ReplicationClient).Each() {
		list = append(list, p.String())
	}
	seen := map[string]bool{}
	for _, m := range mariaPrivileges {
		_, given := x.Dynamic[m.dynamic]
		if (given || m.static&have&store.ReplicationClient != 0) && !seen[m.dynamic] {
			seen[m.dynamic] = true
			list = append(list, m.name)
		}
	}
	if have == all {
		list = []string{"ALL PRIVILEGES"}
	} else if list == nil {
		list = []string{"USAGE"}
	}
	text := "GRANT " + strings.Join(list, ", ") + " ON *.* TO " + name + mariaIdentified(to)
	if to.TLS {
		text += " REQUIRE SSL"
	}
	if x.Global&store.GrantOption != 0 {
		text += " WITH GRANT OPTION"
	}
	return append(out, text)
}
