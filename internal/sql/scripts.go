package sql

import (
	"cmp"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/js"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file runs routines in JavaScript, see package js for the engine.
//
// There are two dialects. LANGUAGE JS is that of Percona Server and LANGUAGE JAVASCRIPT
// that of MySQL. They differ in how values are converted and in the messages of errors.
//
// A session has a context for each account with whose rights its scripts run, so that no
// account sees or changes what the scripts of another have left in globalThis. When a
// statement evaluates functions on several cores, each worker gets a context of its own,
// which is gone when the statement is done.

// Languages of routines and libraries. That of SQL is "".
const (
	perconaScript = "JS"
	mysqlScript   = "JAVASCRIPT"
)

// Errors of scripts.
const (
	erScript     = 6000 // ER_LANGUAGE_COMPONENT
	erMLE        = 6113
	erLanguage   = 6002
	erNoLanguage = 6004 // ER_LANGUAGE_COMPONENT_ALTER
)

const (
	scriptMemory = "js_lang.max_mem_size"
	scriptLog    = "js_lang.max_console_log_size"
	logScripts   = "fundb_binlog_javascript"
)

// Counters for SHOW STATUS.
var (
	scriptContexts, scriptContextsPeak atomic.Int64
	scriptBytes, scriptBytesPeak       atomic.Int64
	scriptCalls                        atomic.Int64
)

func raise(peak *atomic.Int64, n int64) {
	for old := peak.Load(); n > old && !peak.CompareAndSwap(old, n); old = peak.Load() {
	}
}

// scripts is what a session keeps for its scripts.
type scripts struct {
	mu       sync.Mutex
	contexts []*script
	last     *scriptFailure
	log      []logEntry
	logBytes int
	stack    string // of the last error, for mle_session_state

	statements map[int64]*statement // prepared by scripts
	number     int64
	integers   string // options of mle_set_session_state
	decimals   string
}

// logEntry is a line of the console.
type logEntry struct {
	time   time.Time
	level  string
	groups []js.Value
	label  bool
	text   string // as Percona Server shows it
	plain  string // as MySQL does
}

func (e *logEntry) size() int { return len(e.text) + len(e.plain) + 64 }

// scriptFailure is the last uncaught exception.
type scriptFailure struct {
	text, stack, line string
	at                [2]int
	name              string
}

// script is a context.
type script struct {
	*js.Instance
	s         *Session
	account   string
	extra     bool // for one worker of a statement
	busy      atomic.Bool
	calls     int64 // not in scriptCalls yet
	functions map[*store.Routine]*scriptFunction
	running   *store.Routine
	depth     int // of calls within calls
	toClient  bool
	fatal     error    // ends the running script, which cannot catch it
	view      *Session // has the SQL mode for results
	x         *execution
	turn      uint8  // some calls are timed
	modes     *modes // what modesOf returned for modesText
	modesText string
}

type scriptFunction struct {
	id    int
	async bool
	form  []byte
	names map[string]string // the versions of libraries
}

// scriptOptions tell how values get to a script.
type scriptOptions struct {
	mle                bool
	integers, decimals string
}

func (s *Session) scriptState() *scripts {
	if x := s.scripts.Load(); x != nil {
		return x
	}
	s.scripts.CompareAndSwap(nil, &scripts{statements: map[int64]*statement{}})
	return s.scripts.Load()
}

// closeScripts drops the contexts, or only those of workers.
func (s *Session) closeScripts(all bool) {
	x := s.scripts.Load()
	if x == nil {
		return
	}
	x.mu.Lock()
	defer x.mu.Unlock()
	x.contexts = slices.DeleteFunc(x.contexts, func(c *script) bool {
		if !all && !c.extra || !c.take() {
			return false
		}
		c.drop()
		return true
	})
}

// take makes the caller the only user of the context. That of one that is gone stays so.
func (c *script) take() bool { return c.busy.CompareAndSwap(false, true) }

func (c *script) drop() {
	if c.Instance != nil {
		c.flush()
		c.Close()
		scriptContexts.Add(-1)
		c.Instance = nil
	}
}

// room is asked for the memory of a context.
func (s *Session) room(n int64) bool {
	most := s.global.Memory
	if n > 0 && most > 0 && (s.global.full.Load() || scriptBytes.Load()+n > most/2) {
		return false
	}
	raise(&scriptBytesPeak, scriptBytes.Add(n))
	s.need.scripts.Add(n)
	return true
}

// context returns a context for scripts with the rights of account, which is its caller's
// until it is given back. last is the one that the caller had before, if any: workers go on
// with theirs and do not have to look for one.
func (s *Session) context(account string, last *script) (*script, error) {
	if last != nil && last.account == account && last.take() {
		if !last.Broken() {
			return last, nil
		}
		last.busy.Store(false)
	}
	x := s.scriptState()
	x.mu.Lock()
	defer x.mu.Unlock()
	first := true
	for i, c := range x.contexts {
		if c.account != account {
			continue
		}
		if first = false; !c.take() {
			continue
		}
		if c.Broken() {
			c.drop()
			x.contexts = slices.Delete(x.contexts, i, i+1)
			first = !c.extra
			break
		}
		return c, nil
	}
	limit, err := s.number(scriptMemory)
	if err != nil {
		return nil, err
	}
	c := &script{s: s, account: account, extra: !first}
	c.busy.Store(true)
	c.Instance, err = js.New(int64(limit), c, s.room)
	if errors.Is(err, js.ErrBroken) {
		memoryFailures.Add(1)
		return nil, s.global.noMemory()
	}
	if err != nil {
		return nil, err
	}
	raise(&scriptContextsPeak, scriptContexts.Add(1))
	x.contexts = append(x.contexts, c)
	return c, nil
}

func (c *script) release() {
	if !c.extra {
		c.flush()
	}
	c.busy.Store(false)
}

// flush adds the calls to those that SHOW STATUS has.
func (c *script) flush() {
	scriptCalls.Add(c.calls)
	c.calls = 0
}

// Interrupted implements js.Host.
func (c *script) Interrupted() bool { return c.fatal != nil || c.s.interrupted() != nil }

// scriptName is what stack traces call a routine.
func scriptName(r *store.Routine) string { return "SQL " + r.Kind + " " + r.Schema + "." + r.Name }

// wrapping is a script whose value is the function that runs a routine. The body begins
// after prefix, on the first line.
type wrapping struct {
	prefix, suffix string
	async          bool
	outs           int
}

func isMLE(r *store.Routine) bool { return r.Language == mysqlScript }

// sourceOf wraps the body of a routine. The parameters are those of a function, and with
// OUT parameters its value is an array of what the body returns and of their values.
func sourceOf(r *store.Routine, params []spParam) wrapping {
	var names, outs []string
	for _, p := range params {
		names = append(names, p.name)
		if p.mode != "IN" {
			outs = append(outs, p.name)
		}
	}
	args, out := strings.Join(names, ","), strings.Join(outs, ",")
	w := wrapping{outs: len(outs), async: len(r.Libraries) > 0 || isMLE(r) && strings.Contains(r.Body, "await")}
	w.prefix = `"use strict";`
	switch {
	case w.async:
		w.prefix += "async(" + args + ")=>{"
		for _, l := range r.Libraries {
			w.prefix += "const " + cmp.Or(l.Alias, l.Name) + "=await import(" + strconv.Quote(modulePath(l.Schema, l.Name)) + ");"
		}
		w.prefix += "return [await(async()=>{"
		w.suffix = "\n})()"
		if out != "" {
			w.suffix += "," + out
		}
		if w.suffix += "]}"; out == "" {
			w.prefix = strings.TrimSuffix(w.prefix, "[await(async()=>{") + "await(async()=>{"
			w.suffix = "\n})()}"
		}
	case isMLE(r): // a declaration in the body hides a parameter
		w.prefix += "(" + args + ")=>"
		if w.suffix = "\n})()"; out != "" {
			w.prefix += "["
			w.suffix += "," + out + "]"
		}
		w.prefix += "(()=>{"
	case out != "": // it is an error there
		w.prefix += "(()=>{let __out;const " + wrapperName + "=(" + args + ")=>{try{"
		w.suffix = "\n}finally{__out=[undefined," + out + "]}};return(" + args + ")=>{const __result=" + wrapperName + "(" + args + ");__out[0]=__result;return __out}})()"
	default:
		w.prefix += "(" + args + ")=>{"
		w.suffix = "\n}"
	}
	return w
}

const wrapperName = "__routine"

// checkRoutine compiles a routine in a context that is only for that.
func (s *Session) checkRoutine(r *store.Routine, params []spParam) error {
	return s.checkScript(r.Language, func(i *js.Instance) error {
		w := sourceOf(r, params)
		if err := i.Check(scriptName(r), w.prefix+r.Body+w.suffix, false); err != nil {
			return err
		}
		// The body has to be one: it must not end the function that is around it, to go
		// on with something else.
		var names []string
		if !isMLE(r) && !w.async {
			for _, p := range params {
				names = append(names, p.name)
			}
		}
		head := `"use strict";[(`
		if w.async {
			head = `"use strict";[async(`
		}
		head += strings.Join(names, ",") + ")=>{"
		if err := i.Check(scriptName(r), head+r.Body+"\n}]", false); err != nil {
			return err
		}
		return i.Check(scriptName(r), head+"{"+r.Body+"\n}}]", false)
	})
}

func (s *Session) checkScript(language string, check func(*js.Instance) error) error {
	c := &script{s: s}
	limit, err := s.number(scriptMemory)
	if err != nil {
		return err
	}
	i, err := js.New(int64(limit), c, s.room)
	if errors.Is(err, js.ErrBroken) {
		return s.global.noMemory()
	}
	if err != nil {
		return err
	}
	defer i.Close()
	err = check(i)
	var thrown *js.Error
	switch {
	case errors.Is(err, js.ErrInterrupted):
		return s.interrupted()
	case errors.As(err, &thrown):
		return scriptError(language, thrown.Text)
	}
	return err
}

func scriptError(language, text string) error {
	if language == mysqlScript {
		return mysql.NewError(erMLE, "JavaScript> "+text)
	}
	return mysql.NewError(erScript, text)
}

// function returns the compiled routine.
func (c *script) function(r *store.Routine, p *spProgram) (*scriptFunction, error) {
	if f := c.functions[r]; f != nil {
		return f, nil
	}
	if len(c.functions) > 256 {
		for _, f := range c.functions {
			if err := c.Forget(f.id); err != nil {
				return nil, err
			}
		}
		c.functions = nil
	}
	w := sourceOf(r, p.params)
	f := &scriptFunction{async: w.async}
	if p.returns != nil {
		f.form = []byte{formOf(p.returns, isMLE(r))}
	} else {
		f.form = []byte{js.Plain}
		for i, a := range p.params {
			if a.mode != "IN" {
				f.form = append(f.form, formOf(p.vars[i], isMLE(r)))
			}
		}
	}
	var err error
	if f.id, err = c.Function(scriptName(r), w.prefix+r.Body+w.suffix); err != nil {
		return nil, err
	}
	if c.functions == nil {
		c.functions = map[*store.Routine]*scriptFunction{}
	}
	c.functions[r] = f
	return f, nil
}

func keepsBytes(c *store.Column) bool {
	return c.Type.IsText() && c.Binary || c.Type == store.VectorType || c.Type == store.BitType
}

// formOf is how a result for a column is wanted.
func formOf(c *store.Column, mle bool) byte {
	switch {
	case c.Type == store.JSONType && mle:
		return js.ForJSON
	case c.Type == store.JSONType:
		return js.AsJSON
	case mle:
		return js.Converted
	case keepsBytes(c):
		return js.Binary
	}
	return js.Plain
}

// invoke runs a routine and returns its results: what it returns, and the values of its
// OUT parameters.
func (c *script) invoke(r *store.Routine, p *spProgram, args []store.Value) ([]js.Value, error) {
	c.calls++
	before, client := c.running, c.toClient
	c.running = r
	defer func() { c.running, c.toClient = before, client }()
	f, err := c.function(r, p)
	if err != nil {
		return nil, c.failed(r, err)
	}
	o := c.s.scriptOptions(isMLE(r))
	list := make([]js.Value, len(args))
	for i, v := range args {
		if list[i], err = c.s.toScript(v, p.vars[i], o); err != nil {
			return nil, err
		}
	}
	v, err := c.Invoke(f.id, list, f.form, f.async)
	if err != nil {
		return nil, c.failed(r, err)
	}
	if len(f.form) == 1 {
		return []js.Value{v}, nil
	}
	return v.L, nil
}

func (s *Session) scriptOptions(mle bool) scriptOptions {
	o := scriptOptions{mle: mle}
	if mle {
		if x := s.scriptState(); x.integers != "" || x.decimals != "" {
			o.integers, o.decimals = x.integers, x.decimals
		}
	}
	return o
}

// frame is a line of a stack trace.
var stackFrame = regexp.MustCompile(`^\s*at (?:(.*?) \()?((?:SQL (?:FUNCTION|PROCEDURE) |/).*?):(\d+):(\d+)\)?$`)

// failed turns what ended a script into an error of SQL.
func (c *script) failed(r *store.Routine, err error) error {
	if c.fatal != nil {
		err := c.fatal
		if c.running = nil; c.idle() {
			c.fatal = nil
		}
		return err
	}
	if errors.Is(err, js.ErrInterrupted) {
		if why := c.s.interrupted(); why != nil {
			return why
		}
		return mysql.NewDefaultError(mysql.ER_QUERY_INTERRUPTED)
	}
	if errors.Is(err, js.ErrBroken) {
		err = &js.Error{Text: "Memory limit exceeded."}
	}
	var thrown *js.Error
	if !errors.As(err, &thrown) {
		return err
	}
	c.remember(r, thrown)
	if thrown.Code != 0 {
		return &mysql.MyError{Code: thrown.Code, State: cmp.Or(thrown.State, "HY000"), Message: thrown.Message}
	}
	return scriptError(r.Language, thrown.Text)
}

// idle reports whether no script is running in the context any more. It is asked when one ends.
func (c *script) idle() bool { return c.depth == 0 }

// remember keeps the exception for JS_GET_LAST_ERROR and mle_session_state.
func (c *script) remember(r *store.Routine, e *js.Error) {
	f := &scriptFailure{text: e.Text}
	lines := strings.Split(r.Body, "\n")
	w := sourceOf(r, c.paramsOf(r))
	var stack []string
	for _, l := range strings.Split(e.Stack, "\n") {
		m := stackFrame.FindStringSubmatch(l)
		if m == nil {
			continue
		}
		line, _ := strconv.Atoi(m[3])
		column, _ := strconv.Atoi(m[4])
		if own := m[2] == scriptName(r); own {
			if line > len(lines) { // the function around the body
				continue
			}
			if line == 1 {
				if column -= len([]rune(w.prefix)); column < 1 {
					continue
				}
			}
		}
		if f.name == "" {
			f.name, f.at = m[2], [2]int{line, column - 1}
			if m[2] == scriptName(r) {
				f.line = strings.TrimSuffix(lines[line-1], "\r")
			}
		}
		place := fmt.Sprintf("%s:%d:%d", m[2], line, column)
		if m[1] != "" && m[1] != "<anonymous>" && m[1] != wrapperName {
			place = m[1] + " (" + place + ")"
		}
		if len(stack) < 10 {
			stack = append(stack, "    at "+place)
		}
	}
	if e.Stack != "" {
		f.stack = strings.Join(append([]string{e.Text}, stack...), "\n")
	}
	x := c.s.scripts.Load()
	x.mu.Lock()
	x.last = f
	x.stack = cmp.Or(f.stack, f.text)
	if isMLE(r) {
		c.addLog(x, logEntry{time: time.Now(), level: "Error", plain: x.stack})
	}
	x.mu.Unlock()
}

func (c *script) paramsOf(r *store.Routine) []spParam {
	if p := c.s.programs[r]; p != nil {
		return p.params
	}
	return nil
}

// info is what JS_GET_LAST_ERROR_INFO returns.
func (f *scriptFailure) info() string {
	text := "Error: " + f.text + "\n"
	if f.name != "" {
		text += fmt.Sprintf("At: %s:%d:%d\n", f.name, f.at[0], f.at[1])
		if f.line != "" {
			mark := []rune(f.line)[:min(f.at[1], len([]rune(f.line)))]
			for i, r := range mark {
				if r != '\t' {
					mark[i] = ' '
				}
			}
			text += "Line: " + f.line + "\n" + strings.Repeat(" ", len("Line: ")) + string(mark) + "^\n"
		}
	}
	if f.stack != "" {
		text += "Stack:\n" + f.stack
	}
	return strings.TrimSuffix(text, "\n")
}

// scriptFunctionCall evaluates a stored function in JavaScript. It can run on several cores
// if the function is deterministic: then it may as well be another context that does it.
func (e *env) scriptCall(def *store.Routine, p *spProgram, args []store.Value) (store.Value, error) {
	x := e.execution
	s := x.session
	for i, v := range args {
		if v.IsNull() {
			continue
		}
		var err error
		if args[i], err = assignIn(x, p.vars[i], v, 1, !s.modes.strict); err != nil {
			return store.Value{}, err
		}
	}
	c, err := s.context(cmp.Or(definerOf(def), s.acting.name.String()), e.script)
	if err != nil {
		return store.Value{}, err
	}
	e.script = c
	defer c.release()
	c.depth++
	defer func() { c.depth-- }()
	c.turn++
	timed := c.turn%16 == 1
	var begin time.Time
	if timed {
		begin = time.Now()
	}
	out, err := c.invoke(def, p, args)
	if err != nil {
		return store.Value{}, err
	}
	if timed {
		took(scriptTime(def), time.Since(begin))
	}
	return c.result(x, def, p.returns, out[0], func() string { return callText(def, args) })
}

// scriptOf returns the function in JavaScript that x calls, or nil.
func (s *scope) scriptOf(x *ast.FuncCallExpr) *store.Routine {
	if x.Schema.O == "" && isFunction(x.FnName.L) || s.catalog == nil {
		return nil
	}
	if r := s.catalog.Routine(cmp.Or(x.Schema.O, s.schema), store.Function, x.FnName.O); r != nil && r.Language != "" {
		return r
	}
	return nil
}

// scriptTimes has how long calls of each function take on average, in microseconds. What a
// script costs is only known when it has run.
var scriptTimes sync.Map // from schema and name to *atomic.Uint64 with a float64

const shortCall = 1.0 // microseconds, for a function that has not run

func scriptTime(r *store.Routine) *atomic.Uint64 {
	t, ok := scriptTimes.Load(r.Schema + "." + r.Name)
	if !ok {
		t, _ = scriptTimes.LoadOrStore(r.Schema+"."+r.Name, &atomic.Uint64{})
	}
	return t.(*atomic.Uint64)
}

// took takes a call into account.
func took(t *atomic.Uint64, d time.Duration) {
	now, old := float64(d.Nanoseconds())/1000, math.Float64frombits(t.Load())
	if old > 0 {
		now = old + (now-old)/16
	}
	t.Store(math.Float64bits(now))
}

// scriptCost is what the functions in JavaScript add to the cost of a block whose joins
// have so many rows.
func (b *block) scriptCost(e *estimator, rows float64) (cost float64) {
	if first := b.sources[b.order[0]]; first.table != nil && first.path != nil {
		read, _ := e.reads(b.order[0], first.path)
		rows = max(rows, read)
	}
	for _, r := range b.scripts {
		each := math.Float64frombits(scriptTime(r).Load())
		if each == 0 {
			each = shortCall
		}
		cost += rows * each
	}
	return cost
}

func callText(r *store.Routine, args []store.Value) string {
	var list []string
	for _, a := range args {
		switch {
		case a.IsNull():
			list = append(list, "NULL")
		case a.IsInteger() || a.K == store.Decimal || a.K == store.Float:
			list = append(list, a.String())
		default:
			list = append(list, "'"+a.String()+"'")
		}
	}
	return r.Name + "(" + strings.Join(list, ", ") + ")"
}

// result converts a value for a column, in the SQL mode that the routine was created with.
func (c *script) result(x *execution, r *store.Routine, col *store.Column, v js.Value, call func() string) (store.Value, error) {
	if v.IsNull() {
		return store.Value{}, nil
	}
	if v.Kind == js.Int && col.Type.IsInteger() && col.Type != store.YearType && (v.I >= 0 || !col.Unsigned) && uint64(max(v.I, -v.I)) <= maxInteger(col) {
		if col.Unsigned {
			return store.UintValue(uint64(v.I)), nil
		}
		return store.IntValue(v.I), nil
	}
	if c.modes == nil || c.modesText != r.Mode {
		m, err := x.session.modesOf(r.Mode)
		if err != nil {
			return store.Value{}, err
		}
		c.modes, c.modesText = m, r.Mode
	}
	m := c.modes
	if c.view == nil {
		c.view = &Session{global: c.s.global, compat: c.s.compat, settings: c.s.settings, text: c.s.text, collation: c.s.collation, conn: c.s.conn}
		c.x = c.view.execution(nil, nil)
	}
	c.view.modes, c.view.zone, c.view.diag, c.x.now = m, c.s.zone, nil, x.now
	var val store.Value
	var err error
	if isMLE(r) {
		val, err = fromMLE(col, v, call)
	} else {
		val, err = fromScript(col, v)
	}
	if err == nil {
		val, err = assignIn(c.x, col, val, 1, !m.strict)
	}
	named := func(text string) string {
		if r.Kind != store.Function {
			return text
		}
		return strings.Replace(text, "column '"+col.Name+"'", "column '"+call()+"'", 1)
	}
	for _, d := range c.view.diag {
		x.warn(d.level, d.code, named(d.message))
	}
	var e *mysql.MyError
	if errors.As(err, &e) {
		err = &mysql.MyError{Code: e.Code, State: e.State, Message: named(e.Message)}
	}
	return val, err
}

// modesOf is safe for workers.
func (s *Session) modesOf(text string) (*modes, error) {
	s.scriptsMu.Lock()
	defer s.scriptsMu.Unlock()
	if m := s.scriptModes[text]; m != nil {
		return m, nil
	}
	m, err := parseModes(text, s.maria())
	if err == nil {
		if s.scriptModes == nil {
			s.scriptModes = map[string]*modes{}
		}
		s.scriptModes[text] = m
	}
	return m, err
}

const maxSafe = 1<<53 - 1

// toScript converts the value of a parameter, or one that a script has asked for. col is its
// type, nil if only the value is known.
func (s *Session) toScript(v store.Value, col *store.Column, o scriptOptions) (js.Value, error) {
	if v.IsNull() {
		return js.Value{Kind: js.Null}, nil
	}
	t := store.ColumnType("")
	if col != nil {
		t = col.Type
	}
	switch {
	case t == store.JSONType:
		return js.Value{Kind: js.JSON, S: v.String()}, nil
	case t == store.BitType:
		n := v.N
		if v.IsText() {
			n = v.Number()
		}
		if col.Length > 53 {
			return js.Value{Kind: js.BigUint, I: int64(n)}, nil
		}
		return js.Number(int64(n)), nil
	case t == store.VectorType:
		if o.mle {
			return js.Value{Kind: js.Vector, S: v.S}, nil
		}
		return js.Value{Kind: js.Bytes, S: v.S}, nil
	case t == store.TimestampType:
		v = s.local(v)
	case t == store.SetType && o.mle:
		set := js.Value{Kind: js.Strings}
		if v.String() != "" {
			for _, e := range strings.Split(v.String(), ",") {
				set.L = append(set.L, js.Text(e))
			}
		}
		return set, nil
	}
	switch v.K {
	case store.Int, store.Uint:
		big := v.K == store.Uint && v.N > maxSafe || v.K == store.Int && (v.Int() > maxSafe || v.Int() < -maxSafe)
		switch how := cmp.Or(o.integers, map[bool]string{true: "UNSAFE_STRING", false: "UNSAFE_BIGINT"}[o.mle]); {
		case how == "STRING" && (t == store.BigInt || big), how == "UNSAFE_STRING" && big:
			return js.Text(v.String()), nil
		case !big && !(how == "BIGINT" && t == store.BigInt):
			return js.Number(v.Int()), nil
		case v.K == store.Uint:
			return js.Value{Kind: js.BigUint, I: int64(v.N)}, nil
		}
		return js.Value{Kind: js.BigInt, I: v.Int()}, nil
	case store.Float:
		if t == store.FloatType {
			return js.Value{Kind: js.Float, F: float64(float32(v.Float()))}, nil
		}
		return js.Value{Kind: js.Float, F: v.Float()}, nil
	case store.Decimal:
		if o.decimals == "NUMBER" {
			return js.Value{Kind: js.Float, F: v.Float()}, nil
		}
	case store.Bytes:
		if o.mle {
			return js.Value{Kind: js.Bytes8, S: v.S}, nil
		}
		return js.Value{Kind: js.Bytes, S: v.S}, nil
	case store.Date, store.Datetime:
		if o.mle {
			if !v.IsRealDate() {
				return js.Value{Kind: js.Date, F: math.NaN()}, nil
			}
			return js.Value{Kind: js.Date, F: float64(v.Time().UnixMilli())}, nil
		}
	}
	return js.Text(v.String()), nil
}

// numberText is a number as JavaScript writes it.
func numberText(f float64) string {
	switch {
	case math.IsNaN(f):
		return "NaN"
	case math.IsInf(f, 1):
		return "Infinity"
	case math.IsInf(f, -1):
		return "-Infinity"
	case f == 0:
		return "0"
	}
	if a := math.Abs(f); a >= 1e21 || a < 1e-6 {
		text := strconv.FormatFloat(f, 'e', -1, 64)
		digits, exponent, _ := strings.Cut(text, "e")
		return digits + "e" + exponent[:1] + strings.TrimLeft(exponent[1:], "0")
	}
	return strconv.FormatFloat(f, 'f', -1, 64)
}

// scriptText is a simple value as a string.
func scriptText(v js.Value) string {
	switch v.Kind {
	case js.True:
		return "true"
	case js.False:
		return "false"
	case js.Int:
		return strconv.FormatInt(v.I, 10)
	case js.Float:
		return numberText(v.F)
	}
	return v.S
}

func digitsValue(s string) store.Value {
	if n, err := strconv.ParseInt(s, 10, 64); err == nil {
		return store.IntValue(n)
	}
	if n, err := strconv.ParseUint(s, 10, 64); err == nil {
		return store.UintValue(n)
	}
	return store.StringValue(s)
}

// awayFromZero rounds a number for an integer column.
func awayFromZero(c *store.Column, f float64) (store.Value, error) {
	if f = math.Round(f); f >= 1<<64 || f < -1<<63 {
		return store.FloatValue(f), nil // out of range
	}
	if f >= 1<<63 {
		return store.UintValue(uint64(f)), nil
	}
	return store.IntValue(int64(f)), nil
}

// fromScript converts a value as Percona Server does.
func fromScript(col *store.Column, v js.Value) (store.Value, error) {
	t := col.Type
	switch v.Kind {
	case js.JSON, js.String, js.Other:
		return store.StringValue(v.S), nil
	case js.Bytes:
		return store.BytesValue(v.S), nil
	case js.True, js.False:
		if t != store.YearType && (t.IsInteger() || t.IsFloat() || t == store.DecimalType || t == store.BitType) {
			return store.IntValue(v.Int64()), nil
		}
	case js.Int, js.Float:
		f := v.F
		if v.Kind == js.Int {
			f = float64(v.I)
		}
		switch {
		case math.IsInf(f, 0) && t.IsInteger():
			return store.Value{}, incorrect("integer", col, store.StringValue(scriptText(v)), 1)
		case t.IsInteger() && math.Abs(f) > 1<<53:
			return digitsValue(strconv.FormatFloat(f, 'f', -1, 64)), nil
		case t == store.DecimalType && !math.IsNaN(f) && !math.IsInf(f, 0):
			return store.StringValue(scriptText(v)), nil
		case t.IsFloat():
			if math.IsNaN(f) || math.IsInf(f, 0) {
				return store.Value{}, outOfRange(col, 1)
			}
			return store.FloatValue(f), nil
		case math.IsNaN(f) || math.IsInf(f, 0) || t.IsText() || t == store.EnumType || t == store.JSONType:
		case t.IsInteger() || t == store.BitType || t == store.YearType:
			return awayFromZero(col, f)
		case v.Kind == js.Int:
			return store.IntValue(v.I), nil
		default:
			return store.FloatValue(f), nil
		}
	case js.Big:
		if !t.IsText() && t != store.DecimalType {
			return digitsValue(v.S), nil
		}
	}
	return store.StringValue(scriptText(v)), nil
}

// fromMLE converts a value as MySQL does.
func fromMLE(col *store.Column, v js.Value, call func() string) (store.Value, error) {
	t := col.Type
	kind, text := "", ""
	if v.Kind == js.List && len(v.L) > 1 {
		kind = v.L[0].S
		text = scriptText(v.L[len(v.L)-1])
	} else {
		text = scriptText(v)
	}
	wrong := func() (store.Value, error) {
		return store.Value{}, mysql.NewError(erScript, "MLE-Type> Cannot convert value '"+printable(text)+"' to "+strings.ToUpper(columnTypeName(col))+" from MLE in '"+call()+"'")
	}
	switch {
	case t == store.JSONType:
		if kind != "json" {
			return wrong()
		}
		if !json.Valid([]byte(v.L[1].S)) {
			return wrong()
		}
		return store.StringValue(v.L[1].S), nil
	case t == store.VectorType || t.IsText() && col.Binary:
		if kind != "bytes" && kind != "vector" || t == store.VectorType && kind != "vector" {
			return wrong()
		}
		return store.BytesValue(v.L[1].S), nil
	case t == store.SetType || t == store.EnumType:
		if v.Kind != js.String && !(kind == "set" && t == store.SetType) {
			return wrong()
		}
		return store.StringValue(text), nil
	case t.IsText():
		return store.StringValue(text), nil
	case t == store.DateType, t == store.DatetimeType, t == store.TimestampType, t == store.YearType && kind == "date":
		if kind != "date" {
			if v.Kind == js.String {
				if d, rest, ok := store.ParseLooseDatetime(text, 6, false); ok && strings.TrimSpace(rest) == "" {
					return d, nil
				}
			}
			return wrong()
		}
		ms := v.L[1]
		f := ms.F
		if ms.Kind == js.Int {
			f = float64(ms.I)
		}
		if math.IsNaN(f) {
			return wrong()
		}
		at := time.UnixMilli(int64(f)).UTC()
		if t == store.YearType {
			return store.IntValue(int64(at.Year())), nil
		}
		return store.DatetimeValue(at, 3), nil
	case t == store.YearType:
		if m := fourDigits.FindString(text); m != "" {
			n, _ := strconv.Atoi(m)
			return store.IntValue(int64(n)), nil
		}
		return wrong()
	case t == store.TimeType:
		return store.StringValue(text), nil
	}
	if kind != "" {
		return wrong()
	}
	switch v.Kind {
	case js.True, js.False:
		return store.IntValue(v.Int64()), nil
	case js.Big:
		return digitsValue(v.S), nil
	case js.String:
		f, err := strconv.ParseFloat(strings.TrimSpace(v.S), 64)
		if err != nil && f == 0 || t == store.DecimalType {
			if _, ok := store.ParseDecimal(strings.TrimSpace(v.S)); !ok {
				return wrong()
			}
			return store.StringValue(v.S), nil
		}
		if n := digitsValue(strings.TrimSpace(v.S)); n.IsInteger() {
			return n, nil
		}
		v = js.Value{Kind: js.Float, F: f}
	}
	f := v.F
	if v.Kind == js.Int {
		return store.IntValue(v.I), nil
	}
	switch {
	case math.IsNaN(f):
		return wrong()
	case math.IsInf(f, 0):
		return store.Value{}, outOfRange(col, 1)
	case t == store.DecimalType:
		return store.StringValue(numberText(f)), nil
	case t.IsFloat():
		return store.FloatValue(f), nil
	}
	return awayFromZero(col, math.Floor(f+0.5)) // Math.round
}

var fourDigits = regexp.MustCompile(`\b\d{4}\b`)

// callScript runs a stored procedure in JavaScript, whose parameters are in f.
func (s *Session) callScript(def *store.Routine, f *spFrame) error {
	c, err := s.context(s.acting.name.String(), nil)
	if err != nil {
		return err
	}
	defer c.release()
	c.depth++
	defer func() { c.depth-- }()
	out, err := c.invoke(def, f.spProgram, f.vals)
	if err != nil {
		return err
	}
	if !isMLE(def) && !out[0].IsNull() {
		return scriptError(def.Language, "Returning value from PROCEDURE is not allowed")
	}
	next := 1
	vals := slices.Clone(f.vals)
	x := s.execution(nil, nil)
	for i, p := range f.params {
		if p.mode == "IN" {
			continue
		}
		if vals[i], err = c.result(x, def, f.vars[i], out[next], func() string { return callText(def, f.vals) }); err != nil {
			return err
		}
		next++
	}
	f.vals = vals
	return nil
}

// Operations that prelude.js asks for.
const (
	opLoad = iota
	opLog
	opExecute
	opPrepare
	opRun
	opForget
	opGet
	opSet
	opAllowed
	opResolve
)

// Call implements js.Host.
func (c *script) Call(op int, args []js.Value) (js.Value, error) {
	arg := func(i int) js.Value {
		if i < len(args) {
			return args[i]
		}
		return js.Value{}
	}
	if op >= opExecute && op <= opAllowed && (c.running == nil || c.running.Kind != store.Procedure) {
		if op == opAllowed {
			return js.Value{}, errors.New("ReferenceError: " + arg(0).S + " is only available in stored procedures")
		}
		return js.Value{}, errors.New("SQL can only be used in stored procedures")
	}
	switch op {
	case opAllowed:
		return js.Value{}, nil
	case opLog:
		x := c.s.scripts.Load()
		x.mu.Lock()
		defer x.mu.Unlock()
		c.addLog(x, logEntry{time: time.Now(), level: arg(0).S, groups: arg(1).L, label: arg(2).Kind == js.True, text: arg(3).S, plain: arg(4).S})
		return js.Value{}, nil
	case opResolve:
		return c.resolve(arg(0).S)
	case opLoad:
		return c.load(arg(0).S)
	}
	// Scripts that the statement calls may use the context meanwhile.
	c.busy.Store(false)
	v, err := c.sql(op, arg)
	c.busy.Store(true)
	if err == nil {
		return js.ListOf(js.Number(0), v), nil
	}
	var my *mysql.MyError
	if !errors.As(err, &my) || c.s.interrupted() != nil {
		c.fatal = err
		return js.Value{}, nil
	}
	return js.ListOf(js.Number(int64(my.Code)), js.Number(int64(my.Code)), js.Text(my.State), js.Text(my.Message)), nil
}

func (c *script) addLog(x *scripts, e logEntry) {
	most, _ := c.s.number(scriptLog)
	x.log = append(x.log, e)
	x.logBytes += e.size()
	drop := 0
	for x.logBytes > int(most) && drop < len(x.log)-1 {
		x.logBytes -= x.log[drop].size()
		drop++
	}
	x.log = x.log[drop:]
}

// sql does what session and the like ask for.
func (c *script) sql(op int, arg func(int) js.Value) (js.Value, error) {
	s := c.s
	x := s.scripts.Load()
	options := func(i int) (bool, scriptOptions) {
		o := s.scriptOptions(isMLE(c.running))
		o.integers, o.decimals = cmp.Or(arg(i+1).S, o.integers), cmp.Or(arg(i+2).S, o.decimals)
		if o.integers == "" && !o.mle {
			o.integers = "UNSAFE_BIGINT"
		}
		return arg(i).Kind == js.True, o
	}
	switch op {
	case opExecute:
		st, err := s.parseWithin(nil, arg(0).S)
		if err != nil {
			return js.Value{}, err
		}
		if st.params > 0 {
			return js.Value{}, syntaxError("?")
		}
		toClient, o := options(1)
		return c.execute(st, nil, toClient, o)
	case opPrepare:
		st, err := s.parseWithin(nil, arg(0).S)
		if err != nil {
			return js.Value{}, err
		}
		if len(x.statements) >= maxScriptStatements {
			return js.Value{}, mysql.NewDefaultError(mysql.ER_MAX_PREPARED_STMT_COUNT_REACHED, maxScriptStatements)
		}
		x.number++
		x.statements[x.number] = st
		return js.ListOf(js.Number(x.number), js.Number(int64(st.params))), nil
	case opRun:
		st := x.statements[arg(0).Int64()]
		if st == nil {
			return js.Value{}, mysql.NewDefaultError(mysql.ER_UNKNOWN_STMT_HANDLER, arg(0).Int64(), "execute")
		}
		var params []store.Value
		for _, v := range arg(1).L {
			params = append(params, anyValue(v))
		}
		if len(params) != st.params {
			return js.Value{}, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "EXECUTE")
		}
		toClient, o := options(2)
		return c.execute(st, params, toClient, o)
	case opForget:
		delete(x.statements, arg(0).Int64())
	case opGet:
		s.varMu.Lock()
		v := s.userVars[strings.ToLower(arg(0).S)]
		s.varMu.Unlock()
		_, o := options(9)
		return s.toScript(v, nil, o)
	case opSet:
		s.setUserVar(arg(0).S, anyValue(arg(1)))
	}
	return js.Value{}, nil
}

