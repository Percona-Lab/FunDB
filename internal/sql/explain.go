package sql

import (
	"math"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// explaining is an EXPLAIN statement, or an ANALYZE of MariaDB.
type explaining struct {
	st      *statement // nil: that of another connection
	analyze bool
	writes  bool   // ANALYZE: the statement takes effect
	format  string // as given, may be missing
	into    string // the user variable that gets the plan
	schema  string // instead of the current one
	id      uint64 // of the other connection
	show    bool   // SHOW EXPLAIN, which is about another connection
	column  string // MariaDB's EXTENDED and PARTITIONS, which have another column
}

// parseExplain parses EXPLAIN and ANALYZE of a statement. It returns nil for anything else,
// also for EXPLAIN of a table.
func (s *Session) parseExplain(query string) (*statement, error) {
	words := &lexer{text: query}
	first := words.next()
	show := first.is("SHOW") && s.maria()
	if show {
		first = words.next()
	}
	if !first.isOne("EXPLAIN", "DESCRIBE", "DESC", "ANALYZE") {
		return nil, nil
	}
	p := newSpParser(s, query)
	p.i++
	x := &explaining{show: show}
	if show { // MariaDB's other words for FOR CONNECTION
		if p.i++; first.is("ANALYZE") {
			return nil, unsupported("SHOW ANALYZE; EXPLAIN FOR CONNECTION shows the plan")
		} else if !first.is("EXPLAIN") {
			return nil, nil
		}
	} else if first.is("ANALYZE") {
		if p.peek().isOne("TABLE", "TABLES", "LOCAL", "NO_WRITE_TO_BINLOG") {
			return nil, nil
		}
		x.analyze, x.writes = true, true
	}
	begins := func(t token) bool {
		return t.isOne("SELECT", "WITH", "TABLE", "VALUES", "INSERT", "REPLACE", "UPDATE", "DELETE") || t.kind == 'c' && t.text == "("
	}
	var st *statement
	err := p.parse(func() {
		given := x.writes
		if !given && p.peek().is("ANALYZE") {
			p.i++
			x.analyze, given = true, true
		} else if !given && p.peek().isOne("EXTENDED", "PARTITIONS") && begins(p.at(1)) && s.maria() {
			x.column, given = strings.ToLower(p.next().text), true
		}
		if p.accept("FORMAT", "=") {
			t := p.next()
			if t.kind != 'w' && t.kind != 's' && t.kind != 'q' {
				p.i--
				p.syntax()
			}
			if x.format, given = t.text, true; t.kind != 'w' {
				x.format = strings.Trim(t.text, "'\"`")
			}
			if !slices.Contains([]string{"traditional", "json", "tree"}, strings.ToLower(x.format)) {
				what := "EXPLAIN"
				if s.maria() {
					what = "EXPLAIN/ANALYZE"
				}
				p.failWith(1791, "Unknown "+what+" format name: '"+x.format+"'")
			}
		}
		if p.accept("INTO") {
			t := p.next()
			if t.kind != 'v' || strings.HasPrefix(t.text, "@@") {
				p.i--
				p.syntax()
			}
			if given, x.into = true, strings.Trim(t.text[1:], "'\"`"); x.format == "" {
				p.fail(mysql.NewError(6006, "EXPLAIN INTO does not support implicit FORMAT."))
			}
		}
		if p.accept("FOR", "CONNECTION") || show && p.accept("FOR") {
			t := p.next()
			n, err := strconv.ParseUint(t.text, 10, 64)
			if err != nil {
				p.i--
				p.syntax()
			}
			p.end()
			if x.id = n; x.analyze {
				p.fail(mysql.NewError(1235, "This version of MySQL doesn't yet support 'EXPLAIN ANALYZE FOR CONNECTION'"))
			}
			if x.into != "" {
				p.fail(mysql.NewError(6009, "EXPLAIN FOR CONNECTION does not support the INTO clause."))
			}
			st = &statement{node: &ast.ExplainStmt{Stmt: &ast.DoStmt{}}, explain: x}
			return
		}
		if p.accept("FOR") {
			if !p.accept("SCHEMA") {
				p.expect("DATABASE")
			}
			given, x.schema = true, p.name()
		}
		if show || !begins(p.peek()) {
			if given || show {
				p.syntax()
			}
			return
		}
		rest := query[p.peek().at:]
		before := s.schema
		if x.schema != "" {
			c, err := s.catalog()
			if err == nil {
				err = s.accessIn(c).needAny(x.schema)
			}
			if err == nil && c.Schemas[x.schema] == nil {
				err = mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, x.schema)
			}
			if err != nil {
				p.fail(err)
			}
			s.schema = x.schema
		}
		of, err := s.parse(rest)
		s.schema = before
		if err != nil {
			p.fail(err)
		}
		if !isDML(of.node) {
			p.fail(syntaxError(rest))
		}
		x.st = of
		st = &statement{node: &ast.ExplainStmt{Stmt: of.node}, params: of.params, tables: of.tables, schema: of.schema, names: s.names, explain: x}
	})
	if st != nil {
		st.node.SetText(nil, query)
	}
	return st, err
}

