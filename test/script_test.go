package test

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"errors"
	"flag"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

var record = flag.Bool("record", false, "rewrite the expected results of TestScripts with those of the server at MYSQL_DSN")
var relist = flag.Bool("known", false, "rewrite the lists of the statements that TestScripts lets differ")

var heldOut = flag.String("heldout", "", "show: tell about the held-out statements like about the others; choose: choose them again")

// heldOutFile names the held-out statements, a tenth of all. TestScripts counts how many of
// them have the expected outcome and does not tell which ones have another, so that the
// number says how good a server is for statements that nobody has looked at while it was
// written. A line is the beginning of the hash of a script's name and a statement.
const heldOutFile = "heldout/statements.txt"

func heldOutKey(script, statement string) string {
	return fmt.Sprintf("%x", sha256.Sum256([]byte(script+"\n"+statement)))[:16]
}

// chooseHeldOut takes a fifth of the statements that read, which are half of all.
func chooseHeldOut(t *testing.T, files []string) {
	var list []string
	for _, file := range files {
		script, err := os.ReadFile(file)
		if err != nil {
			t.Fatal(err)
		}
		name := strings.TrimSuffix(strings.TrimPrefix(file, "testdata/"), ".sql")
		for _, l := range strings.Split(string(script), "\n") {
			key := heldOutKey(name, strings.TrimSuffix(l, ";"))
			if n, _ := strconv.ParseUint(key, 16, 64); n%5 == 0 && reading.MatchString(l) {
				list = append(list, key)
			}
		}
	}
	slices.Sort(list)
	if err := os.WriteFile(heldOutFile, []byte(strings.Join(slices.Compact(list), "\n")+"\n"), 0o644); err != nil {
		t.Fatal(err)
	}
}

var reading = regexp.MustCompile(`(?i)^\(*(SELECT|SHOW|WITH|VALUES|TABLE)\b`)

// inMode returns a server for an instance in a compatibility mode.
var inMode, leaveModes = func() (func(t *testing.T, mode store.Compat) (string, *instance), func()) {
	programs := map[store.Compat]*program{}
	return func(t *testing.T, mode store.Compat) (string, *instance) {
			if mode == store.MySQL97 {
				return addr, db
			}
			if programs[mode] == nil {
				p, err := start(fmt.Sprintf("mode-%d", time.Now().UnixNano()), "secret", how{mode: mode})
				if err != nil {
					t.Fatal(err)
				}
				programs[mode] = p
			}
			return programs[mode].addr, programs[mode].db
		}, func() {
			for _, p := range programs {
				p.stop()
			}
		}
}()

// TestScripts runs the statements of testdata/*.sql, one per line, in one
// session per file. The expected outcome in the .txt file next to it is what
// MySQL 9.7 answered, in testdata/mariadb what MariaDB 13.1 did, in
// testdata/percona what Percona Server 9.7 did, and in testdata/fundb what
// FunDB did for features that none of them has. The scripts in
// testdata/mariadb-mode are for the mode of MariaDB only.
func TestScripts(t *testing.T) { testScripts(t, store.MySQL97) }

// TestScriptsMySQL80 and TestScriptsMariaDB do so in the other modes. Where the
// outcome is not that of MySQL 9.7, it is in a file with the mode in its name.
// A script that has only such files runs in these modes alone.
// MariaDB does not have all that MySQL has and the other way round, and FunDB
// offers both in all modes. The statements that therefore have another outcome,
// and those with a geometry that is the same but begins at another point, are in
// testdata/known.*: the test fails when another one joins them, and when one of
// them no longer belongs there.
func TestScriptsMySQL80(t *testing.T) { testScripts(t, store.MySQL80) }

func TestScriptsMariaDB(t *testing.T) { testScripts(t, store.MariaDB) }