const maxScriptStatements = 1024

// anyValue converts a value whose type alone tells what it becomes.
func anyValue(v js.Value) store.Value {
	switch v.Kind {
	case js.Undefined, js.Null:
		return store.Value{}
	case js.True, js.False, js.Int:
		return store.IntValue(v.Int64())
	case js.Float:
		if f := v.F; f == math.Trunc(f) && math.Abs(f) <= maxSafe {
			return store.IntValue(int64(f))
		}
		if math.IsNaN(v.F) || math.IsInf(v.F, 0) {
			return store.StringValue(numberText(v.F))
		}
		return store.FloatValue(v.F)
	case js.Big:
		if n := digitsValue(v.S); n.IsInteger() {
			return n
		}
		if d, ok := store.ParseDecimal(v.S); ok {
			return d
		}
	case js.Bytes:
		return store.BytesValue(v.S)
	}
	return store.StringValue(v.S)
}

// execute runs a statement and returns what class SqlResult of prelude.js expects.
func (c *script) execute(st *statement, params []store.Value, toClient bool, o scriptOptions) (js.Value, error) {
	s := c.s
	begin := time.Now()
	var sets []js.Value
	take := func(res *mysql.Result) error {
		if toClient {
			if s.inner != nil {
				return mysql.NewError(1415, "Not allowed to return a result set from a "+strings.ToLower(s.inner.kind))
			}
			return c.client(res)
		}
		set, err := c.rows(res, o)
		sets = append(sets, set)
		return err
	}
	before, client := s.more, s.scriptClient
	if s.scriptClient == nil {
		s.scriptClient = s.sendNow
		if before != nil {
			s.scriptClient = before
		}
	}
	s.more = take
	text := s.binary
	res, err := s.step(st, params, toClient && text)
	s.binary = text
	if err == nil && res != nil && res.Resultset != nil && len(res.Fields) > 0 && !st.keeps() {
		err = take(res)
	}
	s.more, s.scriptClient = before, client
	if err != nil {
		return js.Value{}, err
	}
	affected, inserted := int64(0), int64(0)
	if res != nil && (res.Resultset == nil || len(res.Fields) == 0) {
		affected, inserted = int64(res.AffectedRows), int64(res.InsertId)
	}
	var warnings []js.Value
	for _, d := range s.diag {
		warnings = append(warnings, js.ListOf(js.Text(d.level), js.Number(int64(d.code)), js.Text(d.message)))
	}
	return js.ListOf(js.Number(affected), js.Number(inserted), js.Value{Kind: js.Float, F: time.Since(begin).Seconds()},
		js.ListOf(warnings...), js.ListOf(sets...)), nil
}