// runExplain runs EXPLAIN.
func (s *Session) runExplain(st *statement, args []store.Value, binary bool) (*mysql.Result, error) {
	x := st.explain
	format, err := s.explainFormat(x)
	if err != nil {
		return nil, err
	}
	if x.st == nil {
		return s.explainOther(x, format, binary)
	}
	of := *x.st
	of.export, of.into = nil, nil
	if !x.analyze {
		tx, c, err := s.snapshot()
		if err != nil {
			return nil, err
		}
		defer tx.Rollback()
		return s.explained(x, format, &planning{st: &of, args: args, catalog: s.temps.View(c)}, tx, binary)
	}
	m := &measure{writes: x.writes}
	of.plan, of.measure = nil, m
	before := [3]int64{s.work.Requests.Load(), s.work.Rows.Load(), s.work.Read.Load()}
	defer s.limited(!of.changes(), of.node)()
	begin := time.Now()
	if _, err := s.dml(&of, args, false); err != nil {
		return nil, err
	}
	took := time.Since(begin)
	tx, _, err := s.snapshot()
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	p := &planning{st: &of, args: args, plan: m.plan, measure: m, took: took}
	for i, n := range []int64{s.work.Requests.Load(), s.work.Rows.Load(), s.work.Read.Load()} {
		p.work[i] = n - before[i]
	}
	s.rowCount = -1
	return s.explained(x, format, p, tx, binary)
}

// explainFormat decides about the format, and refuses combinations as MySQL does.
func (s *Session) explainFormat(x *explaining) (string, error) {
	format := strings.ToLower(x.format)
	version, err := s.number("explain_json_format_version")
	if err != nil || s.maria() {
		version = 1
	}
	if x.into != "" && format != "json" {
		return "", mysql.NewError(6007, "EXPLAIN INTO does not support FORMAT="+strings.ToUpper(format)+".")
	}
	if format == "" && !x.writes && !s.maria() {
		v, err := s.systemVar("explain_format", false)
		if err != nil {
			return "", err
		}
		if format = strings.ToLower(v.String()); format == "traditional_strict" {
			format = "traditional"
		}
		if x.analyze && format == "traditional" {
			format = "tree"
		}
	} else if format == "" {
		if format = "traditional"; x.analyze && !x.writes {
			format = "tree"
		}
	}
	if x.analyze && !x.writes {
		if format == "traditional" {
			return "", mysql.NewError(1235, "This version of MySQL doesn't yet support 'EXPLAIN ANALYZE with TRADITIONAL format'")
		}
		if format == "json" && version == 1 && !s.maria() {
			return "", mysql.NewError(6412, "EXPLAIN ANALYZE does not support FORMAT=JSON with explain_json_format_version=1.")
		}
	}
	if format == "json" {
		switch {
		case s.maria() && (!x.analyze || x.writes) || x.writes:
			format = "mariadb"
		case version == 1 && !x.analyze:
			format = "json1"
		}
	}
	return format, nil
}

// planning is what there is to explain: a statement for which the plan is still to be made,
// or one that has run.
type planning struct {
	st      *statement
	args    []store.Value
	catalog *store.Catalog
	plan    plan
	measure *measure      // nil unless it has run
	took    time.Duration // with planning and commit
	work    [3]int64      // requests, rows and bytes read
}

