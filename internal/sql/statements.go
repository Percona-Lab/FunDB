package sql

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"log/slog"
	mathbits "math/bits"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Statistics of statements are about this server only and stay in its memory.
// Whoever wants those of several servers adds them up. So counting costs little:
// no more than a lock that is almost always free.

// Tally adds up what statements took and did.
type Tally struct {
	Count, Errors, Warnings, Conflicts, Retries      int64
	Time, Lock, Throttled                            time.Duration
	Waits, Sent, Affected, Requests, Examined, Bytes int64
	Received, Returned                               int64 // bytes from and to clients

	// Times are how many statements took how long; see Bound.
	Times    [96]int64
	min, max time.Duration
	last     time.Time

	sample string // the slowest statement
	seen   time.Time
}

// slotOf returns the place in Tally.Times. Each power of two has four.
func slotOf(d time.Duration) int {
	us := uint64(d / time.Microsecond)
	if us < 4 {
		return int(us)
	}
	n := mathbits.Len64(us)
	return min((n-2)*4+int(us>>(n-3)&3), len(Tally{}.Times)-1)
}

// Bound returns the time below which the statements in place i of Times were.
func Bound(i int) time.Duration {
	if i++; i < 4 {
		return time.Duration(i) * time.Microsecond
	}
	return time.Duration(4+i%4) << (i/4 - 1) * time.Microsecond
}

func (t *Tally) add(o *Tally) {
	if o.Count == 0 {
		return
	}
	if t.Count == 0 || o.min < t.min {
		t.min = o.min
	}
	if o.sample != "" && (t.sample == "" || o.max > t.max) {
		t.sample, t.seen = o.sample, o.seen
	}
	t.max = max(t.max, o.max)
	if o.last.After(t.last) {
		t.last = o.last
	}
	t.Count += o.Count
	t.Errors += o.Errors
	t.Warnings += o.Warnings
	t.Conflicts += o.Conflicts
	t.Retries += o.Retries
	t.Time += o.Time
	t.Lock += o.Lock
	t.Throttled += o.Throttled
	t.Waits += o.Waits
	t.Sent += o.Sent
	t.Affected += o.Affected
	t.Requests += o.Requests
	t.Examined += o.Examined
	t.Bytes += o.Bytes
	t.Received += o.Received
	t.Returned += o.Returned
	for i, n := range o.Times {
		t.Times[i] += n
	}
}

// quantile returns a time that the share q of the statements did not exceed. It
// is up to a fifth too large.
func (t *Tally) quantile(q float64) time.Duration {
	want := int64(q*float64(t.Count) + 0.999999)
	for i, n := range t.Times {
		if want -= n; want <= 0 {
			return max(min(Bound(i), t.max), t.min)
		}
	}
	return t.max
}

// one is what a single statement did.
type one struct {
	time, lock, throttled                                       time.Duration
	at                                                          time.Time
	failed, conflict                                            bool
	warnings, retries, waits, sent, affected, reqs, rows, bytes int64
	traffic                                                     [2]int64
}

// shared is a Tally that many sessions add to. Once they get in each other's way
// they use several.
type shared struct {
	parts [store.Parts]atomic.Pointer[tallyPart]
	wide  atomic.Bool
}

type tallyPart struct {
	mu sync.Mutex
	Tally
}