// client sends a result to the client, although the script that asks for it may be run by the
// statement of another.
func (c *script) client(res *mysql.Result) error { return c.s.scriptClient(res) }

// rows returns the columns and rows of a result in the text format.
func (c *script) rows(res *mysql.Result, o scriptOptions) (js.Value, error) {
	columns := make([]js.Value, len(res.Fields))
	for i, f := range res.Fields {
		binary := f.Charset == collationBinary
		set, collation := "utf8mb4", c.s.collation
		if binary {
			set, collation = "binary", "binary"
		}
		columns[i] = js.ListOf(js.Text(string(f.Name)), js.Text(cmp.Or(string(f.OrgName), string(f.Name))), js.Text(string(f.Table)), js.Text(cmp.Or(string(f.OrgTable), string(f.Table))),
			js.Text(string(f.Schema)), js.Text(fieldType(f)), js.Number(int64(f.ColumnLength)), js.Number(int64(f.Decimal)), js.Text(set), js.Text(collation),
			js.Bool(f.Flag&mysql.UNSIGNED_FLAG == 0), js.Bool(f.Flag&mysql.ZEROFILL_FLAG != 0))
	}
	x := c.s.execution(nil, nil)
	rows := make([]js.Value, 0, len(res.RowDatas))
	for _, data := range res.RowDatas {
		if err := x.grow(2*len(data) + 64*len(columns)); err != nil {
			return js.Value{}, err
		}
		row := make([]js.Value, len(columns))
		for i, f := range res.Fields {
			if len(data) == 0 {
				return js.Value{}, fmt.Errorf("a row of a result is too short")
			}
			if data[0] == 0xfb {
				row[i], data = js.Value{Kind: js.Null}, data[1:]
				continue
			}
			text, _, n, err := mysql.LengthEncodedString(data)
			if err != nil {
				return js.Value{}, err
			}
			data = data[n:]
			if row[i], err = c.s.toScript(fieldValue(f, string(text)), fieldColumn(f), o); err != nil {
				return js.Value{}, err
			}
		}
		rows = append(rows, js.ListOf(row...))
	}
	return js.ListOf(js.ListOf(columns...), js.ListOf(rows...)), nil
}

