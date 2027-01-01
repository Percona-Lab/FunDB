// Package sql parses, plans and executes MySQL statements.
package sql

import (
	"cmp"
	"crypto/tls"
	"errors"
	"fmt"
	"log/slog"
	"net"
	"regexp"
	"runtime/debug"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/server"
	"github.com/go-mysql-org/go-mysql/stmt"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

const maxStatementRetries = 30

// Session is one client connection. It implements server.Handler; the
// protocol library calls it from a single goroutine.
type Session struct {
	db *store.DB
	// unlogged is SET sql_log_bin = 0.
	unlogged bool
	// source is the server_id of the server whose statements this replicates, or 0.
	source uint32
	// invoker is whose rights a replicated statement needs that names no definer, or "".
	invoker string
	conn    *server.Conn // nil during the handshake
	port    string       // of the client
	tls     *tls.Conn    // nil without TLS
	parser  modeParser

	login      Login
	acting     identity // whose rights count: those of the account or of a definer
	accesses   map[identity]*rights
	accessFor  *store.Catalog // that accesses are for
	lastAccess *rights        // the one used last

	schema       string
	autocommit   bool
	isolation    string         // level of new transactions
	next         string         // level of the next transaction only, or nothing
	level        string         // of the open transaction
	nextReadOnly bool           // so is only the next one
	once         bool           // SET TRANSACTION is running, which is about the next one
	zone         *time.Location // of time_zone, nil: UTC
	bound        []store.Value  // parameters of a statement that is not DML
	using        *spUsing       // what they were given as, for OUT parameters
	readOnly     bool           // new transactions cannot write
	noWrites     bool           // the open transaction cannot
	savepoints   []savepoint
	locked       map[[2]string]bool // by LOCK TABLES; true for writing
	eventID      uint64             // see id
	event        *store.EventRun    // that it executes
	lastInsertID uint64
	gtidNext     string     // of SET gtid_next, unless it is AUTOMATIC
	txn          *store.Txn // open explicit transaction
	xa           *xaState   // nil without an XA transaction
	temps        *store.Temporaries
	userVars     map[string]store.Value
	logging      bool                   // it only makes the text for the binary log
	settings     map[string]store.Value // system variables this session has changed
	clock        time.Time              // what SET timestamp made it, or zero
	global       *Settings
	compat       store.Compat
	bulkLoad     bool
	fast         *fastLoad
	received     ast.StmtNode   // that the client has sent
	loading      *loading       // LOAD DATA, while it runs
	lockMode     store.LockMode // of the next transactions
	replacing    bool           // CREATE OR REPLACE is running
	// filling is the new table that CREATE TABLE ... SELECT fills, even if there is a
	// temporary one of that name.
	filling    *ast.TableName
	lastValues map[int64]int64 // of sequences, by the table's id
	modes      *modes
	collation  string          // as SET NAMES gave it
	text       store.Collation // the one that is used for it
	diag       []diagnostic
	last       [2]int64   // warnings and errors of the statement before this one
	counts     []int64    // for SHOW STATUS, like counterNames
	work       store.Work // of the running statement
	retries    int64      // likewise
	throttled  time.Duration
	quotasOf   *store.Catalog // that the quotas of the account are from
	traffic    [2]int64       // bytes from and to the client
	unseen     [2]int64       // those that the statistics do not have yet
	large      atomic.Bool    // the statement uses several cores, see gate
	canQueue   bool           // it can start over, so it may have to wait for others
	turn       bool           // it is its turn to be one of the largest queries
	hurry      atomic.Bool    // it was too slow for the 5 second limit already

	foundRows uint64 // for FOUND_ROWS()
	rowCount  int64  // for ROW_COUNT()

	// For stored programs, see sprun.go.
	names    *spScope // visible to the running statement
	frame    *spFrame // of the program that is running
	inner    *caller  // the statement that called the function or trigger
	calls    []string // programs that are running
	programs map[any]*spProgram
	packages map[string]*spPackage // see package.go
	replaces bool                  // CREATE OR REPLACE is being read
	nested   int                   // packages whose text is being read
	refs     []*spRows             // cursors that variables hold, nil for closed ones
	past     diagnostic            // what the statement before ended with, for SQLCODE
	returned []store.Value         // the row that a function has returned
	// returnsRow tells that a function may return a row where one is computed.
	returnsRow bool
	// taken is the number of columns of the last result that a cursor or INTO took.
	taken    int
	modesFor map[string]*modes
	binary   bool // the client wants results in the binary format
	more     func(*mysql.Result) error

	// For JavaScript, see scripts.go.
	scriptsMu    sync.Mutex
	scripts      atomic.Pointer[scripts]
	scriptModes  map[string]*modes
	scriptClient func(*mysql.Result) error // takes the results that a script passes on
	direct       bool                      // the result of the next statement goes to the client as it is
	sent         bool                      // some of its rows have
	// Cursor tells that the client wants to fetch the result of a prepared statement later.
	Cursor  bool
	sending atomic.Bool // rows, see delivery
	// receiving tells that a file of the client has not arrived completely.
	receiving atomic.Bool

	prepared map[*stmt.PreparedStmt]*statement
	named    map[string]*statement // of PREPARE
	varMu    sync.Mutex            // guards userVars while a statement runs
	oldVars  []oldVar
	keepVars bool // a statement is running that may have to start over

	assigning bool // a stored program computes a value to keep
	mayStore  bool // the same for SET, which allows functions with OUT parameters

	// For KILL and SHOW PROCESSLIST, which come from other sessions.
	Hangup      func()      // closes the connection
	Gone        func() bool // reports whether the client has closed it
	activity    atomic.Pointer[activity]
	need        need
	ended       atomic.Int64 // when the last one did
	interrupt   atomic.Pointer[interrupt]
	schemas     []*string       // to which the programs that run return
	owner       store.NameOwner // of names
	lockedNames map[string]int  // locked with GET_LOCK, how often
	killed      atomic.Bool
	shownSchema atomic.Pointer[string]
}

// diagnostic is a row of SHOW WARNINGS.
type diagnostic struct {
	level   string
	code    uint16
	message string
	state   string // SQLSTATE, or the usual one of the code
	items   map[string]string
}

// maxDiagnostics is MySQL's default for max_error_count.
const maxDiagnostics = 1024

func (s *Session) note(level string, code uint16, message string) {
	if level == "Note" && !s.isOn("sql_notes") {
		return
	}
	if most, _ := s.number("max_error_count"); len(s.diag) < int(most) {
		s.diag = append(s.diag, diagnostic{level: level, code: code, message: message})
	}
}

func (x *execution) warn(level string, code uint16, message string) {
	x.mu.Lock()
	defer x.mu.Unlock()
	x.session.note(level, code, message)
}

// warnError turns an error that IGNORE lets pass into a warning.
func (x *execution) warnError(err error) bool {
	var my *mysql.MyError
	if !errors.As(err, &my) {
		return false
	}
	if my.Code == mysql.ER_SUBQUERY_NO_1_ROW && x.session.compat == store.MySQL97 {
		return false
	}
	switch my.Code {
	case mysql.ER_DUP_ENTRY, mysql.ER_BAD_NULL_ERROR, mysql.ER_SUBQUERY_NO_1_ROW, erCheckViolated, erConstraintFailed, mysql.ER_VIEW_CHECK_FAILED, mysql.ER_NO_REFERENCED_ROW_2, mysql.ER_ROW_IS_REFERENCED_2, 1526, 1748:
		x.warn("Warning", my.Code, my.Message)
		return true
	}
	return false
}

func (s *Session) userVar(name string) store.Value {
	s.varMu.Lock()
	defer s.varMu.Unlock()
	return s.userVars[strings.ToLower(name)]
}

func (s *Session) setUserVar(name string, v store.Value) {
	if v.IsAddress() {
		v = store.StringValue(v.String()).Collated(s.text)
	} else if v.K == store.JSON { // a variable has no such type
		v = store.StringValue(v.String()).Collated(store.BinaryPad)
	}
	s.varMu.Lock()
	defer s.varMu.Unlock()
	name = strings.ToLower(name)
	if s.inner != nil || s.keepVars {
		old, known := s.userVars[name]
		s.oldVars = append(s.oldVars, oldVar{name: name, val: old, known: known})
	}
	s.need.variables.Add(int64(len(v.S) - len(s.userVars[name].S)))
	s.userVars[name] = v
}

// oldVar is what a user variable was before the running statement.
type oldVar struct {
	name  string
	val   store.Value
	known bool
	undo  func() // for something else than a user variable
}

// undo remembers what to do when the running statement has to start over.
func (s *Session) undo(fn func()) {
	if s.inner != nil || s.keepVars {
		s.oldVars = append(s.oldVars, oldVar{undo: fn})
	}
}

// resetVars restores the user variables that an earlier try has changed.
func (s *Session) resetVars() {
	for i := len(s.oldVars) - 1; i >= 0; i-- {
		if o := s.oldVars[i]; o.undo != nil {
			o.undo()
		} else if o.known {
			s.need.variables.Add(int64(len(o.val.S) - len(s.userVars[o.name].S)))
			s.userVars[o.name] = o.val
		} else {
			s.need.variables.Add(-int64(len(s.userVars[o.name].S)))
			delete(s.userVars, o.name)
		}
	}
	s.oldVars = s.oldVars[:0]
}

// NewSession returns a session with MySQL's default settings.
func NewSession(db *store.DB, global *Settings) *Session {
	modes, err := parseModes(global.value("sql_mode").String(), global.Compat() == store.MariaDB)
	if err != nil {
		panic(err)
	}
	s := &Session{db: db, temps: db.Temporaries(), global: global, compat: global.Compat(), modes: modes, bulkLoad: global.BulkLoad.Load(), autocommit: true,
		prepared: map[*stmt.PreparedStmt]*statement{}, named: map[string]*statement{}, userVars: map[string]store.Value{},
		settings: map[string]store.Value{}}
	s.text = s.defaultCollation()
	s.collation = s.text.String()
	s.db = db.Logged(s.logged).Stoppable(s.interrupted, func() time.Duration {
		seconds, _ := s.number("lock_wait_timeout")
		return time.Duration(seconds) * time.Second
	})
	s.parser.SetSQLMode(modes.parser)
	s.interrupt.Store(newInterrupt())
	s.isolation = global.value("transaction_isolation").String()
	s.lockMode = lockModes[global.value(lockMode).String()]
	if z := global.value("time_zone").String(); z != "SYSTEM" {
		s.setZone(z)
	}
	return s
}

// Attach gives the session its connection once the client is authenticated.
func (s *Session) Attach(c *server.Conn) {
	s.conn = c
	c.UnsetStatus(mysql.SERVER_STATUS_AUTOCOMMIT | mysql.SERVER_STATUS_NO_BACKSLASH_ESCAPED) // of the session before
	c.SetStatus(s.InitialStatus())
	if s.port == "" { // later c.Conn changes, and others ask for the port
		_, s.port, _ = net.SplitHostPort(c.RemoteAddr().String())
		s.tls, _ = c.Conn.Conn.(*tls.Conn)
	}
	most := &s.global.status().most
	for n := int64(s.global.sessions.add(s)); ; {
		if old := most.Load(); n <= old || most.CompareAndSwap(old, n) {
			break
		}
	}
	if name := handshakeCollations[c.CollationID()]; name != "" {
		if coll, known := s.collationFor(name); known {
			s.collation, s.text = name, coll
			if s.maria() && accepted(name) { // MariaDB gives clients that ask for UTF-8 its default
				s.collation = coll.String()
			}
		}
	}
}

// Renew ends the session and returns a new one for the same connection and
// account, as after COM_RESET_CONNECTION.
func (s *Session) Renew() *Session {
	login := s.login
	s.login.Meter = nil // the client stays
	s.Close()
	n := NewSession(s.db, s.global)
	n.Hangup, n.Gone, n.Cursor, n.schema, n.port, n.tls = s.Hangup, s.Gone, s.Cursor, s.schema, s.port, s.tls
	n.SignIn(login)
	n.Attach(s.conn)
	return n
}

// Move ends the session and returns one for the same connection to another
// instance, in which nobody is signed in yet.
func (s *Session) Move(db *store.DB, global *Settings) *Session {
	s.Close()
	n := NewSession(db, global)
	n.Hangup, n.Gone, n.Cursor, n.port, n.tls, n.conn = s.Hangup, s.Gone, s.Cursor, s.port, s.tls, s.conn
	return n
}

// LeaveDB leaves the session without a current database.
func (s *Session) LeaveDB() { s.useSchema("") }

// handshakeCollations are the Unicode collations by the numbers that clients
// use for them.
var handshakeCollations = map[uint16]string{45: "utf8mb4_general_ci", 46: "utf8mb4_bin", 224: "utf8mb4_unicode_ci", 246: "utf8mb4_unicode_520_ci", 2304: mariaCollation}

// Close abandons the open transaction, if any.
func (s *Session) Close() {
	s.signOut()
	if s.id() != 0 {
		s.global.sessions.remove(s)
		s.global.replicas.Delete(s)
	}
	if s.txn != nil {
		s.txn.Rollback()
		s.txn = nil
	}
	if err := s.endFast(false); err != nil {
		slog.Warn("a load was not undone", "error", err)
	}
	s.setXA(nil)
	s.unlockTables()
	s.closeScripts(true)
	if _, err := s.unlockNames(); err != nil {
		slog.Warn("locks on names were not released", "error", err)
	}
	if err := s.temps.Close(); err != nil {
		slog.Warn("temporary tables were not removed", "error", err)
	}
}

// statement is a parsed statement and, for DML, its cached plan.
type statement struct {
	node    ast.StmtNode
	params  int
	tables  bool // it reads or changes tables
	schema  string
	shape   *shape                      // for statistics, nil until it has run
	into    func([][]store.Value) error // SELECT ... INTO: takes the rows
	names   *spScope                    // of the stored program it is in
	export  *exportClause               // INTO OUTFILE or INTO DUMPFILE
	out     *exporting                  // while it runs
	explain *explaining                 // EXPLAIN
	measure *measure                    // what it does is measured, for EXPLAIN ANALYZE

	catalog   *store.Catalog // what the plan was made for
	access    *rights        // and for whom
	types     []typ
	plan      plan
	uses      []*store.Table
	stats     []*store.Statistics // that the plan relies on
	serial    bool                // it calls stored functions
	exclusive bool                // it locks rows as if to change them
}

// keeps tells that the client gets no rows, as they go to variables or a file.
func (st *statement) keeps() bool { return st.into != nil || st.export != nil }

// parseWithin parses a statement of a stored program.
func (s *Session) parseWithin(names *spScope, query string) (*statement, error) {
	before := s.names
	s.names = names
	defer func() { s.names = before }()
	st, err := s.parse(names.elementFields(query, s.modes))
	if err == nil && names.hasRecords() {
		if _, isCustom := st.node.(*custom); !isCustom {
			st.node.Accept(rowNames{names})
		}
	}
	return st, err
}

// parseSQL calls the parser library, which panics in some places.
func (s *Session) parseSQL(query string) (nodes []ast.StmtNode, err error) {
	defer func() {
		if r := recover(); r != nil {
			nodes, err = nil, fmt.Errorf("%v", r)
		}
	}()
	nodes, _, err = s.parser.ParseSQL(query)
	return nodes, err
}

var defaultInParentheses = regexp.MustCompile(`(?i)\bdefault\s*\(\s*['"0-9+-]`)

// constantDefault tells whether query may define a column with a constant in parentheses, which is
// an expression, unlike what the parser makes of it.
func constantDefault(query string) bool {
	q := strings.TrimLeft(query, " \t\r\n")
	return q != "" && (q[0]|0x20 == 'c' || q[0]|0x20 == 'a') && defaultInParentheses.MatchString(q)
}

// parseMore parses what the parser knows, and more after changing the text. err is
// the error of the parser, wrong one that says exactly what is wrong.
func (s *Session) parseMore(query string) (nodes []ast.StmtNode, err, wrong error) {
	if s.modes.emptyNull {
		defer func() {
			for _, n := range nodes {
				n.Accept(noEmptyText{})
			}
		}()
	}
	if s.modes.oracle {
		defer func() {
			if err == nil && wrong == nil && nodes != nil {
				wrong = s.inOracle(nodes)
			}
		}()
	} else if nodes, err = s.parseSQL(query); err == nil && !vectorIndex.MatchString(query) && !constantDefault(query) && !hasCollect(query) && !strings.Contains(query, ownComment) {
		return nodes, nil, nil
	}
	changed, cuts, wrong := rewrite(query, s.modes.parser)
	if my, is := wrong.(*mysql.MyError); is && my.Code == erTableFunctionAlias {
		wrong = s.tableWithoutAlias()
	}
	if wrong != nil {
		return nil, nil, wrong
	}
	if s.modes.oracle {
		nodes, err = s.parseSQL(changed)
		if err == nil {
			for _, x := range nodes {
				x.Accept(oldNames{query, cuts})
			}
		}
	} else if changed != query {
		if nodes, again := s.parseSQL(changed); again == nil {
			for _, x := range nodes {
				x.Accept(oldNames{query, cuts})
			}
			return nodes, nil, nil
		}
	}
	if err == nil {
		return nodes, nil, nil
	}
	if nodes := s.parseReturning(changed); nodes != nil {
		return nodes, nil, nil
	}
	if s.maria() {
		if quoted := quoteNames(changed, s.modes.parser); quoted != changed {
			if nodes, again := s.parseSQL(quoted); again == nil {
				return nodes, nil, nil
			} else if nodes := s.parseReturning(quoted); nodes != nil {
				return nodes, nil, nil
			}
		}
	}
	return nil, err, nil
}

func (s *Session) parse(query string) (*statement, error) {
	if strings.Contains(query, "/*") {
		query = s.versioned(query)
	}
	if st, err := s.parseExplain(query); st != nil || err != nil {
		return st, err
	}
	if c, end, err := s.parseCustom(query); err != nil {
		return nil, err
	} else if c != nil {
		if l := (&lexer{text: query, at: end, mode: s.modes.parser}); l.next().kind != 0 {
			if t := l.next(); t.kind != 0 {
				return nil, syntaxError(query[t.at:])
			}
		}
		return &statement{node: c, schema: s.schema, names: s.names}, nil
	}
	if err := s.dollarQuoted(query); err != nil {
		return nil, err
	}
	if st, err := s.parseExport(query); st != nil || err != nil {
		return st, err
	}
	nodes, err, wrong := s.parseMore(query)
	if m := workWord.FindStringSubmatchIndex(query); err != nil && m != nil { // the parser does not know BEGIN WORK
		nodes, err, wrong = s.parseMore(query[:m[2]] + strings.Repeat(" ", m[3]-m[2]) + query[m[3]:])
	}
	if wrong != nil {
		return nil, wrong
	}
	var into func([][]store.Value) error
	if err != nil {
		if rest, targets, found := splitInto(query, s.modes.parser); found {
			if nodes, err, wrong = s.parseMore(rest); wrong != nil {
				return nil, wrong
			}
			if err == nil {
				if into, err = s.storeInto(targets); err != nil {
					return nil, err
				}
			}
		}
	}
	if err != nil {
		return nil, parseError(query, err)
	}
	switch len(nodes) {
	case 0:
		if strings.Trim(query, " \t\r\n;") == "" {
			return nil, mysql.NewDefaultError(mysql.ER_EMPTY_QUERY)
		}
		nodes = []ast.StmtNode{&ast.SetStmt{}} // nothing but a comment does nothing
	case 1:
	default:
		return nil, syntaxError(strings.TrimSpace(nodes[1].Text()))
	}
	st := &statement{node: nodes[0], schema: s.schema, into: into, names: s.names}
	st.params, st.tables = inspect(st.node)
	return st, nil
}

var workWord = regexp.MustCompile(`(?i)^\s*(?:begin|commit|rollback)\s+(work)\b`)

// planFor returns the statement's plan for catalog c and parameters args,
// which are nil while the statement is being prepared.
func (s *Session) planFor(st *statement, c *store.Catalog, args []store.Value) (plan, error) {
	rights := s.accessIn(c)
	current := st.plan != nil && st.catalog == c && st.access == rights && len(st.types) == len(args) && !slices.ContainsFunc(st.stats, (*store.Statistics).Stale)
	for i, a := range args {
		if !current {
			break
		}
		t := st.types[i]
		current = current && (a.IsNull() || a.K == t.kind && (a.K == store.String && a.Collation() == t.coll || a.K != store.String && int(a.Scale) == t.scale))
	}
	if current {
		return st.plan, nil
	}
	types := make([]typ, len(args))
	for i, a := range args {
		if types[i] = typeOf(a); a.IsNull() && len(st.types) == len(args) {
			types[i] = st.types[i] // a NULL fits whatever was there before
		}
		types[i].notNull = false
	}
	pl := &planner{session: s, catalog: c, access: rights, schema: st.schema, params: types, args: args, names: st.names}
	p, err := pl.plan(st.node)
	if err != nil {
		return nil, err
	}
	_, explains := st.node.(*ast.ExplainStmt)
	st.uses, st.serial, st.exclusive = pl.uses, pl.calls, pl.exclusive && !explains
	if pl.volatile {
		st.plan = nil
		return p, nil
	}
	st.plan, st.catalog, st.access, st.types = p, c, rights, types
	st.stats = nil
	for _, s := range pl.stats {
		if s != nil {
			st.stats = append(st.stats, s)
		}
	}
	return p, nil
}

// readsDiagnostics reports whether n shows the warnings of the statement
// before it, which it therefore keeps.
func readsDiagnostics(n ast.StmtNode) bool {
	if c, isCustom := n.(*custom); isCustom {
		return c.keep
	}
	x, isShow := n.(*ast.ShowStmt)
	return isShow && (x.Tp == ast.ShowWarnings || x.Tp == ast.ShowErrors)
}

// changes reports whether a statement stores what it computes, and fails if it
// cannot.
func (st *statement) changes() bool {
	if st.measure != nil && !st.measure.writes {
		return false
	}
	switch x := st.node.(type) {
	case *ast.InsertStmt:
		return !x.IgnoreErr
	case *ast.UpdateStmt:
		return !x.IgnoreErr
	case *ast.DeleteStmt:
		return !x.IgnoreErr
	}
	return false
}

// perform runs the plan of a statement.
func (st *statement) perform(p plan, x *execution, ids *autoIDs, binary bool) (*mysql.Result, *store.Batch, error) {
	if st.measure != nil {
		return st.measure.perform(p, x, ids, binary)
	}
	return p.run(x, ids, binary)
}

func isDML(n ast.StmtNode) bool {
	switch n.(type) {
	case *ast.SelectStmt, *ast.SetOprStmt, *ast.InsertStmt, *ast.UpdateStmt, *ast.DeleteStmt:
		return true
	}
	return false
}

func (s *Session) execute(st *statement, args []store.Value, binary bool) (res *mysql.Result, err error) {
	defer func() {
		if r := recover(); r != nil {
			slog.Error("panic while executing a statement", "panic", r, "stack", string(debug.Stack()))
			s.endTxn(false)
			res, err = nil, mysql.NewError(mysql.ER_UNKNOWN_ERROR, "Internal error; see the server log")
		}
	}()
	s.count(countQuestions)
	if err := s.metered(st.node); err != nil {
		return nil, err
	}
	res, err = s.step(st, args, binary)
	count := uint16(len(s.diag))
	if s.conn != nil {
		s.conn.SetWarnings(count)
	}
	if res != nil {
		res.Warnings = count
		if strings.HasSuffix(res.StatusMessage, warningsMark) {
			res.StatusMessage += strconv.Itoa(int(count))
		}
	}
	return res, err
}

// step runs a statement of the client or of a stored program and keeps its
// diagnostics.
func (s *Session) step(st *statement, args []store.Value, binary bool) (*mysql.Result, error) {
	if s.login.Expired {
		if c, isCustom := st.node.(*custom); !isCustom || !c.password {
			return nil, mysql.NewError(erMustChange, "You must reset your password using ALTER USER statement before executing this statement.")
		}
	}
	if !readsDiagnostics(st.node) {
		s.last = [2]int64{int64(len(s.diag)), 0}
		for _, d := range s.diag {
			if d.level == "Error" {
				s.last[1]++
			}
		}
		if s.diag != nil || st.tables {
			s.forget()
		}
	}
	before := s.names
	s.names, s.binary = st.names, binary
	res, err := s.run(st, args, binary)
	s.names = before
	s.xaLost(err)
	if e := s.cleanTemporaries(); e != nil { // of functions
		slog.Warn("temporary tables were not removed", "error", e)
	}
	var my *mysql.MyError
	if errors.As(err, &my) && my.Code == mysql.ER_QUERY_INTERRUPTED {
		if why := s.interrupted(); why != nil {
			err = why
		}
	}
	if s.maria() {
		err = inMariaDB(err)
	}
	if errors.As(err, &my) {
		if my.Code == mysql.ER_DUP_ENTRY {
			err = shortEntry(my, s.maria())
		}
		switch my.Code {
		case mysql.ER_LOCK_DEADLOCK, mysql.ER_CHECKREAD:
			s.count(countConflicts)
		case mysql.ER_LOCK_WAIT_TIMEOUT:
			s.count(countLockTimeouts)
		}
		if n := len(s.diag); n == 0 || s.diag[n-1].code != my.Code || s.diag[n-1].message != my.Message {
			s.note("Error", my.Code, my.Message)
			if n := len(s.diag); n > 0 {
				s.diag[n-1].state = my.State
			}
		}
	}
	if s.rowCount = -1; err == nil && res != nil && (res.Resultset == nil || len(res.Fields) == 0) {
		s.rowCount = int64(res.AffectedRows)
	}
	return res, err
}

// send passes a result of a stored procedure to the client, which gets another
// one later.
func (s *Session) send(res *mysql.Result) error {
	if s.more != nil {
		return s.more(res)
	}
	return s.sendNow(res)
}

func (s *Session) sendNow(res *mysql.Result) error {
	s.conn.SetStatus(mysql.SERVER_MORE_RESULTS_EXISTS)
	defer s.conn.UnsetStatus(mysql.SERVER_MORE_RESULTS_EXISTS)
	if err := s.conn.WriteValue(res); err != nil {
		return err
	}
	return s.conn.Flush()
}

func (s *Session) run(st *statement, args []store.Value, binary bool) (*mysql.Result, error) {
	s.countStatement(st.node)
	if s.inner == nil {
		if err := s.beforeStatement(st); err != nil {
			return nil, err
		}
		s.received = st.node
	}
	if err := s.interrupted(); err != nil {
		return nil, err
	}
	if err := s.inXA(st); err != nil {
		return nil, err
	}
	if st.explain != nil {
		return s.runExplain(st, args, binary)
	}
	if isDML(st.node) {
		if s.inner == nil {
			_, isInsert := st.node.(*ast.InsertStmt)
			defer s.limited(!isInsert && !st.changes(), st.node)()
		}
		if st.export != nil {
			return s.exportDML(st, args)
		}
		res, err := s.dml(st, args, binary)
		if err != nil && s.dividable(st, args) && exceedsTransaction(err) {
			res, err = s.divided(st)
		}
		if err == nil && st.into != nil && res.Resultset != nil && len(res.Fields) > 0 {
			res = ok(1, 0)
		}
		return res, err
	}
	if len(args) > 0 {
		before := s.bound
		s.bound = args
		defer func() { s.bound = before }()
	}
	if _, isCall := st.node.(*ast.CallStmt); isCall && s.inner == nil {
		defer s.limited(false, st.node)()
	}
	return s.other(st.node, binary)
}

// noTables is the catalog for statements that do not use any.
var noTables = &store.Catalog{}

// dml runs a statement in the open transaction, or in one of its own that is
// retried when it conflicts with others.
func (s *Session) dml(st *statement, args []store.Value, binary bool) (*mysql.Result, error) {
	var ids autoIDs
	direct := s.direct
	s.direct, s.sent = false, false
	if s.inner != nil && st.tables {
		return s.innerDML(st, args, binary)
	}
	if !st.tables { // such as SELECT @@version
		s.does(st, args, noTables)
		p, err := s.planFor(st, noTables, args)
		if err != nil {
			return nil, err
		}
		x := s.execution(nil, args)
		x.into, x.export, x.changing, x.direct = st.into, st.out, s.assigning, direct
		res, _, err := st.perform(p, x, &ids, binary)
		if err == nil {
			s.foundRows = x.found
		}
		return res, toMySQL(err)
	}
	s.keepVars, s.oldVars = true, s.oldVars[:0]
	defer func() { s.keepVars = false }()
	if s.txn == nil && !s.autocommit {
		if err := s.begin(); err != nil {
			return nil, err
		}
	}
	if s.txn != nil {
		if err := s.splitBulkLoad(); err != nil {
			return nil, err
		}
		if err := s.txn.Arrive(st.changes() || s.level == "SERIALIZABLE" || locksRows(st)); err != nil {
			s.endTxn(false)
			return nil, toMySQL(err)
		}
		if strings.HasPrefix(s.level, "READ") {
			if err := s.txn.Renew(); err != nil {
				s.endTxn(false)
				return nil, toMySQL(err)
			}
		}
		res, err := s.runDML(s.txn, st, args, &ids, binary, direct)
		var fe fdb.Error
		if errors.As(err, &fe) {
			s.endTxn(false) // the FoundationDB transaction is unusable now
		}
		if err == nil {
			err = s.splitBulkLoad()
		}
		return s.finish(res, &ids, err)
	}
	tx, err := s.db.Begin()
	if err != nil {
		return nil, toMySQL(err)
	}
	defer tx.Close()
	tx.Long()
	tx.Unlogged, tx.LockMode = s.unlogged, s.lockMode
	s.charge(tx)
	tx.Pace = s.pace(tx, st.node)
	s.canQueue = !st.changes()
	defer s.endTurn()
	for try := 1; ; try++ {
		res, err := s.runDML(tx, st, args, &ids, binary, direct)
		if err == nil {
			err = tx.Commit()
		}
		if err == nil {
			if err = s.stored(); err != nil {
				return nil, toMySQL(err)
			}
		}
		if err == nil { // this was the transaction that SET TRANSACTION was for
			s.next, s.nextReadOnly = "", false
		}
		if errors.Is(err, errQueue) {
			if err = s.waitTurn(); err == nil {
				err = tx.Refresh() // the 5 seconds start now
			}
			if err != nil {
				return nil, toMySQL(err)
			}
			try--
			continue
		}
		if errors.Is(err, store.ErrDefinitionChanged) { // the next try begins with the new one
			err = fdb.Error{Code: store.ErrNotCommitted}
		}
		var fe fdb.Error
		if err == nil || direct && s.sent || !errors.As(err, &fe) || !retryable(fe) || try == maxStatementRetries ||
			// A statement too slow for the 5 second limit will not get faster.
			fe.Code == store.ErrTransactionTooOld && (try >= 3 || s.loading != nil || errors.Is(err, store.ErrHistoryLost)) {
			return s.finish(res, &ids, err)
		}
		s.hurry.Store(fe.Code == store.ErrTransactionTooOld)
		s.count(countRetries)
		s.retries++
		if tx.Retry(fe) != nil {
			return nil, toMySQL(err)
		}
	}
}

// splitBulkLoad continues in a new transaction if the session is loading data
// and the current one is getting too large or too old.
func (s *Session) splitBulkLoad() error {
	if !s.bulkLoad || s.xa != nil || !s.txn.Spent() {
		return nil
	}
	if err := s.endTxn(true); err != nil {
		return err
	}
	return s.begin()
}

func (s *Session) finish(res *mysql.Result, ids *autoIDs, err error) (*mysql.Result, error) {
	if err != nil {
		return nil, toMySQL(err)
	}
	if ids.count > 0 && !ids.hidden && !ids.unused {
		s.lastInsertID = ids.first
	}
	return res, nil
}

// currentLevel is the isolation level of the statement that runs.
func (s *Session) currentLevel() string {
	if s.txn != nil {
		return s.level
	}
	return cmp.Or(s.next, s.isolation)
}

func (s *Session) execution(tx *store.Txn, args []store.Value) *execution {
	now := s.now()
	if tx != nil {
		tx.Now = store.DatetimeValue(now.UTC(), 6)
	}
	return &execution{id: executions.Add(1), session: s, tx: tx, args: args, now: now, locking: s.txn != nil && s.level == "SERIALIZABLE", frame: s.frame}
}

// runDML runs a statement in tx. It starts with the catalog of earlier
// statements, whose check arrives along with the first data that is read, and
// starts over in the rare case that a DDL statement has changed the catalog.
func (s *Session) runDML(tx *store.Txn, st *statement, args []store.Value, ids *autoIDs, binary, direct bool) (*mysql.Result, error) {
	seconds, err := s.number("innodb_lock_wait_timeout")
	if err != nil {
		return nil, err
	}
	tx.Stop, tx.LockWait = s.interrupt.Load().done, time.Duration(seconds)*time.Second
	if tx.Pinned = false; s.txn != nil && s.level == "REPEATABLE-READ" {
		on, err := s.number("innodb_snapshot_isolation")
		if err != nil {
			return nil, err
		}
		tx.Pinned = on != 0
	}
	if tx.Packing, err = s.packing(); err != nil {
		return nil, err
	}
	c := s.temps.View(s.db.CachedCatalog())
	if _, inserts := st.node.(*ast.InsertStmt); inserts || c == nil {
		// Allocating ids is a write of its own and needs the right table.
		var err error
		if c, err = tx.Catalog(); err != nil {
			return nil, err
		}
		c = s.temps.View(c)
	}
	s.does(st, args, c)
	confirmed, writing := false, writesRows(st)
	if writing {
		tx.Expects()
	}
	for {
		var res *mysql.Result
		var writes *store.Batch
		mark := tx.Mark()
		s.diag = nil // of an earlier try
		s.resetVars()
		p, err := s.planFor(st, c, args)
		if err == nil {
			err = s.checkLocks(st, p)
		}
		if err == nil && (st.measure == nil || st.measure.writes) {
			err = s.mayChange(p, st.exclusive)
		}
		if err == nil {
			err = s.temporaryInXA(st)
		}
		if err == nil {
			tx.Assume(c.Shared())
			x := s.execution(tx, args)
			x.export, x.direct, x.catalog = st.out, direct && !st.serial, c.Shared()
			x.into, x.serial, x.uses, x.changing = st.into, st.serial, st.uses, st.changes()
			if res, writes, err = st.perform(p, x, ids, binary); writes == nil && err == nil {
				s.foundRows = x.found
			}
		}
		sent := direct && s.sent // it cannot start over, and settled has found no reason to
		if writing {
			if e := s.meetsPrepared(tx, st, mark, res, writes, err); e != nil {
				err = e
			}
		}
		if s.txn != nil && !confirmed && !sent && s.doubtful(st, res, err) {
			confirmed = true
			if e := tx.Confirm(); e != nil {
				err = e
			}
		}
		if !sent && errors.Is(err, store.ErrStale) {
			if err = tx.RollbackTo(mark); err == nil {
				err = tx.Refresh()
			}
			if err != nil {
				return nil, err
			}
			continue
		}
		current, checkErr := tx.Catalog()
		if checkErr != nil {
			return nil, checkErr
		}
		if !sent && current.Shared() != c.Shared() {
			c = s.temps.View(current)
			tx.ForgetReads()
			if err := tx.RollbackTo(mark); err != nil {
				return nil, err
			}
			continue
		}
		if err := tx.CheckSnapshot(); err != nil {
			return nil, err
		}
		if err := tx.KeepReads(); err != nil {
			return nil, err
		}
		var fe fdb.Error
		if err != nil && !errors.As(err, &fe) {
			if err := tx.RollbackTo(mark); err != nil {
				return nil, err
			}
		}
		if err == nil && writes != nil {
			writes.Apply()
		}
		return res, err
	}
}

// failedOnData tells whether an error can be because of the rows that are there.
func failedOnData(err error) bool {
	var fe fdb.Error
	return !errors.As(err, &fe) && !errors.Is(err, store.ErrStale) && !errors.Is(err, store.ErrLockNoWait) &&
		!errors.Is(err, store.ErrLockTimeout) && !errors.Is(err, store.ErrInterrupted) && !errors.Is(err, errQueue)
}

// doubtful reports whether the outcome of a statement in a transaction is worth a
// second look at the data, which may have changed since the transaction began:
// it has failed, it was to change or lock rows and has found none, or it has read
// them FOR SHARE, which takes no locks that would tell.
func (s *Session) doubtful(st *statement, res *mysql.Result, err error) bool {
	if err != nil {
		return failedOnData(err)
	}
	if s.level != "REPEATABLE-READ" || res == nil {
		return false
	}
	if st.changes() {
		return res.AffectedRows == 0
	}
	q, isSelect := st.node.(*ast.SelectStmt)
	return res.Resultset != nil && rowsOf(res) == 0 || isSelect && q.LockInfo != nil &&
		(q.LockInfo.LockType == ast.SelectLockForShare || q.LockInfo.LockType == ast.SelectLockForShareNoWait)
}

// locksRows tells whether a statement is a SELECT that locks what it reads.
func locksRows(st *statement) bool {
	q, isSelect := st.node.(*ast.SelectStmt)
	return isSelect && q.LockInfo != nil && q.LockInfo.LockType != ast.SelectLockNone
}

// mayChange fails if p changes tables, or locks them as if to change them, although
// the transaction is only for reading.
func (s *Session) mayChange(p plan, exclusive bool) error {
	if (s.txn != nil && s.noWrites || s.txn == nil && (s.readOnly || s.nextReadOnly)) &&
		(exclusive || slices.ContainsFunc(changes(p), func(t *store.Table) bool { return !t.Temporary })) {
		return mysql.NewDefaultError(mysql.ER_CANT_EXECUTE_IN_READ_ONLY_TRANSACTION)
	}
	return nil
}

func (s *Session) begin() error {
	tx, err := s.db.Begin()
	if err != nil {
		return toMySQL(err)
	}
	tx.Several()
	tx.Long()
	tx.Unlogged, tx.LockMode = s.unlogged, s.lockMode
	s.charge(tx)
	s.txn = tx
	s.level, s.next, s.noWrites = cmp.Or(s.next, s.isolation), "", s.readOnly || s.nextReadOnly
	s.nextReadOnly = false
	if s.conn != nil {
		s.conn.SetInTransaction()
	}
	return nil
}

// endTxn finishes the open transaction, if there is one.
func (s *Session) endTxn(commit bool) error {
	tx := s.txn
	if tx == nil {
		return nil
	}
	s.txn, s.savepoints = nil, nil
	if s.conn != nil {
		s.conn.ClearInTransaction()
	}
	defer tx.Close()
	if !commit {
		tx.Rollback()
		return s.cleanTemporaries()
	}
	if err := tx.Commit(); err != nil {
		return toMySQL(err)
	}
	if err := s.useGTIDNext(); err != nil {
		return toMySQL(err)
	}
	return s.cleanTemporaries()
}

// cleanTemporaries removes the rows of dropped temporary tables unless a
// transaction can still depend on them.
func (s *Session) cleanTemporaries() error {
	if s.txn != nil || s.inner != nil {
		return nil
	}
	return toMySQL(s.temps.Clean())
}

func (s *Session) useSchema(name string) {
	s.schema = name
	s.shownSchema.Store(&name)
}

// UseDB implements server.Handler.
func (s *Session) UseDB(name string) error {
	c, err := s.catalog()
	if err != nil {
		return err
	}
	if err := s.accessIn(c).needAny(name); err != nil {
		return err
	}
	if c.Schemas[name] == nil && !strings.EqualFold(name, "information_schema") && name != "mysql" {
		return mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, name)
	}
	s.useSchema(name)
	return nil
}

