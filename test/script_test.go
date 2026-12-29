package test

import (
	"context"
	"database/sql"
	"errors"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/go-sql-driver/mysql"
)

var record = flag.Bool("record", false, "rewrite the expected results of TestScripts with those of the server at MYSQL_DSN")

// TestScripts runs the statements of testdata/*.sql, one per line, in one
// session per file. The expected outcome in the .txt file next to it is what
// MySQL 8.4 answered, in testdata/mariadb what MariaDB 12.3 did, and in
// testdata/fundb what FunDB did for features that neither of them has.
func TestScripts(t *testing.T) {
	files, err := filepath.Glob("testdata/*.sql")
	others, _ := filepath.Glob("testdata/*/*.sql")
	files = append(files, others...)
	if err != nil || len(files) == 0 {
		t.Fatal("no scripts", err)
	}
	for _, file := range files {
		name := strings.TrimSuffix(strings.TrimPrefix(file, "testdata/"), ".sql")
		t.Run(name, func(t *testing.T) {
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
			expected := strings.TrimSuffix(file, ".sql") + ".txt"
			if *record {
				out := strings.Join(playScript(t, mysqlForTest(t, "fundb_script"), statements), "\n") + "\n"
				if err := os.WriteFile(expected, []byte(out), 0o644); err != nil {
					t.Fatal(err)
				}
				return
			}
			b, err := os.ReadFile(expected)
			if err != nil {
				t.Fatal(err)
			}
			got, want := strings.Join(playScript(t, open(t, true), statements), "\n")+"\n", string(b)
			g, w := strings.Split(got, "\n> "), strings.Split(want, "\n> ")
			if len(g) != len(w) {
				t.Fatalf("%d results, %d expected", len(g), len(w))
			}
			for i := range g {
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
		cols, err := r.Columns()
		if err != nil {
			t.Fatal(err)
		}
		start := len(out)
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
		}
		r.Close()
	}
	return out
}