func fieldType(f *mysql.Field) string {
	binary := f.Charset == collationBinary
	switch {
	case f.Flag&mysql.ENUM_FLAG != 0:
		return "ENUM"
	case f.Flag&mysql.SET_FLAG != 0:
		return "SET"
	}
	switch f.Type {
	case mysql.MYSQL_TYPE_TINY:
		return "TINYINT"
	case mysql.MYSQL_TYPE_SHORT:
		return "SMALLINT"
	case mysql.MYSQL_TYPE_INT24:
		return "MEDIUMINT"
	case mysql.MYSQL_TYPE_LONG:
		return "INT"
	case mysql.MYSQL_TYPE_LONGLONG:
		return "BIGINT"
	case mysql.MYSQL_TYPE_NEWDECIMAL:
		return "DECIMAL"
	case mysql.MYSQL_TYPE_FLOAT:
		return "FLOAT"
	case mysql.MYSQL_TYPE_DOUBLE:
		return "DOUBLE"
	case mysql.MYSQL_TYPE_DATE:
		return "DATE"
	case mysql.MYSQL_TYPE_TIME:
		return "TIME"
	case mysql.MYSQL_TYPE_DATETIME:
		return "DATETIME"
	case mysql.MYSQL_TYPE_TIMESTAMP:
		return "TIMESTAMP"
	case mysql.MYSQL_TYPE_YEAR:
		return "YEAR"
	case mysql.MYSQL_TYPE_BIT:
		return "BIT"
	case mysql.MYSQL_TYPE_JSON:
		return "JSON"
	case mysql.MYSQL_TYPE_STRING:
		if binary {
			return "BINARY"
		}
		return "CHAR"
	case mysql.MYSQL_TYPE_VAR_STRING, mysql.MYSQL_TYPE_VARCHAR:
		if binary {
			return "VARBINARY"
		}
		return "VARCHAR"
	}
	if binary {
		return "BLOB"
	}
	return "TEXT"
}