// HandleQuery implements server.Handler.
func (s *Session) HandleQuery(query string) (*mysql.Result, error) {
	defer s.working(query)()
	begin := s.observe()
	schema := s.schema
	st, err := s.parse(query)
	if err == nil && st.params > 0 {
		st, err = nil, mysql.NewError(mysql.ER_PARSE_ERROR, "You have an error in your SQL syntax; unexpected '?'")
	}
	if err != nil {
		s.observed(begin, s.global.shapes.find(schema, query, s.modes.parser), nil, query, nil, err)
		return nil, err
	}
	s.direct = s.deliverable(st, false)
	res, err := s.execute(st, nil, false)
	s.observed(begin, s.global.shapes.find(schema, query, s.modes.parser), st.node, query, res, err)
	return res, err
}

// HandleMultiQuery implements server.MultiResultHandler.
func (s *Session) HandleMultiQuery(query string, more func(*mysql.Result) error) (res *mysql.Result, err error) {
	defer s.working(query)()
	s.more = more
	defer func() { s.more = nil }()
	list := []string{query}
	if s.conn.HasCapability(mysql.CLIENT_MULTI_STATEMENTS) {
		list = s.split(query)
	}
	for i, q := range list {
		if res, err = s.HandleQuery(q); err != nil {
			return nil, err
		}
		if i < len(list)-1 {
			if err := more(res); err != nil {
				return nil, err
			}
		}
	}
	return res, nil
}

