package test

import (
	"database/sql"
	"regexp"
	"strings"
	"testing"

	"github.com/Percona-Lab/FunDB/internal/store"
)

func value(t *testing.T, db *sql.DB, q string) string {
	t.Helper()
	var v sql.NullString
	if err := db.QueryRow(q).Scan(&v); err != nil {
		t.Fatalf("%s: %v", q, err)
	}
	if !v.Valid {
		return "NULL"
	}
	return v.String
}

func must(t *testing.T, db *sql.DB, statements ...string) {
	t.Helper()
	for _, q := range statements {
		if _, err := db.Exec(q); err != nil {
			t.Fatalf("%s: %v", q, err)
		}
	}
}

// TestLongResults checks that functions within each other cannot use up the
// server's memory.
func TestLongResults(t *testing.T) {
	c := open(t, true)
	c.SetMaxOpenConns(1)
	for _, q := range []string{
		"SELECT " + strings.Repeat("HEX(", 40) + "'a'" + strings.Repeat(")", 40),
		"SELECT REPLACE(REPEAT('a', 1000000), 'a', REPEAT('b', 1000000))",
		"SELECT REGEXP_REPLACE(REPEAT('a', 100000), 'a', REPEAT('b', 100000))",
		"SELECT EXPORT_SET(5, REPEAT('a', 10000000), 'b')",
		"SELECT CONCAT(" + strings.Repeat("REPEAT('a', 50000000),", 30) + "'b')",
	} {
		if v := value(t, c, q); v != "NULL" {
			t.Errorf("%.60s: %d bytes", q, len(v))
		}
	}
	must(t, c, "SET @a = "+strings.Repeat("HEX(", 40)+"'a'"+strings.Repeat(")", 40))
	if v := value(t, c, "SELECT @@warning_count"); v == "0" {
		t.Error("no warning")
	}
}

// TestCompatibility changes the mode of an instance.
func TestCompatibility(t *testing.T) {
	first := addr
	addr, d := inMode(t, store.MySQL80)
	old := openAt(t, addr, d, true)
	old.SetMaxOpenConns(1)
	if v := value(t, old, "SELECT VERSION()"); !strings.HasPrefix(v, "8.0.") {
		t.Error("version", v)
	}
	defer must(t, old, "SET GLOBAL fundb_compatibility = 'mysql8.0'")
	must(t, old, "SET GLOBAL fundb_compatibility = 'mariadb'")
	if v := value(t, old, "SELECT VERSION()"); !strings.HasPrefix(v, "8.0.") {
		t.Error("an open connection changed to", v)
	}
	c := openAt(t, addr, d, true)
	if v := value(t, c, "SELECT VERSION()"); !strings.Contains(v, "MariaDB") {
		t.Error("version", v)
	}
	if v := value(t, c, "SELECT @@sql_mode"); strings.Contains(v, "ONLY_FULL_GROUP_BY") {
		t.Error("sql_mode", v)
	}
	if _, err := old.Exec("SET GLOBAL fundb_compatibility = 'oracle'"); err == nil {
		t.Error("accepted an unknown mode")
	}
	if v := value(t, openAt(t, first, db, true), "SELECT @@fundb_compatibility"); v != "mysql9.7" {
		t.Error("another instance changed to", v)
	}
}

var hashes = regexp.MustCompile(`\*[0-9A-F]{40}`)

// TestMariaDBAccounts creates accounts the way MariaDB's scripts do.
func TestMariaDBAccounts(t *testing.T) {
	addr, d := inMode(t, store.MariaDB)
	c := openAt(t, addr, d, true)
	c.SetMaxOpenConns(1)
	must(t, c, "CREATE DATABASE IF NOT EXISTS app", "GRANT ALL PRIVILEGES ON app.* TO 'app1'@'%' IDENTIFIED BY 'pw1' WITH GRANT OPTION",
		"CREATE USER app2 IDENTIFIED VIA mysql_native_password USING PASSWORD('pw2')", "CREATE OR REPLACE USER app3 IDENTIFIED BY PASSWORD '*667F407DE7C6AD07358FA38DAED7828A72014B4E'",
		"GRANT BINLOG MONITOR, REPLICATION SLAVE, REPLICATION SLAVE ADMIN, SET USER ON *.* TO app2", "SET PASSWORD FOR app3 = PASSWORD('pw3')",
		"CREATE ROLE writers", "GRANT SELECT ON app.* TO writers", "GRANT writers TO app2", "SET DEFAULT ROLE writers FOR app2")
	defer must(t, c, "DROP USER app1, app2, app3", "DROP ROLE writers", "DROP DATABASE app")
	if _, err := c.Exec("GRANT SELECT ON app.* TO nobody"); !hasCode(err, 1133) {
		t.Error("GRANT for a user that does not exist:", err)
	}
	for user, want := range map[string]string{
		"app1": "GRANT USAGE ON *.* TO `app1`@`%` IDENTIFIED BY PASSWORD '*2B602296A79E0A8784ACC5C88D92E46588CCA3C3'\nGRANT ALL PRIVILEGES ON `app`.* TO `app1`@`%` WITH GRANT OPTION",
		"app2": "GRANT `writers` TO `app2`@`%`\nGRANT REPLICATION SLAVE, BINLOG MONITOR, SET USER, REPLICATION SLAVE ADMIN ON *.* TO `app2`@`%` IDENTIFIED BY PASSWORD '*1F58F1BEC9BA0C6E3A6E8B9BB2D8FB5A8BD1E0DE'",
	} {
		rows, err := c.Query("SHOW GRANTS FOR " + user)
		if err != nil {
			t.Fatal(err)
		}
		var got []string
		for rows.Next() {
			var line string
			rows.Scan(&line)
			got = append(got, line)
		}
		if text := hashes.ReplaceAllString(strings.Join(got, "\n"), "HASH"); text != hashes.ReplaceAllString(want, "HASH") {
			t.Errorf("%s:\n%s\nexpected\n%s", user, text, want)
		}
	}
	for user, password := range map[string]string{"app1": "pw1", "app2": "pw2", "app3": "pw3"} {
		u, err := sql.Open("mysql", user+":"+password+"@tcp("+addr+")/")
		if err != nil {
			t.Fatal(err)
		}
		if v := value(t, u, "SELECT CURRENT_USER()"); v != user+"@%" {
			t.Error(v)
		}
		u.Close()
	}
}