// fieldColumn is a column with the type of a result's, as far as toScript needs it.
func fieldColumn(f *mysql.Field) *store.Column {
	c := &store.Column{}
	switch {
	case f.Flag&mysql.SET_FLAG != 0:
		c.Type = store.SetType
	case f.Type == mysql.MYSQL_TYPE_JSON:
		c.Type = store.JSONType
	case f.Type == mysql.MYSQL_TYPE_BIT:
		c.Type, c.Length = store.BitType, int(f.ColumnLength)
	case f.Type == mysql.MYSQL_TYPE_LONGLONG:
		c.Type = store.BigInt
	case f.Type == mysql.MYSQL_TYPE_FLOAT:
		c.Type = store.FloatType
	}
	return c
}

func fieldValue(f *mysql.Field, text string) store.Value {
	switch f.Type {
	case mysql.MYSQL_TYPE_TINY, mysql.MYSQL_TYPE_SHORT, mysql.MYSQL_TYPE_INT24, mysql.MYSQL_TYPE_LONG, mysql.MYSQL_TYPE_LONGLONG, mysql.MYSQL_TYPE_YEAR:
		return digitsValue(text)
	case mysql.MYSQL_TYPE_FLOAT, mysql.MYSQL_TYPE_DOUBLE:
		if n, err := strconv.ParseFloat(text, 64); err == nil {
			return store.FloatValue(n)
		}
	case mysql.MYSQL_TYPE_NEWDECIMAL:
		if d, ok := store.ParseDecimal(text); ok {
			return d
		}
	case mysql.MYSQL_TYPE_DATE, mysql.MYSQL_TYPE_DATETIME, mysql.MYSQL_TYPE_TIMESTAMP:
		if d, ok := store.ParseExactDatetime(text, int(f.Decimal)); ok {
			if f.Type == mysql.MYSQL_TYPE_DATE {
				d.K = store.Date
			}
			return d
		}
	case mysql.MYSQL_TYPE_JSON, mysql.MYSQL_TYPE_TIME:
		return store.StringValue(text)
	default:
		if f.Charset == collationBinary {
			return store.BytesValue(text)
		}
	}
	return store.StringValue(text)
}

