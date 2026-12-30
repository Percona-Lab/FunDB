package agents

import (
	"context"
	"strings"
	"testing"
)

func TestReadsOnly(t *testing.T) {
	for q, want := range map[string]bool{
		"SELECT 1": true, " -- x\n (select 1)": true, "/* DROP */ show tables": true, "with a as (select 1) select * from a": true,
		"DROP TABLE t": false, "/*!50000 DROP TABLE t */": false, "": false, "set @a = 1": false, "call p()": false, "'": false, "/*": false, "(((": false,
		"SELECT 1 INTO OUTFILE 'x'": false, "SELECT 1 /*!80000 into dumpfile'x' */": false, "SELECT outfiles FROM t": true,
	} {
		if got := readsOnly(q) == nil; got != want {
			t.Errorf("%s: %v", q, got)
		}
	}
	for q, want := range map[string]bool{
		"DELETE FROM t": true, "update t set a = 'where'": true, "update t set a = 1 where id = 1": false, "delete from `where`": true, "delete from t -- where": true, "insert into t values (1)": false,
	} {
		if got := changesAll(words(q)); got != want {
			t.Errorf("%s: %v", q, got)
		}
	}
}

func TestDocumentation(t *testing.T) {
	ctx := context.Background()
	for _, x := range []struct {
		in   docsIn
		want string
	}{
		{docsIn{Search: "slow query log"}, "Slow statements"},
		{docsIn{Search: "point in time recovery"}, "Backup"},
		{docsIn{Page: "operations", Section: "prometheus"}, "histogram_quantile"},
		{docsIn{Page: "operations", Section: "Monitoring"}, "### Prometheus"},
		{docsIn{}, "Pages"},
	} {
		got, err := documentation(ctx, x.in)
		if s, _ := got.(string); err != nil || !strings.Contains(s, x.want) || len(s) > mostDocs+3000 {
			t.Errorf("%+v: %v, %d bytes", x.in, err, len(s))
		}
	}
	if got, err := documentation(ctx, docsIn{Page: "operations"}); err != nil || !strings.Contains(got.(map[string]any)["sections"].(string), "Tenants") {
		t.Error(got, err)
	}
	if _, err := documentation(ctx, docsIn{Page: "nothing"}); err == nil {
		t.Error("no error")
	}
}
