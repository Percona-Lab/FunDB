package test

import (
	"context"
	"database/sql"
	"fmt"
	"net"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// peer connects to the database t of a server and sets its lock mode.
func peer(t *testing.T, addr, mode string, first bool) *sql.DB {
	t.Helper()
	c, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/", addr))
	if err != nil {
		t.Fatal(err)
	}
	if first {
		exec(t, c, "CREATE DATABASE t")
	}
	exec(t, c, "SET GLOBAL fundb_lock_mode = '"+mode+"'")
	c.Close()
	if c, err = sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/t", addr)); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	return c
}

// peerServers starts servers of a keyspace of their own that share row locks,
// and returns them with a database t in which all transactions use a lock mode.
func peerServers(t *testing.T, number int, mode string) (list []*sql.DB, stores []*store.DB) {
	keyspace := fmt.Sprintf("peers-%d", time.Now().UnixNano())
	const plugin = "caching_sha2_password"
	for i := range number {
		if external != "" {
			a, _ := launched(t, keyspace, "secret", "-peer-listen", fmt.Sprint("127.0.0.1:", freePort(t)))
			list, stores = append(list, peer(t, a, mode, i == 0)), append(stores, nil)
			continue
		}
		d := db.Within(keyspace)
		if i == 0 {
			if _, err := server.Prepare(d, "root", "secret", plugin, false); err != nil {
				t.Fatal(err)
			}
		}
		pl, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		if err := d.Join(pl, pl.Addr().String()); err != nil {
			t.Fatal(err)
		}
		l, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		s, err := server.New(d, plugin, nil)
		if err != nil {
			t.Fatal(err)
		}
		go s.Serve(l)
		t.Cleanup(func() { l.Close(); d.Peers().Leave() })
		list, stores = append(list, peer(t, l.Addr().String(), mode, i == 0)), append(stores, d)
	}
	if external != "" {
		time.Sleep(3 * time.Second) // until they know each other
		return list, stores
	}
	for _, d := range stores {
		for i := 0; d.Peers().Count() < number; i++ {
			if i > 100 {
				t.Fatalf("a server knows %d of %d", d.Peers().Count(), number)
			}
			time.Sleep(100 * time.Millisecond)
		}
	}
	return list, stores
}

// TestPessimisticAgainstMySQL runs the scenarios of row locks with each session
// on another server.
func TestPessimisticAgainstMySQL(t *testing.T) {
	if os.Getenv("MYSQL_DSN") == "" {
		t.Skip("MYSQL_DSN is not set")
	}
	servers, _ := peerServers(t, 3, "PESSIMISTIC")
	m := mysqlForTest(t, scratch("fundb_peers"))
	at := func(session string) *sql.DB { return servers[int(session[0]-'a')%3] }
	for name, steps := range lockScenarios {
		if name == "lock tables" {
			continue // only on one server
		}
		t.Run(name, func(t *testing.T) {
			fillLocks(t, servers[0])
			fillLocks(t, m)
			got, expected := playOn(t, at, steps), play(t, m, steps)
			for i := range got {
				if got[i] != expected[i] {
					t.Errorf("FunDB %s\nMySQL %s", got[i], expected[i])
				}
			}
		})
	}
}

func TestPessimisticDeadlock(t *testing.T) {
	t.Parallel()
	servers, _ := peerServers(t, 3, "PESSIMISTIC")
	at := func(session string) *sql.DB { return servers[int(session[0]-'a')] }
	fillLocks(t, servers[0])
	// Wherever the locks are, exactly one of the circle has to give up, soon.
	ctx := context.Background()
	for round := range 10 {
		var conns []*sql.Conn
		for _, s := range []string{"a", "b", "c"} {
			c, err := at(s).Conn(ctx)
			if err != nil {
				t.Fatal(err)
			}
			exec(t, c, "BEGIN")
			exec(t, c, "UPDATE t SET v=v+1 WHERE id=?", len(conns)+1)
			conns = append(conns, c)
		}
		start := time.Now()
		var failed atomic.Int32
		var wg sync.WaitGroup
		for i, c := range conns {
			wg.Go(func() {
				if _, err := c.ExecContext(ctx, "UPDATE t SET v=v+1 WHERE id=?", (i+1)%3+1); err != nil {
					if !strings.Contains(err.Error(), "1213") {
						t.Error(err)
					}
					failed.Add(1)
					c.ExecContext(ctx, "ROLLBACK")
				} else if _, err := c.ExecContext(ctx, "COMMIT"); err != nil {
					t.Error(err)
				}
			})
		}
		wg.Wait()
		if d := time.Since(start); failed.Load() != 1 || d > 2*time.Second {
			t.Errorf("round %d: %d transactions of a circle of 3 failed, after %s", round, failed.Load(), d)
		}
		for _, c := range conns {
			c.Close()
		}
	}
}

// TestPessimisticTransfers checks that transactions on several servers wait
// instead of failing, and that all goes on when servers leave.
func TestPessimisticTransfers(t *testing.T) {
	inside(t)
	t.Parallel()
	servers, stores := peerServers(t, 3, "PESSIMISTIC")
	transfers(t, servers...)
	exec(t, servers[0], "CREATE TABLE n (id INT PRIMARY KEY, v INT)")
	exec(t, servers[0], "INSERT INTO n VALUES (1,0),(2,0),(3,0),(4,0),(5,0)")
	add := func(sessions, times int) (failed int32) {
		var bad atomic.Int32
		var wg sync.WaitGroup
		for i := range sessions {
			wg.Go(func() {
				for j := range times {
					tx, err := servers[i%2].Begin()
					if err == nil {
						_, err = tx.Exec("UPDATE n SET v=v+1 WHERE id=?", 1+(i+j)%5)
					}
					if err == nil {
						_, err = tx.Exec("UPDATE n SET v=v+0 WHERE id=?", 6)
					}
					if err == nil {
						err = tx.Commit()
					}
					if err != nil {
						if !strings.Contains(err.Error(), "1213") {
							t.Error(err)
						}
						bad.Add(1)
						if tx != nil {
							tx.Rollback()
						}
					}
				}
			})
		}
		wg.Wait()
		return bad.Load()
	}
	if bad := add(12, 40); bad > 5 {
		t.Errorf("%d of 480 transactions failed although they can wait", bad)
	}
	stores[2].Peers().Leave() // while its locks are in use
	start := time.Now()
	bad := add(12, 40)
	t.Logf("%d of 480 transactions failed after a server had left, %s", bad, time.Since(start))
	if bad > 240 || time.Since(start) > 60*time.Second {
		t.Error("too many or too slow")
	}
	var sum int32
	if err := servers[0].QueryRow("SELECT SUM(v) FROM n").Scan(&sum); err != nil || sum > 960 || sum < 960-5-bad {
		t.Errorf("sum %d, %v", sum, err)
	}
}

// TestOptimistic checks that nobody waits.
func TestOptimistic(t *testing.T) {
	t.Parallel()
	servers, _ := peerServers(t, 1, "OPTIMISTIC")
	fillLocks(t, servers[0])
	log := play(t, servers[0], []step{
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "UPDATE t SET v=v+5 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "COMMIT", false},
		{"b", "SELECT v FROM t WHERE id=1", false},
	})
	if !strings.Contains(log[3], "1213") || !strings.HasSuffix(log[4], "[{15 true}]") {
		t.Errorf("%q", log)
	}
}