// count adds x for the session with the given number. text returns the statement, if
// it is worth keeping as an example.
func (s *shared) count(session uint64, x *one, text func() string) {
	i := session % store.Parts
	if !s.wide.Load() {
		i = 0
	}
	p := s.parts[i].Load()
	if p == nil {
		p = new(tallyPart)
		if !s.parts[i].CompareAndSwap(nil, p) {
			p = s.parts[i].Load()
		}
	}
	if !p.mu.TryLock() {
		s.wide.Store(true)
		p.mu.Lock()
	}
	defer p.mu.Unlock()
	if p.Count == 0 || x.time < p.min {
		p.min = x.time
	}
	if x.time > p.max || p.Count == 0 {
		// Another example only if it is much slower, so that there are few.
		if text != nil && (p.sample == "" || x.time > p.max*5/4) {
			p.sample, p.seen = text(), x.at
		}
		p.max = x.time
	}
	p.Count++
	p.last = x.at
	if x.failed {
		p.Errors++
	}
	if x.conflict {
		p.Conflicts++
	}
	p.Times[slotOf(x.time)]++
	p.Time += x.time
	p.Lock += x.lock
	p.Throttled += x.throttled
	p.Warnings += x.warnings
	p.Retries += x.retries
	p.Waits += x.waits
	p.Sent += x.sent
	p.Affected += x.affected
	p.Requests += x.reqs
	p.Examined += x.rows
	p.Bytes += x.bytes
	p.Received += x.traffic[0]
	p.Returned += x.traffic[1]
}

func (s *shared) sum() (t Tally) {
	for i := range s.parts {
		if p := s.parts[i].Load(); p != nil {
			p.mu.Lock()
			t.add(&p.Tally)
			p.mu.Unlock()
		}
	}
	return t
}

// StatementKinds are what the statistics of all statements distinguish.
var StatementKinds = []string{"select", "insert", "update", "delete", "commit", "other"}

func kindOf(n ast.StmtNode) int {
	switch n.(type) {
	case *ast.SelectStmt, *ast.SetOprStmt:
		return 0
	case *ast.InsertStmt, *ast.LoadDataStmt:
		return 1
	case *ast.UpdateStmt:
		return 2
	case *ast.DeleteStmt:
		return 3
	case *ast.CommitStmt:
		return 4
	}
	return 5
}

const (
	// maxShapes is how many kinds of statements are told apart. Later ones
	// count together.
	maxShapes = 4000
	// maxSample is how much of a statement is kept as an example.
	maxSample = 1024
)

// shape is what statements that differ only in literals have in common.
type shape struct {
	shared
	schema, digest, text string
	since                time.Time
	gone                 atomic.Bool // no longer listed
}

type shapes struct {
	kinds [6]shared // like StatementKinds

	mu   sync.RWMutex
	list map[string]*shape // by schema, a zero byte and text
	rest *shape            // for what does not fit
}

var digesters = sync.Pool{New: func() any { return &digester{} }}

