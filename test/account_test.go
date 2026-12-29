package test

import (
	"database/sql"
	"fmt"
	"testing"

	"github.com/go-mysql-org/go-mysql/client"
)

// as connects as another user, with one connection.
func as(t *testing.T, user, password, schema string) *sql.DB {
	t.Helper()
	c, err := sql.Open("mysql", fmt.Sprintf("%s:%s@tcp(%s)/%s?interpolateParams=true", user, password, addr2, schema))
	if err != nil {
		t.Fatal(err)
	}
	c.SetMaxOpenConns(1)
	t.Cleanup(func() { c.Close() })
	return c
}

func TestPrivileges(t *testing.T) {
	c := open(t, true)
	const own, other = "TestPrivileges", "TestPrivileges2"
	exec(t, c, "CREATE DATABASE "+other)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a INT, b INT)")
	exec(t, c, "INSERT INTO t VALUES (1,2,3)")
	exec(t, c, "CREATE TABLE "+other+".x (id INT PRIMARY KEY)")
	exec(t, c, "CREATE VIEW v AS SELECT id, b FROM t")
	exec(t, c, "CREATE SQL SECURITY INVOKER VIEW vi AS SELECT id, b FROM t")
	exec(t, c, "CREATE PROCEDURE p() SELECT b FROM t")
	exec(t, c, "CREATE USER pu IDENTIFIED BY 'one'")
	t.Cleanup(func() { exec(t, c, "DROP DATABASE "+other); exec(t, c, "DROP USER pu") })

	u := as(t, "pu", "one", "")
	want(t, u, []string{"pu@%"}, "SELECT CURRENT_USER()")
	// Without privileges nothing is allowed, or even told.
	for _, q := range []string{
		"SELECT * FROM TestPrivileges.t", "SELECT 1 FROM TestPrivileges.t", "SELECT * FROM TestPrivileges.v",
		"SELECT * FROM TestPrivileges.nosuch", "TABLE TestPrivileges.t", "SELECT (SELECT MAX(a) FROM TestPrivileges.t)",
		"WITH w AS (SELECT * FROM TestPrivileges.t) SELECT * FROM w", "SELECT 1 UNION SELECT a FROM TestPrivileges.t",
		"INSERT INTO TestPrivileges.t VALUES (5,5,5)", "REPLACE INTO TestPrivileges.t VALUES (1,5,5)",
		"UPDATE TestPrivileges.t SET a=1", "DELETE FROM TestPrivileges.t", "TRUNCATE TestPrivileges.t",
		"DROP TABLE TestPrivileges.t", "ALTER TABLE TestPrivileges.t ADD c INT", "CREATE INDEX i ON TestPrivileges.t (a)",
		"CREATE TABLE TestPrivileges.n (a INT)", "SHOW CREATE TABLE TestPrivileges.t",
		"SHOW COLUMNS FROM TestPrivileges.t", "EXPLAIN SELECT * FROM TestPrivileges.t", "SELECT * FROM mysql.user",
	} {
		fails(t, u, 1142, q)
	}
	for _, q := range []string{"USE TestPrivileges", "CREATE DATABASE nn", "DROP DATABASE TestPrivileges", "SHOW TABLES FROM TestPrivileges"} {
		fails(t, u, 1044, q)
	}
	for _, q := range []string{"CREATE USER x", "DROP USER root", "ALTER USER root IDENTIFIED BY 'x'", "CREATE ROLE r", "SET GLOBAL max_connections=5", "FLUSH PRIVILEGES"} {
		fails(t, u, 1227, q)
	}
	fails(t, u, 1370, "CALL TestPrivileges.p()")
	want(t, u, []string{}, "SELECT table_name FROM information_schema.tables WHERE table_schema LIKE 'TestPriv%'")
	want(t, u, []string{}, "SELECT column_name FROM information_schema.columns WHERE table_schema LIKE 'TestPriv%'")

	// Privileges on columns.
	exec(t, c, "GRANT SELECT (id, a), INSERT (id), UPDATE (a) ON t TO pu")
	want(t, u, []string{"1|2"}, "SELECT id, a FROM TestPrivileges.t")
	for _, q := range []string{
		"SELECT b FROM TestPrivileges.t", "SELECT id FROM TestPrivileges.t WHERE b=3", "SELECT id FROM TestPrivileges.t ORDER BY b",
		"SELECT COUNT(b) FROM TestPrivileges.t", "SELECT x.id FROM TestPrivileges.t x JOIN TestPrivileges.t y USING (id, b)",
		"INSERT INTO TestPrivileges.t (id, b) VALUES (7,7)", "UPDATE TestPrivileges.t SET b=1", "UPDATE TestPrivileges.t SET a=b",
		"INSERT INTO TestPrivileges.t (id) VALUES (1) ON DUPLICATE KEY UPDATE b=1", "UPDATE TestPrivileges.t SET a=1 WHERE b=3",
	} {
		fails(t, u, 1143, q)
	}
	fails(t, u, 1142, "SELECT * FROM TestPrivileges.t")
	fails(t, u, 1142, "INSERT INTO TestPrivileges.t VALUES (7,7,7)")
	exec(t, u, "INSERT INTO TestPrivileges.t (id) VALUES (7)")
	exec(t, u, "UPDATE TestPrivileges.t SET a=9 WHERE id=7")
	want(t, u, []string{"id", "a"}, "SELECT column_name FROM information_schema.columns WHERE table_schema='TestPrivileges' ORDER BY ordinal_position")

	// Views and programs run with the rights of their definer unless they say so.
	exec(t, c, "GRANT SELECT ON v TO pu")
	exec(t, c, "GRANT SELECT ON vi TO pu")
	exec(t, c, "GRANT EXECUTE ON PROCEDURE p TO pu")
	want(t, u, []string{"3"}, "SELECT b FROM TestPrivileges.v WHERE id=1")
	fails(t, u, 1356, "SELECT b FROM TestPrivileges.vi WHERE id=1")
	fails(t, u, 1345, "EXPLAIN SELECT b FROM TestPrivileges.v")
	exec(t, u, "CALL TestPrivileges.p()")

	// A prepared statement notices when a privilege is taken away.
	st, err := u.Prepare("SELECT a FROM TestPrivileges.t WHERE id=1")
	if err != nil {
		t.Fatal(err)
	}
	defer st.Close()
	var n int
	if err := st.QueryRow().Scan(&n); err != nil || n != 2 {
		t.Fatal(n, err)
	}
	exec(t, c, "REVOKE SELECT (id, a) ON t FROM pu")
	wantCode(t, st.QueryRow().Scan(&n), 1142, "a prepared SELECT after REVOKE")

	// Roles, and patterns of database names.
	exec(t, c, "CREATE ROLE pr")
	t.Cleanup(func() { exec(t, c, "DROP ROLE IF EXISTS pr") })
	exec(t, c, "GRANT SELECT ON `TestPrivileges_`.* TO pr")
	exec(t, c, "GRANT pr TO pu")
	fails(t, u, 1142, "SELECT * FROM TestPrivileges2.x")
	exec(t, u, "SET ROLE pr")
	want(t, u, []string{}, "SELECT * FROM TestPrivileges2.x")
	fails(t, u, 1142, "INSERT INTO TestPrivileges2.x VALUES (1)")
	exec(t, u, "SET ROLE NONE")
	fails(t, u, 1142, "SELECT * FROM TestPrivileges2.x")
	fails(t, u, 1044, "GRANT SELECT ON TestPrivileges2.* TO pu")
}

