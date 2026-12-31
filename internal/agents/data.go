package agents

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/go-sql-driver/mysql"
)

type queryIn struct {
	SQL      string `json:"sql" jsonschema:"one statement, without values from untrusted text unless they are quoted properly"`
	Database string `json:"database,omitempty" jsonschema:"the default database"`
	MaxRows  int    `json:"max_rows,omitempty" jsonschema:"how many rows to return, 200 by default and at most 5000"`
}

func (a *agent) query(ctx context.Context, in queryIn) (any, error) {
	if err := readsOnly(in.SQL); err != nil {
		return nil, err
	}
	limit := in.MaxRows
	if limit <= 0 {
		limit = usualRows
	}
	limit = min(limit, mostRows)
	s, err := a.open(ctx, in.Database, false)
	if err != nil {
		return nil, err
	}
	defer s.end()
	// So that FunDB does not fetch rows that nobody will see.
	if _, err := s.ExecContext(ctx, fmt.Sprintf("SET SESSION sql_select_limit = %d", limit+1)); err != nil {
		return nil, err
	}
	begin := time.Now()
	t, err := s.read(ctx, limit, in.SQL)
	if err != nil {
		return nil, err
	}
	return struct {
		*table
		Count int     `json:"row_count"`
		Took  float64 `json:"ms"`
	}{t, len(t.Rows), millis(time.Since(begin))}, nil
}

func millis(d time.Duration) float64 { return float64(d.Microseconds()/10) / 100 }

type executeIn struct {
	Statements []string `json:"statements" jsonschema:"the statements in order; several run as one transaction. Do not send BEGIN or COMMIT"`
	Database   string   `json:"database,omitempty" jsonschema:"the default database"`
	DryRun     bool     `json:"dry_run,omitempty" jsonschema:"undo everything at the end, to see how many rows would change. Not for DDL"`
	AllRows    bool     `json:"all_rows,omitempty" jsonschema:"allow UPDATE and DELETE without WHERE"`
}

type executed struct {
	Statement string `json:"statement,omitempty"`
	Affected  int64  `json:"rows_affected"`
	InsertID  int64  `json:"last_insert_id,omitempty"`
	Result    *table `json:"result,omitempty"`
	Warnings  *table `json:"warnings,omitempty"`
}

const attempts = 5

func (a *agent) execute(ctx context.Context, in executeIn) (any, error) {
	if len(in.Statements) == 0 {
		return nil, errors.New("there are no statements")
	}
	alone := len(in.Statements) == 1 && !in.DryRun
	for _, q := range in.Statements {
		w := words(q)
		switch v := verb(w); {
		case v == "":
			return nil, errors.New("one of the statements is empty")
		case v == "BEGIN" && !slices.Contains(w, "NOT"), v == "START", v == "COMMIT", v == "ROLLBACK":
			return nil, errors.New("leave out " + v + ": the statements are a transaction anyway")
		case v == "USE":
			return nil, errors.New("leave out USE and set database")
		case !alone && slices.Contains(ddl, v):
			return nil, errors.New(v + " commits by itself, so it cannot be part of a transaction or a dry run. Send it alone")
		case changesAll(w) && !in.AllRows:
			return nil, errors.New("this changes all rows of a table. Set all_rows if that is what you want: " + q)
		}
	}
	s, err := a.open(ctx, in.Database, true)
	if err != nil {
		return nil, err
	}
	defer s.end()
	begin := time.Now()
	for try := 1; ; try++ {
		done, err := s.run(ctx, in, alone)
		var my *mysql.MySQLError
		if err != nil && !alone && errors.As(err, &my) && (my.Number == 1213 || my.Number == 1020) && try < attempts {
			time.Sleep(time.Duration(try) * 20 * time.Millisecond)
			continue
		}
		if err != nil {
			if alone {
				return nil, err
			}
			return nil, fmt.Errorf("nothing was changed: %w", err)
		}
		out := map[string]any{"statements": done, "ms": millis(time.Since(begin))}
		switch {
		case in.DryRun:
			out["note"] = "dry run: everything was undone"
		case !alone:
			out["note"] = "committed"
		}
		if try > 1 {
			out["attempts"] = try
		}
		return out, nil
	}
}