// split divides a query into its statements.
func (s *Session) split(query string) (list []string) {
	for strings.Contains(query, ";") {
		_, end, err := s.parseCustom(query)
		if err != nil { // the statement fails, wherever it ends
			break
		}
		l := &lexer{text: query, at: end, mode: s.modes.parser}
		t := l.next()
		for t.kind != 0 && (t.kind != 'c' || t.text != ";") {
			t = l.next()
		}
		if t.kind == 0 || (&lexer{text: query, at: l.at, mode: s.modes.parser}).next().kind == 0 {
			break
		}
		list = append(list, query[:t.at])
		query = query[l.at:]
	}
	return append(list, query)
}

// HandleStmtPrepare implements server.Handler.
func (s *Session) HandleStmtPrepare(query string) (int, int, any, error) {
	// The protocol library reuses the packet buffer, and the parsed statement
	// refers to its text.
	st, err := s.parse(s.markers(strings.Clone(query)))
	if err != nil {
		return 0, 0, nil, err
	}
	s.count(countPrepare)
	h := &stmt.PreparedStmt{Params: st.params}
	var fields []*mysql.Field
	if isDML(st.node) {
		p, err := s.describe(st)
		if err != nil {
			return 0, 0, nil, err
		}
		if !st.keeps() {
			fields = resultFields(p)
		}
	}
	for _, f := range fields {
		h.RawColumnFields = append(h.RawColumnFields, f.Data)
	}
	h.RawParamFields = placeholders(st)
	s.prepared[h] = st
	return st.params, len(fields), h, nil
}

