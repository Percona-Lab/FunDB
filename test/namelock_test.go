package test

import (
	"context"
	"database/sql"
	"fmt"
	"strings"
	"testing"
	"time"
)

// TestNameLocks takes locks with GET_LOCK on two servers.
func TestNameLocks(t *testing.T) {
	t.Parallel()
	ctx := context.Background()
	connect := func(addr string) *sql.Conn {
		pool, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/", addr))
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { pool.Close() })
		c, err := pool.Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		return c
	}
	a, a2, b := connect(addr), connect(addr), connect(addr2)
	get := func(c *sql.Conn, query string) string {
		var v sql.NullString
		if err := c.QueryRowContext(ctx, query).Scan(&v); err != nil {
			return err.Error()
		}
		if !v.Valid {
			return "NULL"
		}
		return v.String
	}
	expect := func(c *sql.Conn, query, want string) {
		t.Helper()
		if got := get(c, query); got != want {
			t.Errorf("%s: %s, not %s", query, got, want)
		}
	}
	later := func(c *sql.Conn, query string) chan string {
		out := make(chan string, 1)
		go func() { out <- get(c, query) }()
		time.Sleep(300 * time.Millisecond)
		return out
	}

	expect(a, "SELECT GET_LOCK('n1', 0)", "1")
	expect(a, "SELECT GET_LOCK('N1', 0)", "1")
	expect(b, "SELECT GET_LOCK('n1', 0)", "0")
	expect(b, "SELECT IS_FREE_LOCK('n1')", "0")
	expect(b, "SELECT IS_USED_LOCK('n1')", get(a, "SELECT CONNECTION_ID()"))
	expect(b, "SELECT RELEASE_LOCK('n1')", "0")
	expect(a, "SELECT RELEASE_LOCK('n1')", "1")
	expect(b, "SELECT GET_LOCK('n1', 0)", "0")
	waiting := later(b, "SELECT GET_LOCK('n1', 20)")
	expect(a, "SELECT RELEASE_LOCK('n1')", "1")
	if got := <-waiting; got != "1" {
		t.Errorf("the lock did not go to who waited: %s", got)
	}
	expect(a, "SELECT RELEASE_LOCK('n1')", "0")

	// The lock outlives its first period of validity.
	if !testing.Short() {
		time.Sleep(12 * time.Second)
		expect(a, "SELECT IS_FREE_LOCK('n1')", "0")
	}
	expect(b, "SELECT RELEASE_ALL_LOCKS()", "1")
	expect(a, "SELECT RELEASE_LOCK('n1')", "NULL")

	expect(a, "SELECT GET_LOCK('d1', 0)", "1")
	expect(a2, "SELECT GET_LOCK('d2', 0)", "1")
	waiting = later(a2, "SELECT GET_LOCK('d1', 20)")
	if got := get(a, "SELECT GET_LOCK('d2', 20)"); !strings.Contains(got, "Deadlock found") {
		t.Errorf("deadlock: %s", got)
	}
	expect(a, "SELECT RELEASE_ALL_LOCKS()", "1")
	if got := <-waiting; got != "1" {
		t.Errorf("after the deadlock: %s", got)
	}

	waiting = later(b, "SELECT GET_LOCK('d1', -1)")
	killer := connect(addr2)
	var id int64
	if err := killer.QueryRowContext(ctx, "SELECT id FROM information_schema.processlist WHERE info LIKE '%d1%-1%' AND id<>CONNECTION_ID()").Scan(&id); err != nil {
		t.Fatal(err)
	}
	exec(t, killer, fmt.Sprintf("KILL QUERY %d", id))
	if got := <-waiting; !strings.Contains(got, "interrupted") {
		t.Errorf("killed: %s", got)
	}

	// The end of a connection frees its locks.
	waiting = later(b, "SELECT GET_LOCK('d1', 20)")
	if err := a2.Raw(func(c any) error { return c.(interface{ Close() error }).Close() }); err != nil {
		t.Fatal(err)
	}
	if got := <-waiting; got != "1" {
		t.Errorf("after the end of the owner's connection: %s", got)
	}
}