// modulePath is how scripts import a library.
func modulePath(schema, name string) string { return "/" + schema + "/" + name }

// library finds what a script imports. The path may have the version that resolve adds.
func (c *script) library(path string) (*store.Routine, error) {
	path, _, _ = strings.Cut(path, "#")
	schema, name, ok := strings.Cut(strings.TrimPrefix(path, "/"), "/")
	if !ok || !strings.HasPrefix(path, "/") {
		return nil, errors.New("Cannot import '" + path + "': libraries are imported as '/schema/library'")
	}
	var r *store.Routine
	catalog, err := c.s.current()
	if err == nil {
		if err = c.s.accessIn(catalog).needRoutine(store.Execute, schema, store.Library, name); err == nil {
			r = catalog.Routine(schema, store.Library, name)
		}
	}
	var my *mysql.MyError
	switch {
	case errors.As(err, &my):
		return nil, errors.New(my.Message)
	case err != nil:
		return nil, err
	case r == nil:
		return nil, errors.New("LIBRARY " + schema + "." + name + " does not exist")
	}
	return r, nil
}

func (c *script) resolve(path string) (js.Value, error) {
	r, err := c.library(path)
	if err != nil {
		return js.Value{}, err
	}
	return js.Text(modulePath(r.Schema, r.Name) + "#" + strconv.FormatUint(r.Version(), 36)), nil
}