// What MySQL reports about a parameter: one of LIMIT, and one of which it does not know the
// type. Some clients send numbers as the type that they find here, or else as DOUBLE, which
// LIMIT does not take.
var (
	limitParam   = (&mysql.Field{Name: []byte("?"), Charset: 63, ColumnLength: 21, Type: mysql.MYSQL_TYPE_LONGLONG, Flag: mysql.BINARY_FLAG | mysql.UNSIGNED_FLAG}).Dump()
	unknownParam = (&mysql.Field{Name: []byte("?"), Charset: 255, ColumnLength: 4 * 16383, Type: mysql.MYSQL_TYPE_VAR_STRING, Decimal: 31}).Dump()
)

// placeholders describes the parameters of st.
func placeholders(st *statement) [][]byte {
	if st.params == 0 {
		return nil
	}
	fields := slices.Repeat([][]byte{unknownParam}, st.params)
	c := &collector{}
	st.node.Accept(c)
	for _, p := range c.limits {
		if p.Order < len(fields) {
			fields[p.Order] = limitParam
		}
	}
	return fields
}

// describe plans a statement whose parameters are not known yet.
func (s *Session) describe(st *statement) (p plan, err error) {
	c := &store.Catalog{}
	if st.tables {
		if s.txn == nil {
			c, err = s.catalog()
		} else if c, err = s.txn.Catalog(); err == nil {
			c = s.temps.View(c)
		}
		if err != nil {
			return nil, toMySQL(err)
		}
	}
	return s.planFor(st, c, nil)
}