// explained returns the plan in a format.
func (s *Session) explained(x *explaining, format string, p *planning, tx *store.Txn, binary bool) (*mysql.Result, error) {
	if p.plan == nil {
		types := make([]typ, len(p.args))
		for i, a := range p.args {
			types[i] = typeOf(a)
		}
		pl := &planner{session: s, catalog: p.catalog, access: s.accessIn(p.catalog), schema: p.st.schema, names: p.st.names, params: types, args: p.args}
		var err error
		if p.plan, err = pl.plan(p.st.node); err != nil {
			return nil, err
		}
		if err := s.mayExplain(pl.access, pl.uses); err != nil {
			return nil, err
		}
	} else if err := s.mayExplain(p.st.access, p.st.uses); err != nil {
		return nil, err
	}
	known := map[*store.Table]int64{}
	e := &explainer{session: s, planning: p, ids: map[*block]int{}, seen: map[*block]int{}, facts: map[*source]*sourceFacts{},
		trees: map[*block]*planStep{}, names: map[*block]string{}, listed: map[*block]bool{}, stats: func(t *store.Table) int64 {
			n, have := known[t]
			if !have {
				if !t.Temporary {
					n, _, _, _ = tx.Stats(t)
				}
				known[t] = max(n, 1)
			}
			return known[t]
		}}
	e.table()
	title, text := "EXPLAIN", ""
	switch format {
	case "traditional":
		return s.list(e.listing(x), &ast.ShowStmt{}, tx, binary)
	case "tree":
		text = e.treeText()
	case "json":
		text = e.jsonText()
	case "json1":
		text = e.oldText()
	case "mariadb":
		if text = e.mariaText(); x.writes {
			title = "ANALYZE"
		} else if x.show {
			title = "SHOW EXPLAIN"
		}
	}
	if x.into != "" {
		s.setUserVar(x.into, store.StringValue(text))
		return ok(1, 0), nil
	}
	return stringResult(binary, []string{title}, []string{text}), nil
}

// mayExplain checks the rights that somebody needs to see what is in the views.
func (s *Session) mayExplain(access *rights, uses []*store.Table) error {
	if !slices.ContainsFunc(uses, func(t *store.Table) bool { return t.View != nil }) {
		return nil
	}
	for _, t := range uses { // the plan tells what is in them
		g := access.guard(t.Schema, t.Name, t)
		if g != nil && (!g.some(store.Select) || t.View != nil && g.all&store.ShowView == 0) {
			return mysql.NewError(1345, "EXPLAIN/SHOW can not be issued; lacking privileges for underlying table")
		}
	}
	return nil
}

// explainOther explains what another connection to this server runs. Its plan is made once
// more, with the definitions that it has.
func (s *Session) explainOther(x *explaining, format string, binary bool) (*mysql.Result, error) {
	for _, o := range s.global.sessions.list() {
		if o.id() != x.id {
			continue
		}
		if o.login.Account != s.login.Account {
			if a, err := s.rights(); err != nil {
				return nil, err
			} else if a.needGlobal("PROCESS", store.Process) != nil {
				return nil, mysql.NewError(1045, "Access denied for user '"+s.login.Account.User+"'@'"+s.login.Account.Host+"' (using password: YES)")
			}
		}
		a := o.activity.Load()
		if a == nil {
			return s.nothingToExplain()
		}
		now := a.now()
		if other := now.st == nil || now.st.node.Text() == ""; other && s.maria() {
			return s.nothingToExplain()
		} else if other { // such as DO
			return nil, mysql.NewError(3012, "EXPLAIN FOR CONNECTION command is supported only for SELECT/UPDATE/INSERT/DELETE/REPLACE")
		}
		// Parsed statements belong to their session, so this one parses the text again.
		as := NewSession(s.db, s.global)
		as.modes, as.compat, as.schema, as.acting, as.login, as.temps, as.frame = now.modes, o.compat, now.st.schema, s.acting, s.login, s.temps, now.frame
		as.parser.SetSQLMode(as.modes.parser)
		st, err := as.parseWithin(now.st.names, now.st.node.Text())
		if err != nil || !isDML(st.node) {
			return s.nothingToExplain() // it is between two statements
		}
		tx, _, err := s.snapshot()
		if err != nil {
			return nil, err
		}
		defer tx.Rollback()
		p := &planning{st: st, args: now.args, catalog: now.catalog}
		p.took, p.work = time.Since(a.since), [3]int64{o.work.Requests.Load(), o.work.Rows.Load(), o.work.Read.Load()}
		res, err := as.explained(x, format, p, tx, binary)
		if err == nil && s.maria() {
			s.note("Note", 1003, withoutPasswords(now.st.node.Text()))
		}
		return res, err
	}
	return nil, mysql.NewError(mysql.ER_NO_SUCH_THREAD, "Unknown thread id: "+strconv.FormatUint(x.id, 10))
}

