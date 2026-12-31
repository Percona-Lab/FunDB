// Command mtr measures how much of MySQL's own test suite FunDB handles. It
// runs the statements of mysql-test/t/*.test on FunDB and on MySQL in lockstep
// and compares what they return. It is not mysqltest: a difference does not end
// a test, and results are compared with a live server instead of recorded files.
//
//	mtr -fundb DSN -mysql DSN -suite mysql-server/mysql-test [-o diffs.tsv] [test ...]
//
// The suite is not part of this repository; see README.md. The MySQL server
// should be a disposable one.
package main

import (
	"bufio"
	"context"
	"database/sql"
	"database/sql/driver"
	"errors"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/go-sql-driver/mysql"
)

var (
	fundbDSN = flag.String("fundb", "root@tcp(127.0.0.1:3306)/", "FunDB server")
	mysqlDSN = flag.String("mysql", "root@tcp(127.0.0.1:3307)/", "MySQL server")
	suite    = flag.String("suite", "mysql-test", "directory with t and include")
	out      = flag.String("o", "", "file for the differences: test, line, kind, code, message, statement, and what FunDB and the server have where they begin to differ")
	limit    = flag.Duration("time", 60*time.Second, "time per test")
	verbose  = flag.Bool("v", false, "print each difference with both results")
	shard    = flag.String("shard", "", "i/n: run only the i-th of n parts of the tests, from 0")
	all      = flag.Bool("all", false, "do not leave out any test")
)

// What FunDB does not aim for: server administration, replication, storage
// engine internals and character sets other than Unicode.
var (
	skipTest = regexp.MustCompile(`^(ctype_|rpl_|binlog|mysqld|mysqldump|mysqlbinlog|mysqladmin|mysqlcheck|mysqlpump|mysqlslap|mysqlshow|mysql_|audit|plugin|ssl|tls|openssl|innodb|ndb|perfschema|events_(logs|restart|bugs_debug|debug|stress)|event_upgrade|shutdown|upgrade|dd_|component|keyring|secondary_engine|xa|persist|resource_group|histogram|opt_hints|optimizer_trace|opt_trace|myisam|merge|archive|csv|blackhole|federated|validate_password|connection_control|firewall|windows|lowercase|lock_backup|log_|slow_log|general_log|query_cache|unsafe_binlog|invisible_pk|clone|restart|dedicated|caching_sha2|sha256|user_limits|user_if_exists|repair|warnings_engine|ps_ddl1|read_only|super_read|status|key_cache|error_log|named_pipe|shm|skip_|varia|system_mysql|information_schema_(routines|keywords)|foreign_key_debug|debug|no_binlog|bootstrap|connect|init_|loaddata|outfile|join_outer_innodb_debug|server_|hypergraph_|sys_|tablespace|encryption|ds_mrr|table_definition|temptable|proxy|locale|signal_handling|parser_stack|file_contents|feature|mtr_)`)
	skipStmt = regexp.MustCompile(`(?is)^\s*(shutdown|restart|kill|install|uninstall|reset|purge|change|start\s+(replica|slave|group)|stop|flush|(drop|alter|rename)\s+user.*\broot\b|set\s+password(\s+for\s+root.*)?\s*=|(create|drop|alter|rename)\s+(server|tablespace|undo|logfile|resource|library)|set\s+(persist|resource|(session\s+)?(debug|optimizer_trace|sql_log_bin|binlog|gtid|pseudo|innodb))|(set\s+(@@)?global)|clone|cache|load|lock\s+instance|unlock\s+instance|binlog|xa|show\s+(binary|binlog|master|replica|slave|engine|plugins|profile|relaylog|global|status|session\s+status|open|processlist|full\s+processlist|parse_tree)|import|alter\s+instance|check|repair|optimize|checksum|analyze\s+(table|local|no_write_to_binlog)|help)`)
	runStmt  = regexp.MustCompile(`(?i)^\s*set\s+(@@)?global[.\s]\s*event_scheduler`)
	skipText = regexp.MustCompile(`(?is)(debug_sync|performance_schema|mysql\.|mtr\.|sys\.|into\s+(outfile|dumpfile)|load_file|@@global|global\s+\w+\s*=|sleep\s*\(|benchmark\s*\(|get_lock|charset|character\s+set|_latin1|_ucs2|_utf16|_koi8|_cp|_sjis|_big5|_gb|latin1|cp1251|\bstatus\b|engine\s*=?\s*(ndb|csv|blackhole|archive|merge|mrg|federated)|optimizer_)`)
	// plans are never the same, so only errors and column names count.
	plans   = regexp.MustCompile(`(?is)^\s*(explain|desc(ribe)?\s+(select|update|delete|insert|format|extended|analyze)|analyze)\b`)
	collate = regexp.MustCompile(`(?i)collate\s*=?\s*\w+`)
)