func (c *script) load(path string) (js.Value, error) {
	r, err := c.library(path)
	if err != nil {
		return js.Value{}, err
	}
	return js.Text(r.Body), nil
}

// scriptStatus are the rows of SHOW STATUS about scripts.
func scriptStatus(number func(string, int64)) {
	bytes, peak := scriptBytes.Load(), scriptBytesPeak.Load()
	number("Js_lang_contexts", scriptContexts.Load())
	number("Js_lang_peak_contexts", scriptContextsPeak.Load())
	number("Js_lang_total_heap_size", bytes)
	number("Js_lang_peak_total_heap_size", peak)
	number("Js_lang_used_heap_size", bytes)
	number("Js_lang_peak_used_heap_size", peak)
	number("Js_lang_external_memory_size", 0)
	number("Js_lang_peak_external_memory_size", 0)
	number("Js_lang_stored_program_call_count", scriptCalls.Load())
}

// scriptFunctions are those that Percona Server and MySQL have for scripts, with the number
// of their arguments.
var scriptFunctions = map[string][2]int{
	"js_get_last_error": {0, 0}, "js_get_last_error_info": {0, 0}, "js_clear_last_error": {0, 0}, "js_get_console_log": {0, 0},
	"js_get_console_log_json": {0, 0}, "js_clear_console_log": {0, 0}, "js_get_memory_usage_json": {0, 0},
	"mle_session_state": {1, 1}, "mle_session_reset": {0, 1}, "mle_set_session_state": {1, 1},
}