func (l *shapes) find(schema, query string, mode pmysql.SQLMode) *shape {
	d := digesters.Get().(*digester)
	defer digesters.Put(d)
	text := d.normalize(query, mode)
	var room [512]byte
	key := append(append(append(room[:0], schema...), 0), text...)
	l.mu.RLock()
	x := l.list[string(key)]
	l.mu.RUnlock()
	if x != nil {
		return x
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	if x = l.list[string(key)]; x != nil {
		return x
	}
	if len(l.list) >= maxShapes {
		if l.rest == nil {
			l.rest = &shape{since: time.Now()}
		}
		return l.rest
	}
	if l.list == nil {
		l.list = map[string]*shape{}
	}
	sum := sha256.Sum256(text)
	x = &shape{schema: strings.Clone(schema), digest: hex.EncodeToString(sum[:]), text: string(text), since: time.Now()}
	l.list[string(key)] = x
	return x
}

// all returns the shapes, those with statements that took the most time first.
func (l *shapes) all() (list []*shape, sums []Tally) {
	l.mu.RLock()
	for _, x := range l.list {
		list = append(list, x)
	}
	if l.rest != nil {
		list = append(list, l.rest)
	}
	l.mu.RUnlock()
	known := make(map[*shape]Tally, len(list))
	for _, x := range list {
		known[x] = x.sum()
	}
	slices.SortFunc(list, func(a, b *shape) int { return int(max(min(known[b].Time-known[a].Time, 1), -1)) })
	list = slices.DeleteFunc(list, func(x *shape) bool { return known[x].Count == 0 })
	for _, x := range list {
		sums = append(sums, known[x])
	}
	return list, sums
}

func (l *shapes) forget() {
	l.mu.Lock()
	defer l.mu.Unlock()
	for _, x := range l.list {
		x.gone.Store(true)
	}
	l.list, l.rest = nil, nil
}

// EachKind calls fn with the statistics of all statements of each kind.
func (g *Settings) EachKind(fn func(kind string, t *Tally)) {
	for i, kind := range StatementKinds {
		t := g.shapes.kinds[i].sum()
		fn(kind, &t)
	}
}

// id is the connection's number, or that of the execution of an event, else 0.
func (s *Session) id() uint64 {
	if s.conn == nil {
		return s.eventID
	}
	return uint64(s.conn.ConnectionID())
}

// observe begins the statistics of a statement and returns the time.
func (s *Session) observe() time.Time {
	w := &s.work
	w.Requests.Store(0)
	w.Rows.Store(0)
	w.Read.Store(0)
	w.Locks.Store(0)
	w.Waits.Store(0)
	s.retries, s.throttled = 0, 0
	return time.Now()
}

// observed adds a statement to the statistics.
func (s *Session) observed(begin time.Time, of *shape, node ast.StmtNode, query string, res *mysql.Result, err error) {
	w := &s.work
	x := one{at: time.Now(), failed: err != nil, retries: s.retries, throttled: s.throttled, lock: time.Duration(w.Locks.Load()), waits: w.Waits.Load(),
		reqs: w.Requests.Load(), rows: w.Rows.Load(), bytes: w.Read.Load()}
	x.time = x.at.Sub(begin)
	var my *mysql.MyError
	if err != nil && errors.As(err, &my) {
		x.conflict = my.Code == mysql.ER_LOCK_DEADLOCK || my.Code == mysql.ER_CHECKREAD
	}
	if res != nil {
		if res.Resultset != nil && len(res.Fields) > 0 {
			x.sent = rowsOf(res)
		} else {
			x.affected = int64(res.AffectedRows)
		}
	}
	if node != nil {
		for _, d := range s.diag {
			if d.level != "Error" {
				x.warnings++
			}
		}
	}
	kind := kindOf(node)
	x.traffic, s.unseen = s.unseen, [2]int64{}
	s.global.shapes.kinds[kind].count(s.id(), &x, nil)
	of.count(s.id(), &x, func() string { return shown(query, maxSample) })
	limit, limitErr := s.systemVar("long_query_time", false)
	if limitErr != nil || x.time.Seconds() < limit.Float() {
		return
	}
	s.count(countSlow)
	if !s.global.slowLog() {
		return
	}
	failure := ""
	if err != nil {
		failure = err.Error()
	}
	ms := func(d time.Duration) float64 { return float64(d.Microseconds()) / 1000 }
	slog.Info("slow statement", "ms", ms(x.time), "user", s.login.User, "host", s.login.Host, "connection", s.id(), "schema", of.schema, "digest", of.digest,
		"lock_ms", ms(x.lock), "throttled_ms", ms(x.throttled), "rows_examined", x.rows, "rows_sent", x.sent, "rows_affected", x.affected,
		"read_requests", x.reqs, "bytes_read", x.bytes, "retries", x.retries, "error", failure, "statement", shown(query, 4*maxSample))
}

func (g *Settings) slowLog() bool { return g.value("slow_query_log").N != 0 }

// LogSlow logs statements that take longer than limit.
func (g *Settings) LogSlow(limit time.Duration) {
	g.values.Store("slow_query_log", store.IntValue(1))
	g.values.Store("long_query_time", store.FloatValue(limit.Seconds()))
}

// shown returns the beginning of a statement in the way that others may see it.
func shown(query string, size int) string {
	if len(query) > 8*size { // passwords are at the beginning
		query = query[:8*size]
	}
	query = strings.TrimSpace(withoutPasswords(query))
	if len(query) > size {
		query = strings.ToValidUTF8(query[:size], "") + "..."
	}
	return strings.Clone(query)
}

// needProcess fails for users who may not see what others do.
func (s *Session) needProcess() error {
	a, err := s.rights()
	if err != nil {
		return err
	}
	return a.needGlobal("PROCESS", store.Process)
}

// lazily is fixed for rows that are to be fetched when the statement runs.
func lazily(names string, rows func() ([]store.Row, error)) *listing {
	l := &listing{cols: columnsNamed(names)}
	for i := range l.cols {
		if l.cols[i].typ.kind == store.String {
			l.cols[i].length = maxSample
		}
	}
	l.rows = func(*execution, []bool) ([]store.Row, error) { return rows() }
	return l
}

func millis(d time.Duration) float64 { return float64(d.Microseconds()) / 1000 }

// unlessEmpty is nil instead of an empty text or time.
func unlessEmpty(v any) any {
	switch x := v.(type) {
	case string:
		if x == "" {
			return nil
		}
	case time.Time:
		if x.IsZero() {
			return nil
		}
		return x.UTC()
	}
	return v
}

// statementList is information_schema.FUNDB_STATEMENTS.
func (s *Session) statementList() (*listing, error) {
	if err := s.needProcess(); err != nil {
		return nil, err
	}
	return lazily("SCHEMA_NAME DIGEST DIGEST_TEXT EXECUTIONS# ERRORS# WARNINGS# CONFLICTS# RETRIES# TOTAL_MS~ AVG_MS~ MIN_MS~ P50_MS~ P95_MS~ P99_MS~ MAX_MS~ "+
		"LOCK_WAIT_MS~ THROTTLED_MS~ ROWS_SENT# ROWS_AFFECTED# ROWS_EXAMINED# READ_REQUESTS# BYTES_READ# FIRST_SEEN@ LAST_SEEN@ SAMPLE_TEXT SAMPLE_SEEN@", func() (rows []store.Row, err error) {
		list, sums := s.global.shapes.all()
		for i, x := range list {
			t := &sums[i]
			rows = append(rows, listed(unlessEmpty(x.schema), unlessEmpty(x.digest), unlessEmpty(x.text), t.Count, t.Errors, t.Warnings, t.Conflicts, t.Retries,
				millis(t.Time), millis(t.Time/time.Duration(t.Count)), millis(t.min), millis(t.quantile(0.5)), millis(t.quantile(0.95)), millis(t.quantile(0.99)), millis(t.max),
				millis(t.Lock), millis(t.Throttled), t.Sent, t.Affected, t.Examined, t.Requests, t.Bytes, x.since.UTC(), t.last.UTC(), unlessEmpty(t.sample), unlessEmpty(t.seen)))
		}
		return rows, nil
	}), nil
}

// lockWaits is information_schema.FUNDB_LOCK_WAITS.
func (s *Session) lockWaits() (*listing, error) {
	if err := s.needProcess(); err != nil {
		return nil, err
	}
	return lazily("WAITING_ID# WAITING_STATEMENT WAIT_MS~ BLOCKING_ID# BLOCKING_STATEMENT BLOCKING_IDLE_MS~ TABLE_SCHEMA TABLE_NAME", func() (rows []store.Row, err error) {
		c, err := s.catalog()
		if err != nil {
			return nil, err
		}
		of := map[uint64]*Session{}
		for _, o := range s.global.sessions.list() {
			of[o.id()] = o
		}
		about := func(id uint64) (number, statement, idle any) {
			o := of[id]
			if o == nil {
				return nil, nil, nil
			}
			if a := o.activity.Load(); a != nil {
				return int64(id), shown(a.query, maxSample), nil
			}
			return int64(id), nil, millis(time.Since(time.Unix(0, o.ended.Load())))
		}
		for _, w := range s.db.LockWaits(c.Shared()) {
			waiting, statement, _ := about(w.Waiting)
			blocking, other, idle := about(w.Blocking)
			var schema, table any
			if w.Table != nil {
				schema, table = w.Table.Schema, w.Table.Name
			}
			rows = append(rows, listed(waiting, statement, millis(time.Since(w.Since)), blocking, other, idle, schema, table))
		}
		return rows, nil
	}), nil
}

const digestTable = "events_statements_summary_by_digest"

// performanceTable returns a table of performance_schema that has statistics, or nil.
func (s *Session) performanceTable(schema, name string) (*listing, error) {
	if !strings.EqualFold(schema, "performance_schema") {
		return nil, nil
	}
	var l *listing
	switch name {
	case digestTable:
		l = lazily("SCHEMA_NAME DIGEST DIGEST_TEXT COUNT_STAR# SUM_TIMER_WAIT# MIN_TIMER_WAIT# AVG_TIMER_WAIT# MAX_TIMER_WAIT# SUM_LOCK_TIME# SUM_ERRORS# SUM_WARNINGS# "+
			"SUM_ROWS_AFFECTED# SUM_ROWS_SENT# SUM_ROWS_EXAMINED# SUM_CREATED_TMP_DISK_TABLES# SUM_CREATED_TMP_TABLES# SUM_SELECT_FULL_JOIN# SUM_SELECT_FULL_RANGE_JOIN# "+
			"SUM_SELECT_RANGE# SUM_SELECT_RANGE_CHECK# SUM_SELECT_SCAN# SUM_SORT_MERGE_PASSES# SUM_SORT_RANGE# SUM_SORT_ROWS# SUM_SORT_SCAN# SUM_NO_INDEX_USED# SUM_NO_GOOD_INDEX_USED# "+
			"SUM_CPU_TIME# MAX_CONTROLLED_MEMORY# MAX_TOTAL_MEMORY# COUNT_SECONDARY# FIRST_SEEN@ LAST_SEEN@ QUANTILE_95# QUANTILE_99# QUANTILE_999# QUERY_SAMPLE_TEXT QUERY_SAMPLE_SEEN@ QUERY_SAMPLE_TIMER_WAIT#", s.digestRows)
	case "table_io_waits_summary_by_table":
		l = lazily("OBJECT_TYPE OBJECT_SCHEMA OBJECT_NAME "+useColumns, func() ([]store.Row, error) { return s.useRows(false) })
	case "table_io_waits_summary_by_index_usage":
		l = lazily("OBJECT_TYPE OBJECT_SCHEMA OBJECT_NAME INDEX_NAME "+useColumns, func() ([]store.Row, error) { return s.useRows(true) })
	case "processlist":
		return fixed("ID# USER HOST DB COMMAND TIME# STATE INFO", s.processes(true)), nil
	default:
		return nil, nil
	}
	return l, s.needProcess()
}

// picoseconds are the unit of performance_schema.
func picoseconds(d time.Duration) int64 { return int64(min(d, 1<<63/1000-1)) * 1000 }

func (s *Session) digestRows() (rows []store.Row, err error) {
	list, sums := s.global.shapes.all()
	for i, x := range list {
		t := &sums[i]
		r := []any{unlessEmpty(x.schema), unlessEmpty(x.digest), unlessEmpty(x.text), t.Count, picoseconds(t.Time), picoseconds(t.min), picoseconds(t.Time / time.Duration(t.Count)), picoseconds(t.max),
			picoseconds(t.Lock), t.Errors, t.Warnings, t.Affected, t.Sent, t.Examined}
		for range 17 {
			r = append(r, 0)
		}
		rows = append(rows, listed(append(r, x.since.UTC(), t.last.UTC(), picoseconds(t.quantile(0.95)), picoseconds(t.quantile(0.99)), picoseconds(t.quantile(0.999)),
			unlessEmpty(t.sample), unlessEmpty(t.seen), picoseconds(t.max))...))
	}
	return rows, nil
}

// useColumns are MySQL's, but for those with times, which are not measured.
const useColumns = "COUNT_STAR# COUNT_READ# COUNT_WRITE# COUNT_FETCH# COUNT_INSERT# COUNT_UPDATE# COUNT_DELETE#"

// useRows tells what this server has done with each table or index.
func (s *Session) useRows(byIndex bool) (rows []store.Row, err error) {
	c, err := s.catalog()
	if err != nil {
		return nil, err
	}
	for _, t := range tablesOf(c, "") {
		if t.View != nil || t.Sequence != nil {
			continue
		}
		add := func(all *[4]int64, row ...any) {
			writes := all[1] + all[2] + all[3]
			rows = append(rows, listed(append(row, all[0]+writes, all[0], writes, all[0], all[1], all[2], all[3])...))
		}
		var sum [4]int64
		for _, ix := range append([]*store.Index{nil}, t.Indexes...) {
			var n [4]int64
			u := s.db.UseOf(t, ix)
			n = [4]int64{u.Read, u.Inserted, u.Updated, u.Deleted}
			for i := range n {
				sum[i] += n[i]
			}
			if byIndex {
				name := "PRIMARY"
				if ix != nil {
					name = ix.Name
				}
				add(&n, "TABLE", t.Schema, t.Name, name)
			}
		}
		if !byIndex {
			add(&sum, "TABLE", t.Schema, t.Name)
		}
	}
	return rows, nil
}

// forgetStatistics is TRUNCATE for a table of performance_schema.
func (s *Session) forgetStatistics(name string) (known bool, err error) {
	name = strings.ToLower(name)
	if name != digestTable && !strings.HasPrefix(name, "table_io_waits_summary_by_") {
		return false, nil
	}
	a, err := s.rights()
	if err == nil {
		err = a.needGlobal("PROCESS and RELOAD", store.Process)
	}
	if err == nil {
		err = a.needGlobal("PROCESS and RELOAD", store.Reload)
	}
	if err != nil {
		return true, err
	}
	if name == digestTable {
		s.global.shapes.forget()
	} else {
		s.db.ForgetUses()
	}
	return true, nil
}

// workRows calls number with the status variables about the work of statements.
// Those with a session's value are the first two.
func (s *Session) workRows(global bool, number func(name string, n int64)) {
	var t Tally
	s.global.EachKind(func(_ string, k *Tally) { t.add(k) })
	in, out := s.traffic[0], s.traffic[1]
	if global {
		in, out = t.Received, t.Returned
	}
	number("Bytes_received", in)
	number("Bytes_sent", out)
	u := s.db.Uses()
	number("Innodb_rows_read", u.Read)
	number("Innodb_rows_inserted", u.Inserted)
	number("Innodb_rows_updated", u.Updated)
	number("Innodb_rows_deleted", u.Deleted)
	number("Innodb_row_lock_current_waits", int64(s.global.Waiting()))
	number("Innodb_row_lock_waits", t.Waits)
	number("Innodb_row_lock_time", t.Lock.Milliseconds())
	number("Innodb_row_lock_time_avg", t.Lock.Milliseconds()/max(t.Waits, 1))
	number("Fundb_read_requests", t.Requests)
	number("Fundb_bytes_read", t.Bytes)
	number("Fundb_throttled_milliseconds", t.Throttled.Milliseconds())
}

// CountTraffic adds bytes that came from the client and that went to it. The
// statistics have them with the next statement.
func (s *Session) CountTraffic(in, out int64) {
	s.traffic[0] += in
	s.traffic[1] += out
	s.unseen[0] += in
	s.unseen[1] += out
}

// Waiting returns how many statements wait for row locks.
func (g *Settings) Waiting() (n int) {
	for _, o := range g.sessions.list() {
		if o.work.Waiting.Load() != 0 {
			n++
		}
	}
	return n
}