func (s *session) run(ctx context.Context, in executeIn, alone bool) (done []executed, err error) {
	var to interface {
		QueryContext(context.Context, string, ...any) (*sql.Rows, error)
		ExecContext(context.Context, string, ...any) (sql.Result, error)
	} = s
	if !alone {
		if _, err := to.ExecContext(ctx, "START TRANSACTION"); err != nil {
			return nil, err
		}
		defer func() {
			end := "ROLLBACK"
			if err == nil && !in.DryRun {
				end = "COMMIT"
			}
			if _, failed := to.ExecContext(ctx, end); err == nil && failed != nil {
				err = failed
			}
		}()
	}
	for _, q := range in.Statements {
		x := executed{}
		if len(in.Statements) > 1 {
			x.Statement = short(q, 200)
		}
		if w := words(q); slices.Contains(w, "RETURNING") || readsOnly(q) == nil && verb(w) != "WITH" || verb(w) == "CALL" {
			if x.Result, err = s.read(ctx, usualRows, q); err != nil {
				return done, err
			}
		} else {
			r, err := to.ExecContext(ctx, q)
			if err != nil {
				return done, err
			}
			x.Affected, _ = r.RowsAffected()
			x.InsertID, _ = r.LastInsertId()
		}
		if w, err := s.read(ctx, 20, "SHOW WARNINGS"); err == nil && len(w.Rows) > 0 {
			x.Warnings = w
		}
		done = append(done, x)
	}
	return done, nil
}

func short(text string, n int) string {
	if text = strings.TrimSpace(text); len(text) > n {
		return strings.ToValidUTF8(text[:n], "") + "..."
	}
	return text
}

type listIn struct {
	Database string `json:"database,omitempty" jsonschema:"list its tables; without it, the databases"`
	Like     string `json:"like,omitempty" jsonschema:"only names that match this pattern of LIKE, such as order%"`
}

func (a *agent) listTables(ctx context.Context, in listIn) (any, error) {
	s, err := a.open(ctx, "", false)
	if err != nil {
		return nil, err
	}
	defer s.end()
	like := in.Like
	if like == "" {
		like = "%"
	}
	if in.Database == "" {
		return s.read(ctx, 1000, `SELECT s.SCHEMA_NAME AS database_name, COUNT(t.TABLE_NAME) AS tables, COALESCE(SUM(t.TABLE_ROWS), 0) AS estimated_rows, COALESCE(SUM(t.DATA_LENGTH + t.INDEX_LENGTH), 0) AS bytes
			FROM information_schema.SCHEMATA s LEFT JOIN information_schema.TABLES t ON t.TABLE_SCHEMA = s.SCHEMA_NAME AND s.SCHEMA_NAME <> 'information_schema'
			WHERE s.SCHEMA_NAME LIKE ? AND s.SCHEMA_NAME <> 'information_schema' GROUP BY s.SCHEMA_NAME ORDER BY s.SCHEMA_NAME`, like)
	}
	return s.read(ctx, 1000, `SELECT TABLE_NAME AS name, TABLE_TYPE AS type, TABLE_ROWS AS estimated_rows, DATA_LENGTH + INDEX_LENGTH AS bytes, NULLIF(TABLE_COMMENT, '') AS comment
		FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME LIKE ? ORDER BY TABLE_NAME`, in.Database, like)
}

type describeIn struct {
	Table    string `json:"table"`
	Database string `json:"database,omitempty"`
	Rows     int    `json:"sample_rows,omitempty" jsonschema:"how many rows to show, at most 20, none by default"`
}

func quoted(name string) string { return "`" + strings.ReplaceAll(name, "`", "``") + "`" }

