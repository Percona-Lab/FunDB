package test

import (
	"context"
	"fmt"
	"io"
	"slices"
	"strings"
	"testing"
	"time"
)

// Here is what the test suites of drivers and frameworks have found.

// TestTablesAsked checks that sizes in information_schema are the same whether all tables are
// asked about or only some, as sizes of others are not computed then.
func TestTablesAsked(t *testing.T) {
	db := open(t, true)
	for _, n := range []string{"alpha", "Beta", "gamma"} {
		exec(t, db, fmt.Sprintf("CREATE TABLE %s (id INT PRIMARY KEY, v VARCHAR(20), KEY (v))", n))
		exec(t, db, fmt.Sprintf("INSERT INTO %s VALUES (1,'a'),(2,'b')", n))
	}
	exec(t, db, "CREATE VIEW one AS SELECT 1")
	for _, from := range []string{"TABLES", "PARTITIONS"} {
		cols := "table_name, table_rows, data_length+index_length > 0"
		all := rowsIn(t, db, "SELECT "+cols+" FROM information_schema."+from+" WHERE concat(table_schema,'')=database() ORDER BY table_name")
		if want := map[string]int{"TABLES": 4, "PARTITIONS": 3}[from]; len(all) != want {
			t.Fatal(all)
		}
		for _, x := range []struct {
			where string
			want  []string
		}{
			{"table_schema=database()", all},
			{"table_schema IN (database(),'x')", all},
			{"table_schema='x'", nil},
			{"table_schema=database() AND table_name='alpha'", all[:1]},
			{"table_schema=database() AND table_name IN ('alpha','Beta')", all[:2]},
			{"table_schema=database() AND (table_name='alpha' OR table_rows=2 AND table_name='Beta')", all[:2]},
			{"table_schema=database() AND table_name='alpha' AND table_name='Beta'", nil},
			{"table_schema=NULL", nil},
		} {
			if got := rowsIn(t, db, "SELECT "+cols+" FROM information_schema."+from+" WHERE "+x.where+" ORDER BY table_name"); !slices.Equal(got, x.want) {
				t.Errorf("%s WHERE %s: %q, want %q", from, x.where, got, x.want)
			}
		}
	}
}

// slowFile gives a few lines and then nothing until it is told to end.
type slowFile struct {
	text io.Reader
	end  chan struct{}
}

func (f *slowFile) Read(b []byte) (int, error) {
	if n, err := f.text.Read(b); err == nil {
		return n, nil
	}
	<-f.end
	return 0, io.EOF
}

// TestKillLoad ends a connection whose client does not send the rest of its file.
//
// Not parallel: it allows LOAD DATA LOCAL for all.
func TestKillLoad(t *testing.T) {
	db := open(t, true)
	allowLocal(t, db)
	exec(t, db, "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(20), n INT)")
	c, err := db.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	var id int
	if err := c.QueryRowContext(context.Background(), "SELECT connection_id()").Scan(&id); err != nil {
		t.Fatal(err)
	}
	f := &slowFile{strings.NewReader(manyLines(1, 100)), make(chan struct{})}
	query, failed := local(t, f, "INTO TABLE t"), make(chan error, 1)
	go func() {
		_, err := c.ExecContext(context.Background(), query)
		failed <- err
	}()
	here := fmt.Sprintf("SELECT count(*) FROM information_schema.processlist WHERE id=%d AND info LIKE 'LOAD%%'", id)
	count := func() (n int) {
		if err := db.QueryRow(here).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}
	await := func(n int, what string) {
		for i := 0; count() != n; i++ {
			if i > 100 {
				t.Fatal(what)
			}
			time.Sleep(50 * time.Millisecond)
		}
	}
	await(1, "LOAD DATA does not run")
	exec(t, db, fmt.Sprintf("KILL %d", id))
	await(0, "the connection is still there 5 s after KILL")
	close(f.end)
	if err := <-failed; err == nil {
		t.Error("LOAD DATA succeeded after KILL")
	}
	want(t, db, []string{"0"}, "SELECT count(*) FROM t")
}
