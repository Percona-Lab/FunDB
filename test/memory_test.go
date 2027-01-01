package test

import (
	"context"
	"database/sql"
	"fmt"
	"os"
	command "os/exec"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// process is a server of its own.
type process struct {
	*sql.DB
	cmd *command.Cmd
	log string
	db  *instance
}

// startFunDB starts the program for an empty keyspace, with the sizes that it has in real life.
func startFunDB(t *testing.T, flags ...string) *process {
	t.Helper()
	dir := t.TempDir()
	binary, err := programFile()
	if err != nil {
		t.Fatal(err)
	}
	free, err := freeAddresses("127.0.0.1", "127.0.0.1")
	if err != nil {
		t.Fatal(err)
	}
	at := free[0]
	p := &process{log: filepath.Join(dir, "log"), db: &instance{addr: at, probe: "http://" + free[1]}}
	out, err := os.Create(p.log)
	if err != nil {
		t.Fatal(err)
	}
	defer out.Close()
	flags = append([]string{"-listen", at, "-cluster-file", os.Getenv("FDB_CLUSTER_FILE"), "-keyspace", fmt.Sprintf("process-%d", time.Now().UnixNano())}, flags...)
	p.cmd = command.Command(binary, flags...)
	p.cmd.Stdout, p.cmd.Stderr = out, out
	p.cmd.Env = append(os.Environ(), "FUNDB_TEST_LISTEN="+free[1])
	endWithTests(p.cmd)
	if err := p.cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		p.DB.Close()
		p.cmd.Process.Kill()
		p.cmd.Wait()
		if t.Failed() {
			b, _ := os.ReadFile(p.log)
			t.Logf("%s", b)
		}
	})
	if p.DB, err = sql.Open("mysql", "root@tcp("+at+")/?interpolateParams=true"); err != nil {
		t.Fatal(err)
	}
	for begin := time.Now(); p.Ping() != nil; time.Sleep(50 * time.Millisecond) {
		if time.Since(begin) > 20*time.Second {
			t.Fatal("the server does not start")
		}
	}
	if _, err := p.db.ask("GET", "/", nil); err != nil {
		p.db.probe = ""
	}
	return p
}

// peak returns the most memory that the process has had, in MB.
func (p *process) peak(t *testing.T) (mb int) {
	t.Helper()
	b, err := os.ReadFile(fmt.Sprintf("/proc/%d/status", p.cmd.Process.Pid))
	if err != nil {
		t.Fatal(err)
	}
	for line := range strings.Lines(string(b)) {
		if n, ok := strings.CutPrefix(line, "VmHWM:"); ok {
			fmt.Sscan(n, &mb)
		}
	}
	return mb >> 10
}

// TestMemory has clients that need much more memory together than the server may use.
func TestMemory(t *testing.T) {
	const limit = 500 // MB
	p := startFunDB(t, "-memory", fmt.Sprint(limit<<20), "-transaction-memory", fmt.Sprint(150<<20))
	do := func(q string) { t.Helper(); exec(t, p.DB, q) }
	do("SET GLOBAL fundb_long_transactions = ON")
	do("SET GLOBAL fundb_large_transactions = ON")
	do("SET GLOBAL cte_max_recursion_depth = 10000000")
	do("CREATE DATABASE m")
	do("CREATE TABLE m.a (id INT PRIMARY KEY, pad VARCHAR(1100))")
	do("CREATE TABLE m.b LIKE m.a")
	time.Sleep(12 * time.Second) // until there is enough history
	const rows = "WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i + 1 FROM n WHERE i < %d) SELECT i, REPEAT(CHAR(97 + i %% 26), 1000) FROM n"
	do("INSERT INTO m.a " + fmt.Sprintf(rows, 30000-1))
	fine := func() {
		t.Helper()
		var n int
		for begin := time.Now(); ; time.Sleep(100 * time.Millisecond) {
			err := p.QueryRow("SELECT COUNT(*) FROM m.a WHERE id < 10").Scan(&n)
			if err == nil && n == 10 {
				return
			}
			if time.Since(begin) > 10*time.Second {
				t.Fatal(n, err)
			}
		}
	}

	t.Run("one transaction", func(t *testing.T) {
		_, err := p.Exec("INSERT INTO m.b " + fmt.Sprintf(rows, 200000-1))
		if !hasCode(err, 1197) || !strings.Contains(err.Error(), "memory") {
			t.Fatal(err)
		}
		fine()
		var n int
		if err := p.QueryRow("SELECT COUNT(*) FROM m.b").Scan(&n); err != nil || n != 0 {
			t.Fatal(n, err)
		}
	})
	t.Run("many statements", func(t *testing.T) {
		var good, bad atomic.Int64
		var wg sync.WaitGroup
		for range 16 {
			wg.Go(func() {
				for range 3 {
					var n int
					err := p.QueryRow("SELECT COUNT(*) FROM (SELECT DISTINCT pad, id FROM m.a) x").Scan(&n)
					switch {
					case err == nil && n == 30000:
						good.Add(1)
					case hasCode(err, 3170) || hasCode(err, 1041):
						bad.Add(1)
					default:
						t.Error(n, err)
					}
				}
			})
		}
		wg.Wait()
		if t.Logf("%d statements succeeded, %d needed too much; the peak was %d MB", good.Load(), bad.Load(), p.peak(t)); good.Load() == 0 || bad.Load() == 0 {
			t.Fail()
		}
		fine()
	})
	t.Run("idle client", func(t *testing.T) {
		c, err := p.Conn(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		exec(t, c, "BEGIN")
		exec(t, c, "INSERT INTO m.b "+fmt.Sprintf(rows, 90000-1))
		var wg sync.WaitGroup
		for range 6 {
			wg.Go(func() {
				for range 2 {
					var n int
					if err := p.QueryRow("SELECT COUNT(*) FROM (SELECT DISTINCT pad, id FROM m.a) x").Scan(&n); err != nil && !hasCode(err, 3170) && !hasCode(err, 1041) {
						t.Error(err)
					}
				}
			})
		}
		wg.Wait()
		if _, err := c.ExecContext(context.Background(), "COMMIT"); err == nil {
			t.Error("the transaction has survived")
		}
		fine()
	})
	if n := p.peak(t); n > limit*3/2 {
		t.Errorf("the server has used %d MB", n)
	}
}