// evaluateScriptFunction returns the value of one of them.
func (s *Session) evaluateScriptFunction(name string, a []store.Value) (store.Value, error) {
	x := s.scriptState()
	x.mu.Lock()
	defer x.mu.Unlock()
	str := store.StringValue
	switch name {
	case "js_get_last_error":
		if x.last != nil {
			return str(x.last.text), nil
		}
	case "js_get_last_error_info":
		if x.last != nil {
			return str(x.last.info()), nil
		}
	case "js_clear_last_error":
		had := x.last != nil
		x.last = nil
		if !had {
			return store.IntValue(0), nil
		}
		return store.IntValue(1), nil
	case "js_get_console_log":
		if len(x.log) == 0 && len(x.contexts) == 0 {
			return store.Value{}, nil
		}
		var b strings.Builder
		for _, e := range x.log {
			b.WriteString(strings.Repeat("  ", len(e.groups)) + e.text + "\n")
		}
		return str(b.String()), nil
	case "js_get_console_log_json":
		if len(x.log) == 0 {
			return store.Value{}, nil
		}
		return str(logJSON(x.log)), nil
	case "js_clear_console_log":
		n := len(x.log)
		x.log, x.logBytes = nil, 0
		return store.IntValue(int64(n)), nil
	case "js_get_memory_usage_json":
		return str(x.usage(s.acting.name.String())), nil
	case "mle_session_state":
		return x.state(a[0])
	case "mle_set_session_state":
		return x.setState(a[0])
	case "mle_session_reset":
		return x.reset(a)
	}
	return store.Value{}, nil
}

func quoteJSON(s string) string {
	var b strings.Builder
	e := json.NewEncoder(&b)
	e.SetEscapeHTML(false)
	if e.Encode(s) != nil {
		return `""`
	}
	return strings.TrimSuffix(b.String(), "\n")
}

func logJSON(log []logEntry) string {
	var b strings.Builder
	for i, e := range log {
		if i > 0 {
			b.WriteString(",\n")
		}
		b.WriteString("    {\n        \"timestamp\": \"" + e.time.UTC().Format("2006-01-02 15:04:05.000000") + "\",\n        \"level\": " + quoteJSON(e.level) + ",\n")
		if e.label {
			b.WriteString("        \"isGroupLabel\": true,\n")
		}
		if len(e.groups) > 0 {
			var groups []string
			for _, g := range e.groups {
				if g.IsNull() {
					groups = append(groups, "null")
				} else {
					groups = append(groups, quoteJSON(g.S))
				}
			}
			b.WriteString("        \"groups\": [" + strings.Join(groups, ", ") + "],\n")
		}
		b.WriteString("        \"message\": " + quoteJSON(e.text) + "\n    }")
	}
	return "[\n" + b.String() + "\n]"
}

func (x *scripts) usage(account string) string {
	local := "null"
	for _, c := range x.contexts {
		if c.account == account && !c.Broken() && c.take() {
			used, _ := c.Used()
			c.busy.Store(false)
			local = fmt.Sprintf("{\n        \"totalHeapSize\": %d,\n        \"usedHeapSize\": %d,\n        \"externalMemorySize\": 0\n    }", c.Size(), used)
			break
		}
	}
	bytes, peak := scriptBytes.Load(), scriptBytesPeak.Load()
	return fmt.Sprintf("{\n    \"local\": %s,\n    \"global\": {\n        \"totalHeapSize\": %d,\n        \"peakTotalHeapSize\": %d,\n        \"usedHeapSize\": %d,\n        \"peakUsedHeapSize\": %d,\n"+
		"        \"externalMemorySize\": 0,\n        \"peakExternalMemorySize\": 0,\n        \"contexts\": %d,\n        \"peakContexts\": %d\n    }\n}",
		local, bytes, peak, bytes, peak, scriptContexts.Load(), scriptContextsPeak.Load())
}

// state is mle_session_state.
func (x *scripts) state(of store.Value) (store.Value, error) {
	routines := func(kind string) store.Value {
		n := 0
		for _, c := range x.contexts {
			for r := range c.functions {
				if kind == "" || r.Kind == kind {
					n++
				}
			}
		}
		return store.StringValue(strconv.Itoa(n))
	}
	lines := func(errors bool) store.Value {
		var b strings.Builder
		for _, e := range x.log {
			if e.plain != "" && (e.level == "Error" || e.level == "Warning") == errors {
				b.WriteString(e.plain + "\n")
			}
		}
		return store.StringValue(b.String())
	}
	switch strings.ToLower(of.String()) {
	case "stdout":
		return lines(false), nil
	case "stderr":
		return lines(true), nil
	case "stack_trace":
		return store.StringValue(x.stack), nil
	case "is_active":
		return store.StringValue(strconv.Itoa(min(len(x.contexts), 1))), nil
	case "stored_functions":
		return routines(store.Function), nil
	case "stored_procedures":
		return routines(store.Procedure), nil
	case "stored_programs":
		return routines(""), nil
	}
	return store.Value{}, nil
}

// setState is mle_set_session_state.
func (x *scripts) setState(to store.Value) (store.Value, error) {
	wrong := func(why string) (store.Value, error) {
		return store.Value{}, mysql.NewError(1123, "Can't initialize function 'mle_set_session_state'; "+why)
	}
	for _, c := range x.contexts {
		if len(c.functions) > 0 {
			return wrong("Cannot set options of an active session. Please reset the session first.")
		}
	}
	var o map[string]string
	if json.Unmarshal([]byte(to.String()), &o) != nil {
		return wrong("The argument has to be a JSON object.")
	}
	for name, v := range o {
		v = strings.ToUpper(v)
		switch strings.ToLower(strings.ReplaceAll(name, "_", "")) {
		case "integertype":
			if !slices.Contains([]string{"BIGINT", "STRING", "UNSAFE_BIGINT", "UNSAFE_STRING"}, v) {
				return wrong("Invalid value for option '" + name + "'.")
			}
			x.integers = v
		case "decimaltype":
			if v != "STRING" && v != "NUMBER" {
				return wrong("Invalid value for option '" + name + "'.")
			}
			x.decimals = v
		default:
			return wrong("Unknown option '" + name + "'.")
		}
	}
	return store.StringValue("The session state is successfully set."), nil
}

// reset is mle_session_reset.
func (x *scripts) reset(a []store.Value) (store.Value, error) {
	what := ""
	if len(a) > 0 {
		what = strings.ToLower(a[0].String())
	}
	clear := func(errors bool) {
		x.log = slices.DeleteFunc(x.log, func(e logEntry) bool {
			if (e.level == "Error" || e.level == "Warning") != errors {
				return false
			}
			x.logBytes -= e.size()
			return true
		})
	}
	switch what {
	case "stdout":
		clear(false)
	case "stderr":
		clear(true)
	case "output":
		clear(false)
		clear(true)
	case "":
		clear(false)
		clear(true)
		x.stack, x.last, x.integers, x.decimals = "", nil, "", ""
		x.statements = map[int64]*statement{}
		x.contexts = slices.DeleteFunc(x.contexts, func(c *script) bool {
			gone := c.take()
			if gone {
				c.drop()
			}
			return gone
		})
	default:
		return store.Value{}, mysql.NewError(1123, "Can't initialize function 'mle_session_reset'; The argument has to be 'stdout', 'stderr' or 'output'.")
	}
	return store.StringValue("The session state is successfully reset."), nil
}
