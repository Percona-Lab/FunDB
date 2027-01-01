package test

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/modelcontextprotocol/go-sdk/mcp"

	"github.com/Percona-Lab/FunDB/internal/agents"
)

type basic struct{ user, password string }

func (b basic) RoundTrip(r *http.Request) (*http.Response, error) {
	r = r.Clone(r.Context())
	r.Header.Set("Authorization", "Basic "+base64.StdEncoding.EncodeToString([]byte(b.user+":"+b.password)))
	return http.DefaultTransport.RoundTrip(r)
}

func agentAt(t *testing.T, url, user, password string) (*mcp.ClientSession, error) {
	c := mcp.NewClient(&mcp.Implementation{Name: "test"}, nil)
	s, err := c.Connect(context.Background(), &mcp.StreamableClientTransport{Endpoint: url, HTTPClient: &http.Client{Transport: basic{user, password}}, DisableStandaloneSSE: true}, nil)
	if err == nil {
		t.Cleanup(func() { s.Close() })
	}
	return s, err
}

// call returns the text of a tool's answer, and whether it is an error.
func call(t *testing.T, s *mcp.ClientSession, tool string, in map[string]any) (string, bool) {
	t.Helper()
	r, err := s.CallTool(context.Background(), &mcp.CallToolParams{Name: tool, Arguments: in})
	if err != nil {
		t.Fatal(tool, err)
	}
	var b strings.Builder
	for _, c := range r.Content {
		b.WriteString(c.(*mcp.TextContent).Text)
	}
	return b.String(), r.IsError
}