func testScripts(t *testing.T, mode store.Compat) {
	files, err := filepath.Glob("testdata/*.sql")
	others, _ := filepath.Glob("testdata/*/*.sql")
	files = append(files, others...)
	if err != nil || len(files) == 0 {
		t.Fatal("no scripts", err)
	}
	if *heldOut == "choose" {
		chooseHeldOut(t, files)
	}
	held, right, wrong := map[string]bool{}, 0, 0
	if b, err := os.ReadFile(heldOutFile); err != nil {
		t.Error(err)
	} else {
		for _, l := range strings.Fields(string(b)) {
			held[l] = true
		}
	}
	addr, db := inMode(t, mode)
	list, known, still := "testdata/known."+mode.String(), map[string]bool{}, []string{}
	if b, err := os.ReadFile(list); err == nil {
		for _, l := range strings.Fields(string(b)) {
			known[l] = true
		}
	}
	for _, file := range files {
		name := strings.TrimSuffix(strings.TrimPrefix(file, "testdata/"), ".sql")
		t.Run(name, func(t *testing.T) {
			if mode != store.MariaDB && !*record && strings.HasPrefix(name, "mariadb-mode/") {
				t.Skip("for the other mode")
			}
			script, err := os.ReadFile(file)
			if err != nil {
				t.Fatal(err)
			}
			var statements []string
			for _, l := range strings.Split(string(script), "\n") {
				if l != "" && !strings.HasPrefix(l, "--") {
					statements = append(statements, strings.TrimSuffix(l, ";"))
				}
			}
			usual := strings.TrimSuffix(file, ".sql") + ".txt"
			expected := strings.TrimSuffix(file, ".sql") + "." + mode.String() + ".txt"
			if _, err := os.Stat(expected); mode == store.MySQL97 || err != nil && !*record {
				expected = usual
			}
			if some, _ := filepath.Glob(strings.TrimSuffix(file, ".sql") + ".*txt"); len(some) > 0 && !slices.Contains(some, expected) && !slices.Contains(some, usual) {
				t.Skip("a script for another mode")
			}
			if *record {
				out := strings.Join(playScript(t, mysqlForTest(t, "fundb_script"), statements), "\n") + "\n"
				if b, err := os.ReadFile(usual); expected != usual && err == nil && string(b) == out {
					os.Remove(expected)
					return
				}
				if err := os.WriteFile(expected, []byte(out), 0o644); err != nil {
					t.Fatal(err)
				}
				return
			}
			b, err := os.ReadFile(expected)
			if err != nil {
				t.Fatal(err)
			}
			got, want := strings.Join(playScript(t, openAt(t, addr, db, true), statements), "\n")+"\n", string(b)
			g, w := strings.Split(got, "\n> "), strings.Split(want, "\n> ")
			if len(g) != len(w) {
				t.Fatalf("%d results, %d expected", len(g), len(w))
			}
			for i := range g {
				id := fmt.Sprintf("%s:%d", name, i+1)
				if same := g[i] == w[i] || strings.Contains(name, "geometry") && sameNumbers(g[i], w[i]); *relist && !same {
					still = append(still, id)
					continue
				} else if !*relist && known[id] {
					if same {
						t.Errorf("statement %d is in %s, but has the expected outcome: %s", i+1, list, w[i])
					}
					continue
				} else if held[heldOutKey(name, statements[i])] {
					if same {
						right++
						continue
					}
					if wrong++; *heldOut != "show" {
						continue
					}
				} else if same {
					continue
				}
				a, b := strings.Split(g[i], "\n"), strings.Split(w[i], "\n")
				for n := range max(len(a), len(b)) {
					a, b := strings.Join(a[min(n, len(a)):min(n+1, len(a))], ""), strings.Join(b[min(n, len(b)):min(n+1, len(b))], "")
					if a != b {
						t.Errorf("statement %d: %s\nFunDB line %d: %s\nMySQL line %d: %s", i+1, w[i], n, a, n, b)
						break
					}
				}
			}
		})
	}
	if !*record && !*relist {
		t.Logf("held out: %d statements have the expected outcome, %d do not", right, wrong)
		if wrong > 0 {
			t.Error("some held-out statements have another outcome; -heldout=show tells which")
		}
	}
	if *relist {
		if err := os.WriteFile(list, []byte(strings.Join(still, "\n")+"\n"), 0o644); err != nil {
			t.Fatal(err)
		}
	}
}

var numberIn = regexp.MustCompile(`-?[0-9]+(\.[0-9]+)?([eE][-+]?[0-9]+)?`)

// sameNumbers tells whether two texts differ only in the last digits of numbers.
func sameNumbers(a, b string) bool {
	x, y := numberIn.FindAllString(a, -1), numberIn.FindAllString(b, -1)
	if len(x) != len(y) || numberIn.ReplaceAllString(a, "") != numberIn.ReplaceAllString(b, "") {
		return false
	}
	for i := range x {
		m, _ := strconv.ParseFloat(x[i], 64)
		n, _ := strconv.ParseFloat(y[i], 64)
		if math.Abs(m-n) > 1e-9*max(math.Abs(m), math.Abs(n), 1) {
			return false
		}
	}
	return true
}

// playScript returns each statement followed by its outcome.
func playScript(t *testing.T, db *sql.DB, statements []string) (out []string) {
	c, err := db.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	var schema string
	if err := c.QueryRowContext(context.Background(), "SELECT DATABASE()").Scan(&schema); err != nil {
		t.Fatal(err)
	}
	all := strings.HasPrefix(t.Name()[strings.Index(t.Name(), "/")+1:], "mariadb-mode/") // the results of a program too
	for _, q := range statements {
		out = append(out, "> "+q)
		r, err := c.QueryContext(context.Background(), q)
		if err != nil {
			var e *mysql.MySQLError
			if !errors.As(err, &e) {
				t.Fatalf("%s: %v", q, err)
			}
			out = append(out, fmt.Sprintf("error %d", e.Number))
			continue
		}
		start := len(out)
	next:
		cols, err := r.Columns()
		if err != nil {
			t.Fatal(err)
		}
		if len(cols) > 0 {
			out = append(out, "  "+strings.ReplaceAll(strings.Join(cols, " | "), schema, "test"))
		}
		vals, ptrs := make([]sql.NullString, len(cols)), make([]any, len(cols))
		for i := range vals {
			ptrs[i] = &vals[i]
		}
		for r.Next() {
			if err := r.Scan(ptrs...); err != nil {
				t.Fatalf("%s: %v", q, err)
			}
			line := make([]string, len(vals))
			for i, v := range vals {
				text := strings.NewReplacer("ENGINE=InnoDB", "ENGINE=...", "ENGINE=FoundationDB", "ENGINE=...", "@`localhost`", "@`%`").Replace(v.String)
				text = strings.ReplaceAll(text, schema, "test")
				if all {
					text = strings.ReplaceAll(text, `@"localhost"`, `@"%"`)
				}
				if all && cols[i] == "Database Collation" {
					text = "..."
				}
				if line[i] = fmt.Sprintf("%q", text); !v.Valid {
					line[i] = "NULL"
				}
			}
			out = append(out, "  "+strings.Join(line, " | "))
		}
		if err := r.Err(); err != nil {
			var e *mysql.MySQLError
			if !errors.As(err, &e) {
				t.Fatalf("%s: %v", q, err)
			}
			out = append(out[:start], fmt.Sprintf("error %d", e.Number)) // MySQL can find it after some rows
		} else if all && r.NextResultSet() {
			start = len(out)
			goto next
		} else if err := r.Err(); all && err != nil {
			out = append(out, "error "+strings.Fields(err.Error())[1])
		}
		r.Close()
	}
	return out
}