// HandleStmtExecute implements server.Handler.
func (s *Session) HandleStmtExecute(context any, _ string, params []any) (*mysql.Result, error) {
	st := s.prepared[context.(*stmt.PreparedStmt)]
	defer s.working(st.node.Text())()
	begin := s.observe()
	args := make([]store.Value, len(params))
	for i, p := range params {
		v, err := fromArg(p)
		if err != nil {
			return nil, err
		}
		if v.K == store.String {
			v = v.Collated(s.text)
		}
		args[i] = v
	}
	s.count(countExecute)
	s.direct = s.deliverable(st, true)
	res, err := s.execute(st, args, true)
	if st.shape == nil || st.shape.gone.Load() {
		st.shape = s.global.shapes.find(st.schema, st.node.Text(), s.modes.parser)
	}
	s.observed(begin, st.shape, st.node, st.node.Text(), res, err)
	return res, err
}

// HandleStmtClose implements server.Handler.
func (s *Session) HandleStmtClose(context any) error {
	if h, isPrepared := context.(*stmt.PreparedStmt); isPrepared {
		delete(s.prepared, h)
	}
	return nil
}

// HandleFieldList implements server.Handler.
func (s *Session) HandleFieldList(string, string) ([]*mysql.Field, error) {
	return nil, unsupported("COM_FIELD_LIST")
}