// nothingToExplain is the answer about a connection that runs no statement with a plan.
func (s *Session) nothingToExplain() (*mysql.Result, error) {
	if s.maria() {
		return nil, mysql.NewError(1933, "Target is not executing an operation with a query plan")
	}
	return ok(0, 0), nil
}

// explainer describes a plan. The table comes first, since it gives the blocks their
// numbers and finds out how each source is read. The other formats use both.
type explainer struct {
	*planning
	session *Session
	stats   func(*store.Table) int64 // the number of rows
	rows    []tableRow
	next    int // number of the last query block
	todo    []func()
	seen    map[*block]int
	ids     map[*block]int
	facts   map[*source]*sourceFacts
	// For trees: those that are done, the names of the blocks of WITH, and the derived
	// tables that are already in one.
	trees  map[*block]*planStep
	names  map[*block]string
	listed map[*block]bool
}

// tableRow is a row of EXPLAIN's table. of tells what it is about, if that is a source.
type tableRow struct {
	store.Row
	of    *block
	level int // of the source in the join, or -1
}

// sourceFacts tell how a source is read.
type sourceFacts struct {
	name      string
	access    string
	possible  []string
	key       string
	keyLen    string
	parts     []string // the columns of the key that are used
	refs      []string // what they are compared with
	rows      int64    // expected, each time; -1: not known
	filtered  float64
	rest      []*cond // conditions that are checked on the rows
	where     bool
	covering  bool
	temporary bool
	sorted    bool // the block sorts its rows
	vector    bool
	parallel  bool
	join      string
	function  string
	// partitions are the names of those that are read, if the table has any.
	partitions []string
}

// table fills the rows.
func (e *explainer) table() {
	change := func(b *block, what string) {
		at := len(e.rows)
		e.block(b, "SIMPLE")
		for i := at; i < len(e.rows); i++ {
			if t := e.rows[i].Row[1].S; !e.session.maria() && (t == "SIMPLE" || t == "PRIMARY") {
				e.rows[i].Row[1] = store.StringValue(what)
			}
		}
		e.rest()
	}
	switch p := e.plan.(type) {
	case *selectPlan:
		e.block(p.block, "SIMPLE")
	case *updatePlan:
		change(p.block, "UPDATE")
	case *deletePlan:
		change(p.block, "DELETE")
	case *insertPlan:
		what := "INSERT"
		if p.replace && !e.session.maria() {
			what = "REPLACE"
		}
		if p.from == nil || !e.session.maria() {
			e.put(nil, -1, 1, what, p.table.Name, p.partitions(e.session.execution(nil, e.args)), "ALL", nil, nil, nil, nil, nil, nil, nil)
		}
		if p.from != nil {
			e.block(p.from, "SIMPLE")
		}
	}
	e.rest()
}

func (e *explainer) put(b *block, level int, vals ...any) {
	e.rows = append(e.rows, tableRow{listed(vals...), b, level})
}

