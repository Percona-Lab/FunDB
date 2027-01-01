package test

import (
	"fmt"
	"slices"
	"testing"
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
