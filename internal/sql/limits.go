package sql

import (
	"cmp"
	"math"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// interrupt ends what a session is doing. It works once, a new one takes its
// place for the next statement.
type interrupt struct {
	done   chan struct{}
	once   sync.Once
	reason error
}

func newInterrupt() *interrupt { return &interrupt{done: make(chan struct{})} }

func (i *interrupt) stop(reason error) {
	i.once.Do(func() {
		i.reason = reason
		close(i.done)
	})
}

// activity is the statement a client waits for.
type activity struct {
	query string
	since time.Time
	mu    sync.Mutex
	doing doing
}

// doing is the statement that runs, which can be one of a stored program, for EXPLAIN FOR
// CONNECTION.
type doing struct {
	st      *statement
	args    []store.Value
	catalog *store.Catalog
	modes   *modes
	frame   *spFrame // the variables of the program that it is in, as they were
}

func (a *activity) now() doing {
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.doing
}

// does notes what runs next.
func (s *Session) does(st *statement, args []store.Value, c *store.Catalog) {
	if a := s.activity.Load(); a != nil {
		var f *spFrame
		if s.frame != nil {
			f = &spFrame{}
			*f = *s.frame
			f.vals, f.new = slices.Clone(f.vals), slices.Clone(f.new)
		}
		a.mu.Lock()
		a.doing = doing{st, args, c, s.modes, f}
		a.mu.Unlock()
	}
}

// begin notes what the client asked for. The function it returns ends that.
func (s *Session) working(query string) func() {
	if s.activity.Load() != nil { // part of several statements
		return func() {}
	}
	select {
	case <-s.interrupt.Load().done:
		if !s.killed.Load() {
			s.interrupt.Store(newInterrupt())
		}
	default:
	}
	begin := time.Now()
	s.need.statement.Store(8 * int64(len(query))) // it is about to be parsed
	s.activity.Store(&activity{query: query, since: begin})
	return func() {
		s.closeScripts(false)
		s.activity.Store(nil)
		s.need.statement.Store(0)
		s.need.latest.Store(0)
		passing.Add(-s.need.passing.Swap(0))
		if s.txn == nil {
			s.need.changes.Store(0)
		}
		now := time.Now()
		s.ended.Store(now.UnixNano())
		if !s.large.Swap(false) {
			processors.small.Add(int64(now.Sub(begin)))
		}
	}
}

// interrupted returns the error for a statement that has to end early.
func (s *Session) interrupted() error {
	i := s.interrupt.Load()
	select {
	case <-i.done:
		return i.reason
	default:
		return nil
	}
}

// Kill ends the running statement and, with all, the connection.
func (s *Session) Kill(all bool) {
	reason := mysql.NewDefaultError(mysql.ER_QUERY_INTERRUPTED)
	if all {
		s.killed.Store(true)
		s.interrupt.Load().stop(reason)
		if s.Hangup != nil && (s.activity.Load() == nil || s.sending.Load() || s.receiving.Load()) {
			s.Hangup()
		}
	} else if s.activity.Load() != nil {
		s.interrupt.Load().stop(reason)
	}
}

// Killed reports whether the connection has to end.
func (s *Session) Killed() bool { return s.killed.Load() }

// Busy tells for how long the client has been waiting.
func (s *Session) Busy() time.Duration {
	if a := s.activity.Load(); a != nil {
		return time.Since(a.since)
	}
	return 0
}

// limited stops a SELECT after max_execution_time, and any statement after
// max_statement_time.
func (s *Session) limited(isSelect bool, node ast.StmtNode) (cancel func()) {
	var limit time.Duration
	if isSelect {
		if ms, hinted := executionTime(node); hinted {
			limit = time.Duration(ms) * time.Millisecond
		} else if ms, err := s.number("max_execution_time"); err == nil {
			limit = time.Duration(ms) * time.Millisecond
		}
	}
	if v, err := s.systemVar("max_statement_time", false); err == nil && v.Float() > 0 {
		if d := time.Duration(v.Float() * float64(time.Second)); limit == 0 || d < limit {
			limit = d
		}
	}
	if limit == 0 {
		return func() {}
	}
	i := s.interrupt.Load()
	t := time.AfterFunc(limit, func() {
		i.stop(errTimeUp)
	})
	return func() { t.Stop() }
}

// executionTime returns what the hint MAX_EXECUTION_TIME says, which counts
// instead of the variable. It has to be in the first SELECT of a statement.
func executionTime(node ast.StmtNode) (ms uint64, hinted bool) {
	for {
		switch n := node.(type) {
		case *ast.SelectStmt:
			for _, h := range n.TableHints {
				if h.HintName.L == "max_execution_time" {
					ms, ok := h.HintData.(uint64)
					return min(ms, math.MaxUint32), ok
				}
			}
			return 0, false
		case *ast.SetOprStmt:
			if n.SelectList == nil || len(n.SelectList.Selects) == 0 {
				return 0, false
			}
			first, ok := n.SelectList.Selects[0].(ast.StmtNode)
			if !ok {
				return 0, false
			}
			node = first
		default:
			return 0, false
		}
	}
}

var errTimeUp = mysql.NewError(3024, "Query execution was interrupted, maximum statement execution time exceeded")

// keep is grow for rows.
func (x *execution) keep(rows ...[]store.Value) error { return x.grow(rowBytes(rows...)) }

// release tells that n bytes less are kept.
func (x *execution) release(n int) { x.session.need.statement.Add(-int64(n)) }

func rowBytes(rows ...[]store.Value) (n int) {
	for _, r := range rows {
		n += 48 + 48*len(r)
		for _, v := range r {
			n += len(v.S)
		}
	}
	return n
}

func (x *execution) keepJoined(rows []store.Row) error {
	n := 64
	for _, r := range rows {
		n += 48 + 48*len(r)
		for _, v := range r {
			n += len(v.S)
		}
	}
	return x.grow(n)
}

// check is for loops that may go on for long.
func (x *execution) check() error { return x.session.interrupted() }

// first tells whether it is called for e the first time.
func (x *execution) first(e *expr) bool {
	if x == nil {
		return true
	}
	x.mu.Lock()
	defer x.mu.Unlock()
	if x.warned[e] {
		return false
	}
	if x.warned == nil {
		x.warned = map[*expr]bool{}
	}
	x.warned[e] = true
	return true
}

// numeric reports a text that is used as a number but is none.
func (x *execution) numeric(v store.Value) error { return x.numericOf(v, nil) }

// numericOf is numeric for a value that e has given.
func (x *execution) numericOf(v store.Value, e *expr) error {
	if v.K == store.JSON {
		doc, _ := jsonOf(v)
		if s, isString := doc.(string); jsonRank(doc) == 1 || jsonRank(doc) == 5 || isString && entire(s, true) {
			return nil
		}
		return x.noJSONFor("DOUBLE", e)
	}
	if !v.IsText() || v.K == store.Bytes && v.Scale == 1 || v.K == store.String && v.N == extractedMark || entire(v.S, true) {
		return nil
	}
	return x.truncated("DOUBLE", v)
}

// tooLong returns NULL with a warning for texts a client could not get.
func (x *execution) tooLong(function string) store.Value {
	if x == nil {
		return store.Value{}
	}
	x.warn("Warning", mysql.ER_WARN_ALLOWED_PACKET_OVERFLOWED, "Result of "+function+"() was larger than max_allowed_packet ("+itoa(MaxAllowedPacket)+") - truncated")
	return store.Value{}
}

// sessions are the connections to this server.
type sessions struct {
	mu   sync.Mutex
	byID map[uint64]*Session
}

// add returns how many sessions there are now.
func (l *sessions) add(s *Session) int {
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.byID == nil {
		l.byID = map[uint64]*Session{}
	}
	l.byID[s.id()] = s
	return len(l.byID)
}

func (l *sessions) size() int {
	l.mu.Lock()
	defer l.mu.Unlock()
	return len(l.byID)
}

func (l *sessions) each(fn func(*Session)) {
	l.mu.Lock()
	defer l.mu.Unlock()
	for _, s := range l.byID {
		fn(s)
	}
}

func (l *sessions) remove(s *Session) {
	l.mu.Lock()
	defer l.mu.Unlock()
	delete(l.byID, s.id())
}

func (l *sessions) list() (out []*Session) {
	l.mu.Lock()
	defer l.mu.Unlock()
	for _, s := range l.byID {
		out = append(out, s)
	}
	slices.SortFunc(out, func(a, b *Session) int { return cmp.Compare(a.id(), b.id()) })
	return out
}

// kill runs KILL.
func (s *Session) kill(x *ast.KillStmt) (*mysql.Result, error) {
	id := x.ConnectionID
	if x.Expr != nil {
		v, err := s.evaluate(x.Expr)
		if err != nil {
			return nil, err
		}
		id = uint64(v.Float())
	}
	for _, o := range s.global.sessions.list() {
		if o.id() == id {
			if a, err := s.rights(); err != nil {
				return nil, err
			} else if o.login.Account != s.login.Account && a.needGlobal("", store.Super, "CONNECTION_ADMIN") != nil {
				return nil, mysql.NewError(mysql.ER_KILL_DENIED_ERROR, "You are not owner of thread "+itoa(int(id)))
			}
			o.Kill(!x.Query)
			if err := s.interrupted(); err != nil {
				return nil, err
			}
			return ok(0, 0), nil
		}
	}
	return nil, mysql.NewError(mysql.ER_NO_SUCH_THREAD, "Unknown thread id: "+itoa(int(id)))
}

// processes lists the connections to this server.
func (s *Session) processes(full bool) (rows []store.Row) {
	a, err := s.rights()
	all := err == nil && a.global()&store.Process != 0
	for _, o := range s.global.sessions.list() {
		if !all && o.login.Account != s.login.Account {
			continue
		}
		var schema, info any
		if n := o.shownSchema.Load(); n != nil && *n != "" {
			schema = *n
		}
		command, state, seconds := "Sleep", "", 0
		if a := o.activity.Load(); a != nil {
			command, state, seconds = "Query", "executing", int(time.Since(a.since).Seconds())
			if o.work.Waiting.Load() != 0 {
				state = "Waiting for row lock"
			} else if o.sending.Load() {
				state = "Sending to client"
			}
			q := withoutPasswords(a.query)
			if r := []rune(q); !full && len(r) > 100 {
				q = string(r[:100])
			}
			info = strings.TrimSpace(q)
		}
		user := o.login.User
		if o.event != nil { // as whoever it is executed
			user, command = o.login.Account.User, "Connect"
		}
		rows = append(rows, listed(int(o.id()), user, o.address(), schema, command, seconds, state, info))
	}
	return rows
}

// address is where the client comes from, as SHOW PROCESSLIST tells it.
func (s *Session) address() string {
	if s.event != nil || s.port == "" { // or a Unix socket
		return s.login.Host
	}
	return s.login.Host + ":" + s.port
}