// listing returns the table with the columns that MySQL or MariaDB has.
func (e *explainer) listing(x *explaining) *listing {
	maria := e.session.maria() || x.writes
	var rows []store.Row
	for _, r := range e.rows {
		if !maria {
			rows = append(rows, r.Row)
			continue
		}
		if r.Row[11].IsNull() && r.of != nil {
			r.Row[11] = store.StringValue("")
		}
		out := append(store.Row{}, r.Row[:3]...)
		if x.column == "partitions" {
			out = append(out, r.Row[3])
		}
		out = append(out, r.Row[4:10]...)
		if x.analyze {
			rows1, share := e.measuredRow(r)
			out = append(out, rows1, r.Row[10], share)
		} else if x.column == "extended" {
			out = append(out, r.Row[10])
		}
		rows = append(rows, append(out, r.Row[11]))
	}
	l := &listing{}
	switch {
	case !maria:
		l = fixed("id# select_type table partitions type possible_keys key key_len ref rows# filtered~ Extra", rows)
	case x.analyze:
		l = fixed("id# select_type table type possible_keys key key_len ref rows# r_rows~ filtered~ r_filtered~ Extra", rows)
	case x.column == "partitions":
		l = fixed("id# select_type table partitions type possible_keys key key_len ref rows# Extra", rows)
	case x.column == "extended":
		l = fixed("id# select_type table type possible_keys key key_len ref rows# filtered~ Extra", rows)
	default:
		l = fixed("id# select_type table type possible_keys key key_len ref rows# Extra", rows)
	}
	for i := range l.cols {
		if l.cols[i].kind == store.Float {
			l.cols[i].length, l.cols[i].scale = 5, 2
		}
	}
	return l
}

func twoDigits(f float64) store.Value { return store.FloatValue(math.Round(f*100) / 100) }

// measuredRow returns the real number of rows each time and the part that was left of them.
func (e *explainer) measuredRow(r tableRow) (rows, share store.Value) {
	m := e.of(r.of)
	if m == nil || r.level < 0 {
		return
	}
	n := r.of.order[r.level]
	read, left := m.read(n)
	if read.loops == 0 {
		return
	}
	rows, share = twoDigits(float64(read.rows)/float64(read.loops)), twoDigits(100)
	if read.rows > 0 {
		share = twoDigits(100 * float64(left) / float64(read.rows))
	}
	return rows, share
}

// of returns what was measured of a block, or nil.
func (e *explainer) of(b *block) *measured {
	if e.measure == nil || b == nil {
		return nil
	}
	if m := e.measure.blocks[b]; m != nil {
		return m
	}
	return newMeasured(b) // it was not needed
}

func (e *explainer) rest() {
	for len(e.todo) > 0 {
		next := e.todo[0]
		e.todo = e.todo[1:]
		next()
	}
}

// parts returns the queries that b combines, if it is a UNION or the like.
func (b *block) parts() []member {
	if len(b.sources) == 1 {
		return b.sources[0].parts
	}
	return nil
}

// block lists b and leaves the queries inside for later. It returns the number
// of the block.
func (e *explainer) block(b *block, kind string) int {
	if parts := b.parts(); parts != nil {
		first := 0
		var ids []string
		for i, m := range parts {
			what := kind
			switch {
			case i == 0 && kind == "SIMPLE":
				what = "PRIMARY"
			case i > 0 && strings.HasPrefix(kind, "DEPENDENT"):
				what = "DEPENDENT UNION"
			case i > 0:
				what = "UNION"
			}
			n := e.block(m.block, what)
			if ids = append(ids, itoa(n)); i == 0 {
				first = n
			}
		}
		word := "union"
		switch parts[len(parts)-1].op {
		case ast.Except, ast.ExceptAll:
			word = "except"
		case ast.Intersect, ast.IntersectAll:
			word = "intersect"
		}
		if b.orderBy != nil || b.limit != nil || slices.ContainsFunc(parts[1:], func(m member) bool { return m.op != ast.UnionAll }) {
			extra := "Using temporary"
			if b.orderBy != nil {
				extra += "; Using filesort"
			}
			e.put(b, -1, nil, strings.ToUpper(word)+" RESULT", "<"+word+strings.Join(ids, ",")+">", nil, "ALL", nil, nil, nil, nil, nil, nil, extra)
		}
		e.ids[b] = first
		return first
	}
	e.next++
	id := e.next
	e.ids[b] = id
	if kind == "SIMPLE" && (len(b.subs) > 0 || slices.ContainsFunc(b.sources, func(s *source) bool { return s.derived != nil })) {
		kind = "PRIMARY"
	}
	if len(b.order) == 0 {
		e.put(b, -1, id, kind, nil, nil, nil, nil, nil, nil, nil, nil, nil, "No tables used")
	}
	switch {
	case b.counted:
		e.put(b, -1, id, kind, nil, nil, nil, nil, nil, nil, nil, nil, nil, "Select tables optimized away")
		return id
	case len(b.order) > 0 && e.impossible(b):
		e.put(b, -1, id, kind, nil, nil, nil, nil, nil, nil, nil, nil, nil, "Impossible WHERE")
	default:
		for i, n := range b.order {
			e.source(b, id, kind, i, n)
		}
	}
	for _, sub := range b.subs {
		what := "SUBQUERY"
		if sub.correlated {
			what = "DEPENDENT SUBQUERY"
		}
		e.todo = append(e.todo, func() { e.block(sub, what) })
	}
	return id
}