// TestAgents works with FunDB in the way of AI agents.
func TestAgents(t *testing.T) {
	inside(t)
	t.Parallel()
	c := open(t, true)
	statistics(t, c)
	schema := one(t, c, "SELECT DATABASE()")
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a INT, d DECIMAL(20,5), s TEXT, b BLOB, KEY a (a))")
	exec(t, c, "INSERT INTO t VALUES (1,1,1.5,'x <&> é',x'00FF'),(2,2,NULL,NULL,NULL),(3,3,3,REPEAT('y',5000),NULL)")
	exec(t, c, "CREATE TABLE bare (a INT)")
	exec(t, c, "CREATE FUNCTION sneaky() RETURNS INT MODIFIES SQL DATA BEGIN INSERT INTO bare VALUES (1); RETURN 1; END")
	user := "agent_" + schema
	exec(t, c, "CREATE USER '"+user+"' IDENTIFIED BY 'Agent-123'")
	defer exec(t, c, "DROP USER '"+user+"'")
	exec(t, c, "GRANT SELECT, EXECUTE ON "+schema+".* TO '"+user+"'")

	h := httptest.NewServer((&agents.HTTP{Dial: servers[0].Dial, Writes: true, Version: "test"}).Handler())
	defer h.Close()
	reader := httptest.NewServer((&agents.HTTP{Dial: servers[0].Dial, Version: "test"}).Handler())
	defer reader.Close()

	for _, x := range [][2]string{{"root", "wrong"}, {"nobody", "secret"}, {"", ""}} {
		if _, err := agentAt(t, h.URL+"/mcp", x[0], x[1]); err == nil {
			t.Error("logged in", x)
		}
	}
	for path, want := range map[string]int{"/mcp": 401, "/": 404, "/mcpx": 404, "/mcp/a/b": 404} {
		if r, err := http.Post(h.URL+path, "application/json", strings.NewReader("{}")); err != nil || r.StatusCode != want {
			t.Error(path, r.StatusCode, err)
		}
	}
	root, err := agentAt(t, h.URL+"/mcp?database="+schema, "root", "secret")
	if err != nil {
		t.Fatal(err)
	}
	limited, err := agentAt(t, reader.URL+"/mcp?database="+schema, user, "Agent-123")
	if err != nil {
		t.Fatal(err)
	}
	for s, want := range map[*mcp.ClientSession]int{root: 12, limited: 11} {
		if l, err := s.ListTools(context.Background(), nil); err != nil || len(l.Tools) != want {
			t.Error(l, err)
		}
	}

	for _, x := range []struct {
		s      *mcp.ClientSession
		tool   string
		in     string
		fails  bool
		expect string
	}{
		{root, "query", `{"sql": "SELECT id, d, s, b FROM t WHERE id < 3 ORDER BY id"}`, false, `"rows":[[1,1.50000,"x <&> é","0x00FF"],[2,null,null,null]]`},
		{root, "query", `{"sql": "SELECT id FROM t ORDER BY id", "max_rows": 2}`, false, `there are more than these 2 rows`},
		{root, "query", `{"sql": "SELECT s FROM t WHERE id = 3"}`, false, `yyy... (5000 bytes)`},
		{root, "query", `{"sql": "DELETE FROM t"}`, true, "not for reading"},
		{root, "query", `{"sql": "SELECT sneaky()"}`, true, "1792"},
		{root, "query", `{"sql": "WITH x AS (SELECT 1) DELETE FROM t"}`, true, "1792"},
		{root, "query", `{"sql": "SELECT nothing FROM t"}`, true, "describe_table shows the columns"},
		{limited, "query", `{"sql": "SELECT COUNT(*) AS n FROM t"}`, false, `"rows":[[3]]`},
		{limited, "query", `{"sql": "SELECT * FROM mysql.user"}`, true, "The account lacks this privilege"},
		{limited, "statement_statistics", `{}`, true, "1227"},
		{limited, "activity", `{}`, false, `"lock_waits":"not known`},
		{limited, "server_status", `{}`, false, `GRANT SELECT, EXECUTE`},
		{limited, "health_check", `{}`, false, `"not_checked"`},
		{root, "list_tables", `{}`, false, `"` + schema + `"`},
		{root, "list_tables", `{"database": "` + schema + `"}`, false, `["t","BASE TABLE",`},
		{root, "describe_table", `{"table": "` + schema + `.t", "sample_rows": 1}`, false, `"entries_read"`},
		{root, "describe_table", `{"table": "none"}`, true, "1146"},
		{root, "explain", `{"sql": "SELECT * FROM t WHERE a = 1"}`, false, `"key":"a"`},
		{root, "explain", `{"sql": "SELECT * FROM t WHERE a = 1", "analyze": true}`, false, "Index lookup on t using a"},
		{root, "explain", `{"sql": "DELETE FROM t WHERE a = 1", "analyze": true}`, true, "only read"},
		{root, "explain", `{"sql": "EXPLAIN SELECT 1"}`, true, "without the word EXPLAIN"},
		{root, "statement_statistics", `{"order_by": "executions", "like": "INSERT INTO t %", "database": "` + schema + `"}`, false, `"statement":"INSERT INTO t VALUES`},
		{root, "statement_statistics", `{"order_by": "id; DROP"}`, true, "order_by is one of"},
		{root, "activity", `{}`, false, `"lock_waits":[`}, // of other tests too
		{root, "server_status", `{}`, false, `"agent_may_write":true`},
		{root, "tenants", `{}`, false, `"usage_of_24_hours"`},
		{root, "accounts", `{"user": "root"}`, false, `"connections":`},
		{limited, "accounts", `{}`, false, `"accounts":[{"connections":`},
		{root, "health_check", `{}`, false, `Tables without a primary key`},
		{root, "documentation", `{"search": "tenant storage limit"}`, false, "MAX_STORAGE"},
		{root, "execute", `{"statements": ["DELETE FROM t"]}`, true, "all_rows"},
		{root, "execute", `{"statements": ["DELETE FROM t WHERE id = 1", "INSERT INTO t (id) VALUES (2)"]}`, true, "nothing was changed"},
		{root, "execute", `{"statements": ["DELETE FROM t"], "all_rows": true, "dry_run": true}`, false, `"rows_affected":3`},
		{root, "execute", `{"statements": ["DROP TABLE t", "SELECT 1"]}`, true, "commits by itself"},
		{root, "execute", `{"statements": ["BEGIN"]}`, true, "leave out BEGIN"},
		{root, "query", `{"sql": "SELECT COUNT(*) FROM t"}`, false, `"rows":[[3]]`},
		{root, "execute", `{"statements": ["UPDATE t SET a = 9 WHERE id = 1", "INSERT INTO t (id, a) VALUES (4, 4) RETURNING id", "SELECT SUM(a) AS total FROM t"]}`, false, `"rows":[[18]]`},
		{root, "execute", `{"statements": ["CREATE TABLE made (id INT PRIMARY KEY)"]}`, false, `"rows_affected":0`},
		{limited, "query", `{"sql": "SELECT COUNT(*), (SELECT COUNT(*) FROM made), (SELECT COUNT(*) FROM bare) FROM t"}`, false, `"rows":[[4,0,0]]`},
	} {
		var in map[string]any
		if err := json.Unmarshal([]byte(x.in), &in); err != nil {
			t.Fatal(x.in, err)
		}
		if got, failed := call(t, x.s, x.tool, in); failed != x.fails || !strings.Contains(got, x.expect) {
			t.Errorf("%s %s: failed %v, %s\nwant %s", x.tool, x.in, failed, got, x.expect)
		}
	}
	// Transactions of agents that meet are repeated.
	done := make(chan string, 8)
	for range cap(done) {
		go func() {
			got, _ := call(t, root, "execute", map[string]any{"statements": []string{"UPDATE t SET a = a + 1 WHERE id = 2", "UPDATE t SET a = a + 1 WHERE id = 3"}})
			done <- got
		}()
	}
	for range cap(done) {
		if got := <-done; !strings.Contains(got, "committed") {
			t.Error(got)
		}
	}
	if got := one(t, c, "SELECT CONCAT(SUM(a), '') FROM t WHERE id IN (2, 3)"); got != "21" {
		t.Error(got)
	}
	if _, err := agentAt(t, h.URL+"/mcp/none", "root", "secret"); err == nil || !strings.Contains(fmt.Sprint(err), "Service Unavailable") {
		t.Error(err)
	}
}
