package sql

import "testing"

func TestWithoutPasswords(t *testing.T) {
	for _, c := range [][2]string{
		{"CREATE USER a IDENTIFIED BY 'pw'", "CREATE USER a IDENTIFIED BY <secret>"},
		{"CREATE BRANCH b FROM SNAPSHOT s USER 'u' IDENTIFIED BY 'pw' EXPIRE NEVER", "CREATE BRANCH b FROM SNAPSHOT s USER 'u' IDENTIFIED BY <secret> EXPIRE NEVER"},
		{"CREATE BRANCH b RUN 'ALTER USER a IDENTIFIED BY ''pw''; DELETE FROM t' EXPIRE NEVER", "CREATE BRANCH b RUN <secret> EXPIRE NEVER"},
		{"CREATE BRANCH b RUN \"SET PASSWORD FOR a = 'pw'\"", "CREATE BRANCH b RUN <secret>"},
		{"CREATE BRANCH b RUN 'DELETE FROM t'", "CREATE BRANCH b RUN 'DELETE FROM t'"},
	} {
		if got := withoutPasswords(c[0]); got != c[1] {
			t.Errorf("%s\n got %s\nwant %s", c[0], got, c[1])
		}
	}
}