type server struct {
	cfg    *mysql.Config
	others []*sql.DB // of connect
	admin  *sql.DB   // to restore accounts
	db     *sql.DB
	conns  map[string]*sql.Conn
	name   string
}

func (s *server) conn(name string) (*sql.Conn, error) {
	if c := s.conns[name]; c != nil {
		return c, nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	c, err := s.db.Conn(ctx)
	if err == nil {
		_, err = c.ExecContext(ctx, "USE test")
		s.conns[name] = c
	}
	return c, err
}

func (s *server) closeAll() {
	defer func() {
		for _, db := range s.others {
			db.Close()
		}
		s.others = nil
	}()
	for n, c := range s.conns {
		c.Raw(func(any) error { return errBad }) // do not reuse the session
		c.Close()
		delete(s.conns, n)
	}
}

var errBad = driver.ErrBadConn // makes the pool close the connection

type result struct {
	cols []string
	rows []string
	code uint16
	msg  string
}

func (s *server) run(conn, query string) result {
	c, err := s.conn(conn)
	if err != nil {
		return result{code: 1, msg: err.Error()}
	}
	ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
	defer cancel()
	rows, err := c.QueryContext(ctx, query)
	var r result
	if err == nil {
		defer rows.Close()
		for first := true; first || rows.NextResultSet(); first = false {
			cols, _ := rows.Columns()
			r.cols = append(r.cols, cols...)
			vals, ptrs := make([]sql.RawBytes, len(cols)), make([]any, len(cols))
			for i := range vals {
				ptrs[i] = &vals[i]
			}
			for rows.Next() && len(cols) > 0 {
				if err = rows.Scan(ptrs...); err != nil {
					break
				}
				var b strings.Builder
				for i, v := range vals {
					if i > 0 {
						b.WriteByte('\t')
					}
					if v == nil {
						b.WriteString("NULL")
					} else {
						b.Write(v)
					}
				}
				r.rows = append(r.rows, b.String())
			}
		}
		if err == nil {
			err = rows.Err()
		}
	}
	if err != nil {
		r.code, r.msg = 1, err.Error()
		var my *mysql.MySQLError
		if errors.As(err, &my) {
			r.code, r.msg = my.Number, my.Message
		} else {
			delete(s.conns, conn) // the driver closed it
		}
	}
	return r
}

// login is what a connect command says.
type login struct{ user, password, schema string }

// connect opens a connection as somebody else.
func (s *server) connect(name string, l login) result {
	cfg := s.cfg.Clone()
	cfg.User, cfg.Passwd, cfg.DBName, cfg.AllowNativePasswords = l.user, l.password, l.schema, true
	connector, err := mysql.NewConnector(cfg)
	if err != nil {
		return result{code: 1, msg: err.Error()}
	}
	db := sql.OpenDB(connector)
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	c, err := db.Conn(ctx)
	if err == nil {
		s.conns[name] = c
		s.others = append(s.others, db)
		return result{}
	}
	db.Close()
	r := result{code: 1, msg: err.Error()}
	var my *mysql.MySQLError
	if errors.As(err, &my) {
		r.code, r.msg = my.Number, my.Message
	}
	return r
}

type tester struct {
	name      string
	f, m      *server
	vars      map[string]string
	conn      string
	deadline  time.Time
	ran, same int
	kinds     map[string]int
	diffs     *bufio.Writer
	aborted   bool
	depth     int
}

type line struct {
	no   int
	text string // one command or statement
}

// split cuts a test file into commands and statements.
func split(text string) []line {
	var res []line
	delim := ";"
	var cur strings.Builder
	start := 0
	lines := strings.Split(text, "\n")
	for i := 0; i < len(lines); i++ {
		l := strings.TrimRight(lines[i], "\r")
		t := strings.TrimSpace(l)
		if strings.TrimSpace(cur.String()) == "" {
			cur.Reset()
			start = i + 1
			if t == "" || strings.HasPrefix(t, "#") {
				continue
			}
			if strings.HasPrefix(t, "--") {
				t = strings.TrimSpace(t[2:])
				if d, ok := cutWord(t, "delimiter"); ok {
					delim = strings.TrimSpace(d)
					continue
				}
				res = append(res, line{start, "--" + t})
				continue
			}
			if t == "}" || t == "{" {
				res = append(res, line{start, t})
				continue
			}
			if (strings.HasPrefix(t, "while") || strings.HasPrefix(t, "if")) && strings.Contains(t, "(") {
				if strings.HasSuffix(t, "{") {
					res = append(res, line{start, strings.TrimSpace(t[:len(t)-1])}, line{start, "{"})
				} else {
					res = append(res, line{start, t})
				}
				continue
			}
			if d, ok := cutWord(t, "delimiter"); ok {
				d = strings.TrimSpace(strings.TrimSuffix(strings.TrimSpace(d), delim))
				if d == "" {
					d = ";"
				}
				delim = d
				continue
			}
		}
		// Look for the delimiter outside of quotes.
		rest := l + "\n"
		var quote byte
		if q := openQuote(cur.String()); q != 0 {
			quote = q
		}
		from := 0
		for j := 0; j < len(rest); j++ {
			c := rest[j]
			switch {
			case quote != 0:
				if c == '\\' && quote != '`' {
					j++
				} else if c == quote {
					quote = 0
				}
			case c == '\'' || c == '"' || c == '`':
				quote = c
			case c == '#' || c == '-' && strings.HasPrefix(rest[j:], "-- "):
				j = len(rest)
			case strings.HasPrefix(rest[j:], delim):
				cur.WriteString(rest[from:j])
				if s := strings.TrimSpace(cur.String()); s != "" {
					res = append(res, line{start, s})
				}
				cur.Reset()
				start = i + 1
				j += len(delim) - 1
				from = j + 1
			}
		}
		cur.WriteString(rest[from:])
	}
	return res
}

func openQuote(s string) byte {
	var q byte
	for i := 0; i < len(s); i++ {
		c := s[i]
		switch {
		case q != 0:
			if c == '\\' && q != '`' {
				i++
			} else if c == q {
				q = 0
			}
		case c == '\'' || c == '"' || c == '`':
			q = c
		case c == '#' || c == '-' && strings.HasPrefix(s[i:], "-- "):
			for i < len(s) && s[i] != '\n' {
				i++
			}
		}
	}
	return q
}

func cutWord(s, w string) (string, bool) {
	if len(s) >= len(w) && strings.EqualFold(s[:len(w)], w) && (len(s) == len(w) || strings.ContainsAny(s[len(w):len(w)+1], " \t\n(")) {
		return strings.TrimSpace(s[len(w):]), true
	}
	return "", false
}

var varRE = regexp.MustCompile(`\\?\$\w+`)

func (t *tester) expand(s string) string {
	return varRE.ReplaceAllStringFunc(s, func(v string) string {
		if v[0] == '\\' {
			return v[1:]
		}
		return t.vars[v[1:]]
	})
}

func (t *tester) value(s string) string {
	s = strings.TrimSpace(s)
	if len(s) > 1 && s[0] == '`' && s[len(s)-1] == '`' {
		q := t.expand(s[1 : len(s)-1])
		if r := t.m.run(t.conn, q); len(r.rows) > 0 {
			t.f.run(t.conn, q)
			v, _, _ := strings.Cut(r.rows[0], "\n")
			return v
		}
		return ""
	}
	if len(s) > 1 && (s[0] == '\'' || s[0] == '"') && s[len(s)-1] == s[0] {
		s = s[1 : len(s)-1]
	}
	return t.expand(s)
}

func (t *tester) truth(c string) bool {
	c = strings.TrimSpace(c)
	c = strings.TrimSuffix(strings.TrimPrefix(c, "("), ")")
	for _, op := range []string{"==", "!=", "<=", ">=", "<", ">"} {
		if a, b, ok := strings.Cut(c, op); ok && !strings.Contains(c, "`") {
			x, y := t.value(a), t.value(b)
			var n, m float64
			_, e1 := fmt.Sscan(x, &n)
			_, e2 := fmt.Sscan(y, &m)
			cmp := strings.Compare(x, y)
			if e1 == nil && e2 == nil {
				cmp = map[bool]int{true: -1, false: 1}[n < m]
				if n == m {
					cmp = 0
				}
			}
			switch op {
			case "==":
				return cmp == 0
			case "!=":
				return cmp != 0
			case "<=":
				return cmp <= 0
			case ">=":
				return cmp >= 0
			case "<":
				return cmp < 0
			default:
				return cmp > 0
			}
		}
	}
	not := strings.HasPrefix(c, "!")
	v := t.value(strings.TrimPrefix(c, "!"))
	return (v != "" && v != "0") != not
}

func (t *tester) file(path string) {
	b, err := os.ReadFile(path)
	if err != nil || t.depth > 8 {
		return
	}
	t.depth++
	t.block(split(string(b)))
	t.depth--
}

func (t *tester) block(ls []line) {
	for i := 0; i < len(ls) && !t.aborted; i++ {
		if time.Now().After(t.deadline) {
			t.aborted = true
			return
		}
		text := ls[i].text
		body := func() []line {
			depth, from := 0, i+1
			for j := i + 1; j < len(ls); j++ {
				if ls[j].text == "{" {
					depth++
				}
				if ls[j].text == "}" {
					if depth--; depth == 0 {
						i = j
						return ls[from+1 : j]
					}
				}
			}
			i = len(ls)
			return nil
		}
		w := strings.TrimPrefix(text, "--")
		if c, ok := cutWord(w, "while"); ok {
			b := body()
			for n := 0; n < 3000 && !t.aborted && t.truth(c); n++ {
				t.block(b)
			}
			continue
		}
		if c, ok := cutWord(w, "if"); ok {
			b := body()
			if t.truth(c) {
				t.block(b)
			}
			continue
		}
		if t.command(ls[i], strings.HasPrefix(text, "--")) {
			continue
		}
		if strings.HasPrefix(text, "--") { // an unknown command
			continue
		}
		t.statement(ls[i].no, text)
	}
}

var ignored = []string{"error", "echo", "disable_warnings", "enable_warnings", "disable_query_log", "enable_query_log",
	"disable_result_log", "enable_result_log", "sorted_result", "replace_column", "replace_result", "replace_regex",
	"replace_numeric_round", "disable_info", "enable_info", "enable_metadata", "disable_metadata", "disable_abort_on_error",
	"enable_abort_on_error", "disable_ps_protocol", "enable_ps_protocol", "vertical_results", "horizontal_results", "exec",
	"exec_in_background", "remove_file", "remove_files_wildcard", "write_file", "append_file", "cat_file", "diff_files", "file_exists", "copy_file", "copy_files_wildcard", "list_files", "move_file",
	"mkdir", "rmdir", "force-rmdir", "chmod", "perl", "sleep", "die", "assert", "real_sleep", "skip_if_hypergraph", "character_set",
	"query_vertical", "query_horizontal", "result_format", "partially_sorted_result", "disable_connect_log", "enable_connect_log",
	"disable_reconnect", "enable_reconnect", "disable_async_client", "enable_async_client", "disable_testcase", "enable_testcase",
	"disable_session_track_info", "enable_session_track_info", "disable_rpl_parse", "enable_rpl_parse", "change_user", "ping",
	"send_shutdown", "send_quit", "shutdown_server", "output", "skip", "query_get_value", "expr", "reset_connection", "dirty_close", "lowercase_result", "query_attributes"}

func (t *tester) command(l line, dashed bool) bool {
	w := strings.TrimPrefix(l.text, "--")
	if a, ok := cutWord(w, "let"); ok {
		k, v, _ := strings.Cut(a, "=")
		t.vars[strings.TrimPrefix(strings.TrimSpace(k), "$")] = t.value(v)
		return true
	}
	for _, d := range []string{"inc", "dec"} {
		if a, ok := cutWord(w, d); ok {
			k := strings.TrimPrefix(strings.TrimSpace(a), "$")
			n := 0
			fmt.Sscan(t.vars[k], &n)
			if d == "inc" {
				n++
			} else {
				n--
			}
			t.vars[k] = fmt.Sprint(n)
			return true
		}
	}
	if a, ok := cutWord(w, "source"); ok {
		a = t.expand(strings.TrimSuffix(a, ";"))
		base := filepath.Base(a)
		if strings.HasPrefix(base, "have_") || strings.HasPrefix(base, "not_") || strings.Contains(base, "count_sessions") ||
			strings.Contains(base, "restart") || strings.Contains(base, "wait") || strings.Contains(base, "debug") {
			return true
		}
		t.file(filepath.Join(*suite, strings.TrimPrefix(a, "suite/../")))
		return true
	}
	if a, ok := cutWord(w, "connect"); ok {
		args := strings.Split(strings.Trim(t.expand(a), "() ;"), ",")
		for i := range args {
			args[i] = strings.Trim(args[i], " \"'`")
		}
		who := login{user: "root", schema: "test"}
		for i, to := range []*string{&who.user, &who.password, &who.schema} {
			if len(args) > i+2 && (i > 0 || args[i+2] != "") {
				*to = args[i+2]
			}
		}
		if who.schema == "" {
			who.schema = "test"
		} else if who.schema == "*NO-ONE*" {
			who.schema = ""
		}
		m, f := t.m.connect(args[0], who), t.f.connect(args[0], who)
		if m.code == 1044 && f.code == 1044 && len(args) < 5 { // MySQL's own runner lets everybody use test
			who.schema = ""
			m, f = t.m.connect(args[0], who), t.f.connect(args[0], who)
		}
		if m.code == 0 {
			t.conn = args[0]
		}
		t.compare(l.no, "connect "+who.user, m, f)
		return true
	}
	if a, ok := cutWord(w, "connection"); ok {
		t.conn = strings.TrimSpace(strings.Trim(a, " ;"))
		return true
	}
	if a, ok := cutWord(w, "disconnect"); ok {
		a = strings.Trim(a, " ;")
		for _, s := range []*server{t.f, t.m} {
			if c := s.conns[a]; c != nil {
				c.Raw(func(any) error { return errBad })
				c.Close()
				delete(s.conns, a)
			}
		}
		return true
	}
	if a, ok := cutWord(w, "eval"); ok {
		t.statement(l.no, t.expand(a))
		return true
	}
	if _, ok := cutWord(w, "exit"); ok {
		t.aborted = true
		return true
	}
	for _, x := range []string{"send", "reap", "send_eval"} { // concurrency is not tested
		if _, ok := cutWord(w, x); ok {
			t.aborted = true
			return true
		}
	}
	for _, x := range ignored {
		if _, ok := cutWord(w, x); ok {
			return true
		}
	}
	return false
}

var orderBy = regexp.MustCompile(`(?i)order\s+by`)

// explains are the plans that show partitions, the only part of them that is compared.
var explains = regexp.MustCompile(`(?i)^\s*(explain|desc(ribe)?)\s+(partitions\s+)?(select|update|delete|insert|replace)\b`)

// partitions reduces a plan to the partitions of its tables. Which table
// comes first is up to the optimizer.
func partitions(r result) result {
	i := slices.Index(r.cols, "partitions")
	if r.code != 0 || i < 0 {
		return r
	}
	var out []string
	for _, l := range r.rows {
		if f := strings.Split(l, "\t"); f[i] != "NULL" && f[i] != "" {
			out = append(out, f[max(0, i-1)]+": "+f[i])
		}
	}
	slices.Sort(out)
	return result{cols: []string{"partitions"}, rows: slices.Compact(out)}
}

func (t *tester) statement(no int, q string) {
	if strings.HasPrefix(t.name, "partition") && explains.MatchString(q) && !skipText.MatchString(q) {
		show := "FORMAT = TRADITIONAL "
		if strings.Contains(strings.Join(t.m.run(t.conn, "SELECT VERSION()").rows, ""), "MariaDB") {
			show = "PARTITIONS "
		}
		q = explains.ReplaceAllString(q, "EXPLAIN "+show+"$4")
		if m := partitions(t.m.run(t.conn, q)); m.code == 0 && len(m.rows) > 0 {
			t.compare(no, q, m, partitions(t.f.run(t.conn, q)))
		}
		return
	}
	if !*all && !runStmt.MatchString(q) && (skipStmt.MatchString(q) || skipText.MatchString(q)) {
		return
	}
	for _, c := range collate.FindAllString(q, -1) {
		if l := strings.ToLower(c); !strings.Contains(l, "utf8mb4_0900") && !strings.Contains(l, "uca1400_ai_ci") && !strings.Contains(l, "utf8mb4_bin") && !strings.HasSuffix(l, "binary") {
			return
		}
	}
	m := t.m.run(t.conn, q)
	f := t.f.run(t.conn, q)
	t.compare(no, q, m, f)
}

// apart returns the part of two results around the first difference.
func apart(a, b []string) (string, string) {
	n := 0
	for n < min(len(a), len(b)) && a[n] == b[n] {
		n++
	}
	at := func(l []string) []rune { return []rune(strings.Join(l[min(n, len(l)):min(n+1, len(l))], "")) }
	x, y := at(a), at(b)
	i := 0
	for i < min(len(x), len(y)) && x[i] == y[i] {
		i++
	}
	part := func(r []rune, rows int) string {
		return fmt.Sprintf("%d rows: %s", rows, string(r[max(0, min(len(r), i-30)):min(len(r), i+90)]))
	}
	return part(x, len(a)), part(y, len(b))
}

func (t *tester) compare(no int, q string, m, f result) {
	for i := range f.rows { // the engine's name is not a difference
		f.rows[i] = strings.ReplaceAll(f.rows[i], "FoundationDB", "InnoDB")
	}
	if m.code == 1 || m.code == 1205 {
		return // a timeout; nothing to compare with
	}
	t.ran++
	kind := ""
	switch {
	case m.code == 0 && f.code != 0:
		kind = "fails"
	case m.code != 0 && f.code == 0:
		kind = "accepts"
	case m.code != f.code:
		kind = "code"
	case m.code == 0:
		if !orderBy.MatchString(q) {
			slices.Sort(m.rows)
			slices.Sort(f.rows)
		}
		if !plans.MatchString(q) && !slices.Equal(m.rows, f.rows) {
			kind = "rows"
		} else if !slices.Equal(m.cols, f.cols) {
			kind = "names"
		}
	}
	if kind == "" {
		t.same++
		return
	}
	t.kinds[kind]++
	msg := f.msg
	if kind == "accepts" {
		msg = fmt.Sprint(m.code, " ", m.msg)
	}
	flat := strings.NewReplacer("\t", " ", "\n", " ", "\r", " ")
	var own, other string // where they begin to differ
	switch kind {
	case "rows":
		own, other = apart(f.rows, m.rows)
	case "names":
		own, other = apart(f.cols, m.cols)
	case "code":
		other = m.msg
	}
	if t.diffs != nil {
		fmt.Fprintf(t.diffs, "%s\t%d\t%s\t%d\t%s\t%s\t%s\t%s\n", t.name, no, kind, f.code, flat.Replace(msg), flat.Replace(q), flat.Replace(own), flat.Replace(other))
	}
	if *verbose {
		show := func(r result) string {
			if r.code != 0 {
				return fmt.Sprint("  error ", r.code, " ", r.msg)
			}
			s := "  " + strings.Join(r.cols, "\t")
			for i, l := range r.rows {
				if i == 12 {
					s += fmt.Sprintf("\n  ... %d rows", len(r.rows))
					break
				}
				s += "\n  " + l
			}
			return s
		}
		fmt.Printf("%s:%d %s: %s\n FunDB:\n%s\n MySQL:\n%s\n", t.name, no, kind, q, show(f), show(m))
	}
}

func main() {
	flag.Parse()
	names := flag.Args()
	if len(names) == 0 {
		fs, _ := filepath.Glob(filepath.Join(*suite, "t", "*.test"))
		for _, f := range fs {
			n := strings.TrimSuffix(filepath.Base(f), ".test")
			if *all || !skipTest.MatchString(n) && !needsTime(f) {
				names = append(names, n)
			}
		}
	}
	if *shard != "" {
		var i, n int
		if _, err := fmt.Sscanf(*shard, "%d/%d", &i, &n); err != nil {
			fmt.Fprintln(os.Stderr, "-shard:", err)
			os.Exit(1)
		}
		var mine []string
		for k := i; k < len(names); k += n {
			mine = append(mine, names[k])
		}
		names = mine
	}
	var diffs *bufio.Writer
	if *out != "" {
		f, err := os.Create(*out)
		if err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		defer f.Close()
		diffs = bufio.NewWriter(f)
		defer diffs.Flush()
	}
	open := func(dsn, name string) *server {
		cfg, err := mysql.ParseDSN(dsn)
		if err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		cfg.MultiStatements, cfg.InterpolateParams, cfg.Logger, cfg.Collation = false, false, &mysql.NopLogger{}, "utf8mb4_0900_ai_ci"
		c, _ := mysql.NewConnector(cfg)
		return &server{cfg: cfg, db: sql.OpenDB(c), conns: map[string]*sql.Conn{}, name: name}
	}
	f, m := open(*fundbDSN, "FunDB"), open(*mysqlDSN, "MySQL")
	ran, same, complete := 0, 0, 0
	kinds := map[string]int{}
	for _, n := range names {
		for _, s := range []*server{f, m} {
			reset(s)
		}
		t := &tester{name: n, f: f, m: m, vars: map[string]string{"ENGINE": "InnoDB", "DEFAULT_ENGINE": "InnoDB", "engine_type": "InnoDB"},
			conn: "default", deadline: time.Now().Add(*limit), kinds: map[string]int{}, diffs: diffs}
		t.file(filepath.Join(*suite, "t", n+".test"))
		f.closeAll()
		m.closeAll()
		if diffs != nil {
			diffs.Flush()
		}
		ran, same = ran+t.ran, same+t.same
		if t.ran > 0 && t.ran == t.same {
			complete++
		}
		for k, v := range t.kinds {
			kinds[k] += v
		}
		fmt.Printf("%-50s %5d of %5d\t%v\n", n, t.same, t.ran, t.kinds)
	}
	fmt.Printf("%d tests, %d without a difference; %d of %d statements the same (%.1f%%); %v\n", len(names), complete, same, ran, 100*float64(same)/float64(max(ran, 1)), kinds)
}

// needsTime reports whether a test is meant to run only on demand.
func needsTime(file string) bool {
	b, err := os.ReadFile(file)
	return err != nil || strings.Contains(string(b), "big_test.inc")
}

// liftDenials removes what MariaDB's tests of DENY have left behind for everybody.
func liftDenials(ctx context.Context, c *sql.DB) {
	c.ExecContext(ctx, "REVOKE DENY ALL PRIVILEGES ON *.* FROM PUBLIC") // it hides the others
	rows, err := c.QueryContext(ctx, "SHOW GRANTS FOR PUBLIC")
	if err != nil {
		return // no MariaDB
	}
	var denials []string
	for rows.Next() {
		var g string
		rows.Scan(&g)
		if what, ok := strings.CutPrefix(g, "DENY "); ok {
			denials = append(denials, "REVOKE DENY "+strings.TrimSuffix(what, " TO PUBLIC")+" FROM PUBLIC")
		}
	}
	rows.Close()
	for _, q := range denials {
		if _, err := c.ExecContext(ctx, q); err != nil {
			fmt.Fprintln(os.Stderr, q, err)
		}
	}
}

// reset gives a server an empty database test and drops all others.
func reset(s *server) {
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	if s.admin == nil { // tests can lock root out
		c, err := s.db.Conn(ctx)
		if err == nil {
			for _, q := range []string{"CREATE USER IF NOT EXISTS mtr_admin@localhost IDENTIFIED BY 'mtr'", "CREATE USER IF NOT EXISTS mtr_admin@'%' IDENTIFIED BY 'mtr'",
				"GRANT ALL ON *.* TO mtr_admin@localhost, mtr_admin@'%' WITH GRANT OPTION"} {
				if _, err = c.ExecContext(ctx, q); err != nil {
					break
				}
			}
			c.Close()
		}
		if err != nil {
			fmt.Fprintln(os.Stderr, s.name, err)
			os.Exit(1)
		}
		cfg := s.cfg.Clone()
		cfg.User, cfg.Passwd, cfg.DBName = "mtr_admin", "mtr", ""
		connector, err := mysql.NewConnector(cfg)
		if err != nil {
			fmt.Fprintln(os.Stderr, s.name, err)
			os.Exit(1)
		}
		s.admin = sql.OpenDB(connector)
	}
	for _, q := range []string{"CREATE USER IF NOT EXISTS root@localhost", "ALTER USER root@localhost IDENTIFIED BY '' ACCOUNT UNLOCK",
		"GRANT ALL ON *.* TO root@localhost WITH GRANT OPTION"} {
		s.admin.ExecContext(ctx, q)
	}
	liftDenials(ctx, s.admin)
	c, err := s.db.Conn(ctx)
	if err != nil {
		fmt.Fprintln(os.Stderr, s.name, err)
		os.Exit(1)
	}
	defer c.Close()
	c.ExecContext(ctx, "SET foreign_key_checks=0")
	rows, err := c.QueryContext(ctx, "SHOW DATABASES")
	if err != nil {
		fmt.Fprintln(os.Stderr, s.name, err)
		os.Exit(1)
	}
	var dbs []string
	for rows.Next() {
		var d string
		rows.Scan(&d)
		if !slices.Contains([]string{"mysql", "sys", "information_schema", "performance_schema"}, strings.ToLower(d)) {
			dbs = append(dbs, d)
		}
	}
	rows.Close()
	for _, d := range dbs {
		c.ExecContext(ctx, "DROP DATABASE `"+strings.ReplaceAll(d, "`", "``")+"`")
	}
	c.ExecContext(ctx, "CREATE DATABASE test")
	// The same accounts as in a new server.
	rows, err = c.QueryContext(ctx, "SELECT user, host FROM mysql.user WHERE user NOT IN ('root','mtr_admin','mariadb.sys','mysql.sys','mysql.session','mysql.infoschema') OR user='root' AND host NOT IN ('%','localhost')")
	if err != nil {
		fmt.Fprintln(os.Stderr, s.name, err)
		os.Exit(1)
	}
	var drop []string
	for rows.Next() {
		var u, h string
		rows.Scan(&u, &h)
		drop = append(drop, "`"+strings.ReplaceAll(u, "`", "``")+"`@`"+h+"`")
	}
	rows.Close()
	for _, a := range drop {
		c.ExecContext(ctx, "DROP USER "+a)
	}
	c.Raw(func(any) error { return errBad })
}