func TestAccounts(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	exec(t, c, "CREATE USER acc IDENTIFIED BY 'first', far@'10.0.0.%' IDENTIFIED BY 'x'")
	t.Cleanup(func() { exec(t, c, "DROP USER IF EXISTS acc, acc2, far@'10.0.0.%'") })
	login := func(user, password string, code uint16) {
		t.Helper()
		u := as(t, user, password, "")
		defer u.Close()
		if err := u.Ping(); code != 0 {
			wantCode(t, err, code, "login as "+user)
		} else if err != nil {
			t.Fatal(err)
		}
	}
	for range 2 { // the second time the password is remembered
		login("acc", "first", 0)
		login("acc", "other", 1045)
		login("acc", "", 1045)
	}
	login("far", "x", 1045)
	exec(t, c, "ALTER USER acc IDENTIFIED BY 'second' RETAIN CURRENT PASSWORD")
	login("acc", "first", 0)
	login("acc", "second", 0)
	exec(t, c, "ALTER USER acc DISCARD OLD PASSWORD")
	login("acc", "first", 1045)
	login("acc", "second", 0)
	exec(t, c, "ALTER USER acc ACCOUNT LOCK")
	login("acc", "first", 1045)
	login("acc", "second", 3118)
	exec(t, c, "ALTER USER acc ACCOUNT UNLOCK PASSWORD EXPIRE")
	login("acc", "second", 1862)
	exec(t, c, "ALTER USER acc IDENTIFIED WITH mysql_native_password BY 'native'")
	login("acc", "second", 1045)
	native := as(t, "acc", "native", "")
	want(t, native, []string{"acc@localhost|acc@%"}, "SELECT USER(), CURRENT_USER()")
	exec(t, c, "RENAME USER acc TO acc2")
	login("acc", "native", 1045)
	login("acc2", "native", 0)
	exec(t, c, "ALTER USER acc2 IDENTIFIED BY ''")
	login("acc2", "", 0)
	login("acc2", "x", 1045)
	exec(t, c, "DROP USER acc2")
	login("acc2", "", 1045)
}

// TestChangeUser uses one connection for several users, as pools do.
func TestChangeUser(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	exec(t, c, "CREATE USER cu1 IDENTIFIED BY 'a', cu2 IDENTIFIED BY 'b'")
	exec(t, c, "GRANT SELECT ON TestChangeUser.* TO cu2")
	t.Cleanup(func() { exec(t, c, "DROP USER cu1, cu2") })
	p, err := client.Connect(addr, "cu1", "a", "")
	if err != nil {
		t.Fatal(err)
	}
	defer p.Close()
	one := func(q string) string {
		t.Helper()
		r, err := p.Execute(q)
		if err != nil {
			return err.Error()
		}
		s, _ := r.GetString(0, 0)
		return s
	}
	is := func(q, want string) {
		t.Helper()
		if got := one(q); got != want {
			t.Errorf("%s: got %q, want %q", q, got, want)
		}
	}
	one("SET @x = 5, autocommit = 0, sql_mode = ''")
	is("SELECT CONCAT(@x, @@autocommit)", "50")
	p.ResetSequence()
	if err := p.WritePacket([]byte{0, 0, 0, 0, 31}); err != nil { // COM_RESET_CONNECTION
		t.Fatal(err)
	}
	if _, err := p.ReadOKPacket(); err != nil {
		t.Fatal(err)
	}
	is("SELECT CONCAT(IFNULL(@x, '-'), @@autocommit, ' ', CURRENT_USER())", "-1 cu1@%")
	one("SET @x = 5")
	if err := p.ChangeUser("cu2", "b", "TestChangeUser"); err != nil {
		t.Fatal(err)
	}
	is("SELECT CONCAT(IFNULL(@x, '-'), ' ', CURRENT_USER(), ' ', DATABASE())", "- cu2@% TestChangeUser")
	if err := p.ChangeUser("cu1", "b", ""); err == nil {
		t.Error("a wrong password was accepted")
	}
}