// impossible tells whether a condition is never true.
func (e *explainer) impossible(b *block) bool {
	for _, c := range b.always {
		if c.deps != 0 || c.node == nil || !harmless(c.node) {
			continue
		}
		x := e.session.execution(nil, e.args)
		x.trial = true
		before := e.session.diag
		ok, err := c.holds(&env{execution: x})
		if e.session.diag = before; err == nil && !ok {
			return true
		}
	}
	return false
}

func (e *explainer) source(b *block, id int, kind string, at, n int) {
	src := b.sources[n]
	f := &sourceFacts{access: "ALL", rows: -1, filtered: 100}
	e.facts[src] = f
	var extra []string
	note := func(on bool, text string) {
		if on {
			extra = append(extra, text)
		}
	}
	join := ""
	if src.once && at > 0 {
		if join = "Using join buffer (hash join)"; src.hash == nil {
			join = "Using join buffer"
		}
	}
	temporary := at == 0 && (b.grouped && b.group != nil || b.distinct || b.windows != nil)
	sorted := at == 0 && b.orderBy != nil && !b.sorted
	if src.table == nil {
		name := src.alias
		var rows any
		if src.function != "" {
			rows = 2 // as MySQL guesses
			note(true, "Table function: "+src.function)
			temporary = true
		}
		if d := src.derived; d != nil {
			number, known := e.seen[d]
			if !known {
				number = e.next + 1 // of a block still to come; corrected below
			}
			if n := d.expected(); n > 0 {
				rows = int64(math.Ceil(n))
			}
			row := len(e.rows)
			name = "<derived" + itoa(number) + ">"
			if !known {
				what := "DERIVED"
				if d.correlated {
					what = "DEPENDENT DERIVED"
				}
				e.todo = append(e.todo, func() {
					if _, known := e.seen[d]; !known {
						e.seen[d] = e.block(d, what)
					}
					f.name = "<derived" + itoa(e.seen[d]) + ">"
					e.rows[row].Row[2] = store.StringValue(f.name)
				})
			}
		}
		note(len(src.where)+len(src.on)+len(src.nested) > 0, "Using where")
		note(temporary, "Using temporary")
		note(sorted, "Using filesort")
		note(join != "", join)
		if f.name = name; rows != nil {
			f.rows = listed(rows)[0].Int()
		}
		f.temporary, f.sorted, f.join, f.function, f.rest = temporary, sorted, join, src.function, slices.Concat(src.on, src.where)
		f.where = len(f.rest) > 0
		e.put(b, at, id, kind, name, nil, "ALL", nil, nil, nil, nil, rows, twoDigits(100), orNull(strings.Join(extra, "; ")))
		return
	}
	p := src.path
	t := src.table
	conds := slices.Concat(src.on, src.where)
	bound := uint64(0)
	for _, m := range b.order[:at] {
		bound |= 1 << m
	}
	var possible []string
	for _, ix := range append([]*store.Index{nil}, t.Indexes...) {
		if ix != nil && (ix.State != store.IndexPublic || ix.Invisible) || ix == nil && t.Columns[t.PrimaryKey[0]].Hidden {
			continue
		}
		if q := b.pathOn(ix, n, conds, bound); q.eqCols > 0 || len(q.limits) > 0 || slices.ContainsFunc(p.any, func(o *path) bool { return o.index == ix }) {
			possible = append(possible, indexName(ix))
		}
	}
	if b.closest != nil {
		possible = append(possible, indexName(b.closest.index))
	}
	if b.planned != nil {
		for _, q := range b.planned.areaPaths(nil, n, append(slices.Clone(b.planned.conds), src.on...), bound) {
			if name := indexName(q.index); !slices.Contains(possible, name) {
				possible = append(possible, name)
			}
		}
	}
	total := e.stats(t)
	rows := total
	if p.search != nil {
		possible = append(possible, indexName(p.index))
		sorted = sorted && !b.ordersBySearch(p)
	}
	nearest, byVector := b.nearestExpected()
	if b.nearest != nil {
		possible = append(possible, indexName(b.nearest.index))
	}
	access, usesKey := "ALL", p.eqCols > 0 || len(p.limits) > 0 || p.index != nil || at == 0 && b.orderBy != nil && b.sorted || b.extreme
	whole := p.eqCols == len(p.columns) && (p.index == nil || p.index.Unique)
	switch {
	case p.any != nil:
		access = "index_merge"
	case p.area != nil:
		access = "range"
	case p.search != nil:
		access, rows = "fulltext", max(1, int64(math.Round(p.search.rows)))
	case whole && !p.lists && p.deps == 0:
		access, rows = "const", 1
	case whole && !p.lists:
		access, rows = "eq_ref", 1
	case p.lists || len(p.limits) > 0:
		if access = "range"; whole && len(p.eq) == 1 {
			rows = min(rows, int64(len(p.eq[0].vals)))
		} else {
			rows = max(1, rows/int64(math.Pow(10, float64(p.eqCols)))/3)
		}
	case p.eqCols > 0:
		access, rows = "ref", max(1, rows/int64(math.Pow(10, float64(p.eqCols))))
	case usesKey:
		access = "index"
	}
	var key, keyLen, ref any
	if usesKey && !(p.index == nil && t.Columns[t.PrimaryKey[0]].Hidden) {
		key = indexName(p.index)
		cols := p.eqCols
		if len(p.limits) > 0 {
			cols++
		}
		if access == "index" {
			cols = len(p.columns)
			if p.index != nil {
				cols = len(p.index.Columns)
			}
		}
		size := 0
		for i, c := range p.columns[:min(cols, len(p.columns))] {
			size += keyBytes(t.Columns[c], p.index.Prefix(i))
			f.parts = append(f.parts, t.Columns[c].Name)
		}
		keyLen = itoa(size)
		if p.area != nil {
			keyLen = "34"
		} else if access == "fulltext" {
			keyLen, ref, f.refs = "0", "const", []string{"const"}
		}
		if access == "const" || access == "eq_ref" || access == "ref" {
			var refs []string
			for _, k := range p.eq {
				for i := range k.cols {
					v := k.vals[0][i]
					switch {
					case v.src >= 0 && v.src < len(b.sources) && v.deps != 0 && b.sources[v.src].cols[v.col].name != "":
						from := b.sources[v.src]
						refs = append(refs, strings.TrimPrefix(from.schema+"."+from.alias+"."+from.cols[v.col].name, "."))
					case v.deps != 0:
						refs = append(refs, "func")
					default:
						refs = append(refs, "const")
					}
				}
			}
			ref, f.refs = strings.Join(refs, ","), refs
		}
	} else if access == "index" {
		access = "ALL"
	} else if p.any != nil {
		var names, sizes []string
		for _, q := range p.any {
			size := 0
			for i, c := range q.columns[:min(q.eqCols+min(len(q.limits), 1), len(q.columns))] {
				size += keyBytes(t.Columns[c], q.index.Prefix(i))
			}
			names, sizes = append(names, indexName(q.index)), append(sizes, itoa(size))
		}
		key, keyLen = strings.Join(names, ","), strings.Join(sizes, ",")
		note(true, "Using union("+key.(string)+")")
	}
	if byVector {
		access, key, keyLen, ref, rows = "index", indexName(b.nearest.index), itoa(4*t.Columns[b.nearest.col].Length), nil, int64(nearest)
		note(true, "Using vector index")
		sorted = false
	}
	near, around := b.closestExpected()
	if around {
		access, key, keyLen, ref = "range", indexName(b.closest.index), "34", nil
		note(true, "Using spatial index")
		sorted = false
	}
	filtered, where := 100.0, false
	for _, c := range conds {
		if p.used[c] || access == "const" && !p.exact && c.deps&^(1<<n) == 0 && len(c.keys) > 0 && p.used[c] {
			continue
		}
		where = true
		f.rest = append(f.rest, c)
		switch {
		case slices.ContainsFunc(c.keys, func(k keyCond) bool { return k.src == n && k.op == opcode.EQ }):
			filtered /= 10
		case len(c.keys) > 0:
			filtered /= 3
		}
	}
	if len(p.limits) > 0 || p.lists {
		where = true
	}
	if known := b.planned; known != nil && known.statsOf(n) != nil && !src.left { // what the planner went by
		if access == "ref" || access == "range" || p.any != nil {
			read, _ := known.reads(n, p)
			rows = min(total, max(1, int64(math.Round(read))))
		}
		filtered = 100 * known.share(n, func(c *cond) bool { return !p.used[c] })
		if p.area != nil {
			filtered = min(100, filtered/known.shareOf(p.area))
		}
		if around {
			rows = min(total, int64(float64(near)/b.closest.share))
		}
	}
	note(where, "Using where")
	note(p.keyOnly, "Using index")
	note(temporary, "Using temporary")
	note(sorted, "Using filesort")
	note(join != "", join)
	note(b.usesWorkers(at) && access != "const" && access != "system", "Using parallel workers")
	f.name, f.access, f.possible, f.rows, f.filtered = src.alias, access, possible, rows, filtered
	f.where, f.covering, f.temporary, f.sorted, f.vector, f.join = where, p.keyOnly, temporary, sorted, byVector, join
	f.parallel = b.usesWorkers(at)
	if key != nil {
		f.key, f.keyLen = key.(string), keyLen.(string)
	}
	var candidates any
	if possible != nil {
		candidates = strings.Join(possible, ",")
	}
	var parts any
	if p.prune != nil {
		parts = partNames(t, p.prune.constantParts(e.session.execution(nil, e.args)))
		if names, any := parts.(string); any {
			f.partitions = strings.Split(names, ",")
		}
	}
	e.put(b, at, id, kind, src.alias, parts, access, candidates, key, keyLen, ref, rows,
		twoDigits(max(filtered, 0.01)), orNull(strings.Join(extra, "; ")))
}