func (a *agent) describeTable(ctx context.Context, in describeIn) (any, error) {
	if in.Database == "" {
		if d, t, both := strings.Cut(in.Table, "."); both {
			in.Database, in.Table = d, t
		}
	}
	s, err := a.open(ctx, in.Database, false)
	if err != nil {
		return nil, err
	}
	defer s.end()
	made, err := s.read(ctx, 1, "SHOW CREATE TABLE "+quoted(in.Table))
	if err != nil {
		return nil, err
	}
	out := map[string]any{}
	if len(made.Rows) > 0 && len(made.Rows[0]) > 1 {
		out["definition"] = made.Rows[0][1]
	}
	if t, err := s.read(ctx, 1, "SELECT TABLE_TYPE AS type, TABLE_ROWS AS estimated_rows, DATA_LENGTH AS data_bytes, INDEX_LENGTH AS index_bytes FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ?", in.Table); err == nil && len(t.Rows) > 0 {
		out["size"] = t.maps()[0]
	}
	if t, err := s.read(ctx, 100, "SELECT INDEX_NAME AS name, COUNT_READ AS entries_read FROM performance_schema.table_io_waits_summary_by_index_usage WHERE OBJECT_SCHEMA = DATABASE() AND OBJECT_NAME = ?", in.Table); err == nil && len(t.Rows) > 0 {
		out["index_usage_on_this_server"] = t.maps()
	}
	if in.Rows > 0 {
		if out["sample"], err = s.read(ctx, min(in.Rows, 20), fmt.Sprintf("SELECT * FROM %s LIMIT %d", quoted(in.Table), min(in.Rows, 20))); err != nil {
			return nil, err
		}
	}
	return out, nil
}

type explainIn struct {
	SQL      string `json:"sql" jsonschema:"a SELECT, INSERT, UPDATE or DELETE"`
	Database string `json:"database,omitempty" jsonschema:"the default database"`
	Analyze  bool   `json:"analyze,omitempty" jsonschema:"run the statement, which must only read, and measure what each step does: rows, loops, milliseconds, requests to FoundationDB"`
}

func (a *agent) explain(ctx context.Context, in explainIn) (any, error) {
	switch v := verb(words(in.SQL)); v {
	case "SELECT", "WITH", "INSERT", "REPLACE", "UPDATE", "DELETE", "TABLE", "VALUES":
	default:
		return nil, errors.New("explain is for SELECT, INSERT, UPDATE and DELETE, given without the word EXPLAIN")
	}
	if in.Analyze {
		if err := readsOnly(in.SQL); err != nil {
			return nil, errors.New("analyze is for statements that only read; without it, explain shows the plan of others")
		}
	}
	s, err := a.open(ctx, in.Database, false)
	if err != nil {
		return nil, err
	}
	defer s.end()
	t, err := s.read(ctx, 500, "EXPLAIN FORMAT=TRADITIONAL "+in.SQL)
	if err != nil {
		return nil, err
	}
	var remarks []string
	rows := t.maps()
	for _, r := range rows {
		n := number(r["rows"])
		name, extra := fmt.Sprint(r["table"]), fmt.Sprint(r["extra"])
		if r["type"] == "ALL" && n >= 10_000 {
			if strings.Contains(extra, "Using where") {
				remarks = append(remarks, fmt.Sprintf("%s: reads all %.0f rows and filters them. An index on the columns of the condition would help if few rows remain.", name, n))
			} else {
				remarks = append(remarks, fmt.Sprintf("%s: reads all %.0f rows.", name, n))
			}
		}
		if n >= 5_000_000 {
			remarks = append(remarks, fmt.Sprintf("%s: this many rows may take longer than the 5 seconds that a query has.", name))
		}
	}
	out := map[string]any{"plan": rows, "remarks": remarks}
	if in.Analyze {
		var tree string
		if err := s.QueryRowContext(ctx, "EXPLAIN ANALYZE FORMAT=TREE "+in.SQL).Scan(&tree); err != nil {
			return nil, err
		}
		out["measured"] = strings.Split(strings.TrimSpace(tree), "\n")
	}
	return out, nil
}

func number(v any) (n float64) {
	if r, is := v.(json.RawMessage); is {
		json.Unmarshal(r, &n)
	}
	return n
}