// usesWorkers tells whether several workers read the source at a level of the join.
func (b *block) usesWorkers(at int) bool {
	if at == 0 && b.sources[b.order[0]].path != nil && b.sources[b.order[0]].path.any != nil {
		return false
	}
	return at == 0 && b.parallel && b.cost >= ParallelCost && !b.correlated && !b.reverse && !b.locking
}

func orNull(s string) any {
	if s == "" {
		return nil
	}
	return s
}

func indexName(ix *store.Index) string {
	if ix == nil {
		return "PRIMARY"
	}
	return ix.Name
}

// keyBytes is how long MySQL says that a column is in an index.
func keyBytes(c *store.Column, prefix int) int {
	n := 0
	switch c.Type {
	case store.TinyInt, store.YearType:
		n = 1
	case store.SmallInt:
		n = 2
	case store.MediumInt, store.DateType:
		n = 3
	case store.IntType, store.FloatType:
		n = 4
	case store.BigInt, store.DoubleType:
		n = 8
	case store.DatetimeType:
		n = 5 + (c.Scale+1)/2
	case store.TimestampType:
		n = 4 + (c.Scale+1)/2
	case store.TimeType:
		n = 3 + (c.Scale+1)/2
	case store.DecimalType:
		part := func(digits int) int { return digits/9*4 + (digits%9+1)/2 }
		n = part(c.Length-c.Scale) + part(c.Scale)
	case store.EnumType:
		if n = 1; len(c.Members) > 255 {
			n = 2
		}
	case store.SetType:
		if n = (len(c.Members) + 7) / 8; n > 4 {
			n = 8
		}
	case store.BitType:
		n = (c.Length + 7) / 8
	default:
		n = c.Length
		if prefix > 0 {
			n = prefix
		}
		if n *= charSize(c); c.Type != store.Char || prefix > 0 {
			n += 2
		}
	}
	if !c.NotNull {
		n++
	}
	return n
}
