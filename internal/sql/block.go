package sql

import (
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/format"
	"github.com/pingcap/tidb/pkg/parser/opcode"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// block is the plan of one query block: a SELECT, or the part of an UPDATE or
// DELETE that finds rows.
type block struct {
	sources []*source
	order   []int   // the order in which sources are joined
	always  []*cond // conditions that read none of the sources
	out     []*output
	grouped bool
	group   []*expr
	aggs    []*aggregate
	having  *expr
	// late are the conditions with subqueries that depend on the row. They
	// are checked last, for many rows at a time; so is the select list if
	// nested is set.
	late     []*cond
	nested   bool
	distinct bool
	orderBy  []orderKey
	limit    *expr
	offset   *expr
	calc     bool // SQL_CALC_FOUND_ROWS: count the rows that LIMIT leaves out
	locking  bool // conflict with concurrent writers of what is read
	lock     bool // and make them wait
	nowait   bool // do not wait for others
	skip     bool // leave out their rows
	// correlated blocks read columns of an enclosing block; outerDeps are
	// the sources they read of the directly enclosing one.
	correlated bool
	outerDeps  uint64
	// keyless tells that a condition on a column of an enclosing block has no
	// index to use, so that each run reads many rows in vain. unnested is then
	// another plan with the same result, if there is one.
	keyless  bool
	unnested *unnested

	// sorted tells that rows arrive in ORDER BY's order, or reversed.
	sorted, reverse bool
	windows         []*window
	rollup          bool     // totals of the first group columns, too
	texts           []string // of group, for GROUPING()
	// pending plans the joins. It waits for conditions of the enclosing block.
	pending func(more []*cond)
	subs    []*block // subqueries, for EXPLAIN
	// extreme tells that the first row read answers MIN or MAX.
	extreme bool
}

type output struct {
	*expr
	name  string
	field *mysql.Field
	star  bool // stands for a column of *
	// generated tells that name is the text of the expression.
	generated bool
	text      string        // of the expression, unless it is a plain column
	loose     []looseColumn // columns used outside aggregate functions
	// window and aggregates tell what the expression contains.
	window, aggregates bool
}

type orderKey struct {
	*expr
	desc bool
}

type sourceColumn struct {
	typ
	name          string
	hidden        bool
	invisible     bool   // not part of *
	generated     bool   // the name is the text of an expression
	alias, schema string // of its table, if the source is joined
	computed      *expr  // of a view that is being changed
}

// source is a table or derived table in FROM.
type source struct {
	alias, schema string
	table         *store.Table // nil: derived
	definition    *store.Table // of which expressions are part of, without table
	derived       *block
	virtual       func(*execution, []bool) ([]store.Row, error) // computed rows; only the columns marked are needed
	compute       func(*execution, *env) ([]store.Row, error)   // computed rows, given the enclosing block's env
	joined        bool                                          // derived from a join; its columns belong to different tables
	shared        bool                                          // derived is used in several places and has to run once only
	columns       []int                                         // of a view that is being changed: its columns in the table
	twice         bool                                          // the view has columns twice or subqueries, which rules out INSERT
	checks        []*expr                                       // WITH CHECK OPTION
	number        int                                           // in its block, for a part of a join view
	view          *store.Table                                  // what derived comes from
	joinView      *store.Table                                  // the join view that is being changed and that the table is a part of
	parts         []member                                      // of a UNION or the like, for EXPLAIN
	// isLateral tells that derived reads the sources in lateral, which are
	// before it in FROM.
	isLateral bool
	lateral   uint64
	qualified bool // columns are found only by "alias.name"
	cols      []sourceColumn
	used      []bool

	// left marks the optional side of a LEFT JOIN: on decides which rows
	// match, where applies afterwards. Otherwise where has all conditions
	// that can be checked once this source has a row.
	left      bool
	on, where []*cond

	path *path // tables only
	// once tells that the rows do not depend on sources joined earlier. They
	// are read a single time and matched by hash, if there is an equality.
	once bool
	hash []hashKey
}

func (s *source) column(name string) int {
	return slices.IndexFunc(s.cols, func(c sourceColumn) bool { return !c.hidden && strings.EqualFold(c.name, name) })
}

// matching returns the conditions that decide which rows of s join.
func (s *source) matching() []*cond {
	if s.left {
		return s.on
	}
	return s.where
}

// cond is one conjunct of WHERE or ON.
type cond struct {
	*expr
	keys []keyCond // equivalent or implied conditions an index can use
}

// keyCond compares columns of one source with values that do not depend on
// it: cols = one of vals, or col op vals[0][0].
type keyCond struct {
	src  int
	cols []int
	op   opcode.Op
	vals [][]*expr
	deps uint64
}

type hashKey struct{ inner, outer *expr }

func (p *planner) resolve(n *ast.TableName) (*store.Table, error) {
	schema := n.Schema.O
	if schema == "" {
		schema = p.schema
	}
	if schema == "" {
		return nil, mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
	}
	if len(n.PartitionNames) > 0 || n.TableSample != nil || n.AsOf != nil {
		return nil, unsupported("table modifiers")
	}
	if t := p.catalog.Table(schema, n.Name.O); t != nil {
		p.uses = append(p.uses, t)
		return t, nil
	}
	return nil, mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, n.Name.O)
}

// conjuncts splits a condition at its ANDs and appends the parts to list.
func (s *scope) conjuncts(list []*cond, n ast.ExprNode) ([]*cond, error) {
	add := func(op opcode.Op, l, r *expr) error {
		c, err := equality(op, l, r)
		if err == nil {
			list = append(list, c)
		}
		return err
	}
	switch x := n.(type) {
	case *ast.ParenthesesExpr:
		return s.conjuncts(list, x.Expr)
	case *ast.BinaryOperationExpr:
		if x.Op == opcode.LogicAnd {
			list, err := s.conjuncts(list, x.L)
			if err != nil {
				return nil, err
			}
			return s.conjuncts(list, x.R)
		}
		l, r := rowOf(x.L), rowOf(x.R)
		if len(l) != len(r) || isRowQuery(x.L) || isRowQuery(x.R) || len(l) > 1 && x.Op != opcode.EQ {
			break
		}
		if _, isKey := mirrored[x.Op]; !isKey {
			break
		}
		lv, err := s.compileAll(l)
		if err != nil {
			return nil, err
		}
		rv, err := s.compileAll(r)
		if err != nil {
			return nil, err
		}
		for i := range lv {
			if err := add(x.Op, lv[i], rv[i]); err != nil {
				return nil, err
			}
		}
		return list, nil
	case *ast.BetweenExpr:
		if x.Not {
			break
		}
		v, err := s.compileAll([]ast.ExprNode{x.Expr, x.Left, x.Right})
		if err != nil {
			return nil, err
		}
		betweenTimes(v)
		if err := add(opcode.GE, v[0], v[1]); err != nil {
			return nil, err
		}
		if err := add(opcode.LE, v[0], v[2]); err != nil {
			return nil, err
		}
		if v[0].isTime() {
			for _, c := range list[len(list)-2:] {
				c.expr = lenient(c.expr)
			}
		}
		return list, nil
	case *ast.PatternInExpr:
		if unwrapped(x); x.Not || x.Sel != nil {
			break
		}
		left, vals, err := s.inList(x)
		if err != nil {
			return nil, err
		}
		in, err := inExpr(left, vals, false)
		if err != nil {
			return nil, err
		}
		c := &cond{expr: in}
		same := true // no column needs another collation
		for _, row := range vals {
			for i, l := range left {
				a, v, _ := aligned("in", l, row[i])
				row[i], same = v, same && a == l
			}
		}
		if same {
			c.key(opcode.EQ, left, vals)
		}
		return append(list, c), nil
	}
	e, err := s.compile(n)
	return append(list, &cond{expr: e}), err
}

// equality returns a comparison that an index may help with.
func equality(op opcode.Op, l, r *expr) (*cond, error) {
	l, r, err := aligned(op.String(), l, r)
	if err != nil {
		return nil, err
	}
	c := &cond{expr: compared(op, l, r)}
	if flipped, isKey := mirrored[op]; isKey {
		c.key(op, []*expr{l}, [][]*expr{{r}})
		c.key(flipped, []*expr{r}, [][]*expr{{l}})
	}
	return c, nil
}

// isRowQuery reports whether n is a subquery, which may return a row.
func isRowQuery(n ast.ExprNode) bool {
	q, isSubquery := n.(*ast.SubqueryExpr)
	if !isSubquery {
		return false
	}
	x, isSelect := q.Query.(*ast.SelectStmt)
	return !isSelect || x.Fields == nil || len(x.Fields.Fields) > 1
}

var mirrored = map[opcode.Op]opcode.Op{
	opcode.EQ: opcode.EQ, opcode.LT: opcode.GT, opcode.LE: opcode.GE, opcode.GT: opcode.LT, opcode.GE: opcode.LE,
}

// key notes that c compares plain columns with vals, if that is the case.
func (c *cond) key(op opcode.Op, left []*expr, vals [][]*expr) {
	k := keyCond{src: left[0].src, op: op, vals: vals}
	for _, l := range left {
		if l.src < 0 || l.src != k.src || slices.Contains(k.cols, l.col) {
			return
		}
		k.cols = append(k.cols, l.col)
	}
	for _, v := range vals {
		k.deps |= sourcesOnly(depsOf(v))
	}
	if k.deps&(1<<k.src) == 0 {
		c.keys = append(c.keys, k)
	}
}

func fieldName(f *ast.SelectField) string {
	if f.AsName.O != "" {
		return f.AsName.O
	}
	if c, isColumn := f.Expr.(*ast.ColumnNameExpr); isColumn {
		return c.Name.Name.O
	}
	text := withoutLastComment(strings.TrimSpace(f.Text()))
	n := f.Expr
	for { // literals keep their names in parentheses and after +
		if p, is := n.(*ast.ParenthesesExpr); is && strings.HasPrefix(text, "(") && strings.HasSuffix(text, ")") {
			if _, isValue := p.Expr.(*driver.ValueExpr); !isValue {
				if _, isNested := p.Expr.(*ast.ParenthesesExpr); !isNested {
					break
				}
			}
			n, text = p.Expr, strings.TrimSpace(text[1:len(text)-1])
		} else if u, is := n.(*ast.UnaryOperationExpr); is && u.Op == opcode.Plus && strings.HasPrefix(text, "+") {
			n, text = u.V, strings.TrimSpace(text[1:])
		} else {
			break
		}
	}
	if v, isValue := n.(*driver.ValueExpr); isValue && v.Kind() == driver.KindNull {
		return "NULL"
	} else if isValue && v.Kind() == driver.KindString && text != "" {
		x := &lexer{text: text}
		t := x.next()
		if first := strings.ToLower(t.text); first == "n" || strings.HasPrefix(first, "_") { // N'a', _utf8mb4'a'
			text = strings.TrimSpace(text[len(t.text):])
			t = (&lexer{text: text}).next()
		}
		if t.kind != 0 && text != "" && (text[0] == '\'' || text[0] == '"') { // 'a' 'b' is called a
			return unquote(text[:len(t.text)])
		}
	}
	return text
}

func (s *scope) selectList(fields []*ast.SelectField) error {
	b := s.block
	s.clause, s.fields = "field list", fields
	for _, f := range fields {
		if f.WildCard == nil {
			s.loose = nil
			windows, aggregates := len(b.windows), len(b.aggs)
			e, err := s.compile(f.Expr)
			if err != nil {
				return err
			}
			name := fieldName(f)
			if e.src >= 0 && f.AsName.O == "" && b.sources[e.src].schema == "information_schema" {
				name = b.sources[e.src].cols[e.col].name // whatever case the statement uses
			}
			b.out = append(b.out, &output{expr: e, name: name, generated: e.src < 0 && f.AsName.O == "", text: normalized(f.Expr), loose: s.loose, window: len(b.windows) > windows, aggregates: len(b.aggs) > aggregates})
			continue
		}
		if err := s.star(f.WildCard); err != nil {
			return err
		}
	}
	return nil
}

// normalized returns the text of an expression, or nothing for expressions with
// parameters, which are not equal even if their texts are.
func normalized(n ast.ExprNode) string {
	var b strings.Builder
	if err := n.Restore(format.NewRestoreCtx(format.DefaultRestoreFlags, &b)); err != nil || strings.Contains(b.String(), "?") {
		return ""
	}
	return b.String()
}

// byItem resolves an item of GROUP BY or ORDER BY, where a number stands for a
// result column.
func (s *scope) byItem(n ast.ExprNode) (*expr, error) {
	if p, isPosition := n.(*ast.PositionExpr); isPosition {
		if p.P != nil {
			return nil, unsupported("parameters in " + s.clause)
		}
		if p.N < 1 || p.N > len(s.block.out) {
			return nil, s.unknown(strconv.Itoa(p.N))
		}
		return s.block.out[p.N-1].expr, nil
	}
	if _, isColumn := n.(*ast.ColumnNameExpr); !isColumn {
		text := normalized(n)
		for _, o := range s.block.out {
			if text != "" && o.text == text {
				return o.expr, nil
			}
		}
	}
	return s.compile(n)
}

func (s *scope) limits(l *ast.Limit) (err error) {
	if l == nil {
		return nil
	}
	if s.block.limit, err = s.compile(l.Count); err == nil && l.Offset != nil {
		s.block.offset, err = s.compile(l.Offset)
	}
	return err
}

func (p *planner) selectBlock(x *ast.SelectStmt, outer *scope) (*block, error) {
	if x.With != nil {
		deferred := p.deferJoin
		p.deferJoin = false
		forget, err := p.with(x.With, outer)
		if err != nil {
			return nil, err
		}
		defer forget()
		p.deferJoin = deferred
	}
	if x.Kind == ast.SelectStmtKindValues {
		p.deferJoin = false
		return p.valuesBlock(x, outer)
	}
	b, _, err := p.buildBlock(x, outer, false)
	return b, err
}

// query plans a SELECT or a UNION.
func (p *planner) query(n ast.Node, outer *scope) (*block, error) {
	switch x := n.(type) {
	case *ast.SelectStmt:
		return p.selectBlock(x, outer)
	case *ast.SetOprStmt:
		p.deferJoin = false
		return p.unionBlock(x, outer)
	}
	return nil, unsupported("this kind of query")
}

// buildBlock plans a SELECT. With unnest set, the plan covers all rows of the
// enclosing block at once: conditions "column = outer value" are left out, the
// result is grouped by those columns, and keys returns the outer values to look
// it up with. It is nil if the statement does not allow that.
func (p *planner) buildBlock(x *ast.SelectStmt, outer *scope, unnest bool) (_ *block, keys []*expr, err error) {
	if x.SelectIntoOpt != nil {
		return nil, nil, unsupported("SELECT ... INTO OUTFILE")
	}
	deferJoin := p.deferJoin
	p.deferJoin = false
	b := &block{distinct: x.Distinct, calc: x.SelectStmtOpts != nil && x.SelectStmtOpts.CalcFoundRows}
	if p.blocks != nil {
		p.blocks[x] = b
	}
	fullGroupBy := p.session.modes.fullGroupBy
	s := &scope{planner: p, block: b, outer: outer, named: x.WindowSpecs}
	if x.LockInfo != nil {
		switch x.LockInfo.LockType {
		case ast.SelectLockNone:
		case ast.SelectLockForUpdate, ast.SelectLockForUpdateNoWait, ast.SelectLockForUpdateSkipLocked, ast.SelectLockForShareSkipLocked:
			// Subqueries can run in parallel, but a transaction can wait for
			// only one lock.
			b.lock = outer == nil
			b.nowait = x.LockInfo.LockType != ast.SelectLockForUpdate
			b.skip = b.nowait && x.LockInfo.LockType != ast.SelectLockForUpdateNoWait
			b.locking = true
		case ast.SelectLockForShare, ast.SelectLockForShareNoWait:
			b.locking = true
		default:
			return nil, nil, unsupported("this locking clause")
		}
	}
	var conds []*cond
	fixed := x.SelectStmtOpts != nil && x.SelectStmtOpts.StraightJoin
	if x.From != nil {
		c, f, err := s.from(x.From.TableRefs)
		if err != nil {
			return nil, nil, err
		}
		conds, fixed = c, fixed || f
	}
	if x.Where != nil {
		s.clause = "where clause"
		var err error
		if conds, err = s.conjuncts(conds, x.Where); err != nil {
			return nil, nil, err
		}
	}
	if unnest {
		if conds, keys = b.unnestConds(conds); keys == nil {
			return nil, nil, nil
		}
	}
	s.aggregates, s.windows = true, true
	fields := []*ast.SelectField{{WildCard: &ast.WildCardField{}}} // TABLE t
	if x.Fields != nil {
		fields = x.Fields.Fields
	}
	if err := s.selectList(fields); err != nil {
		return nil, nil, err
	}
	s.windows = false
	for i := range x.WindowSpecs { // even if no function uses it
		spec, err := s.windowSpec(&x.WindowSpecs[i], 0)
		if err != nil {
			return nil, nil, err
		}
		if _, err := s.frame(spec, nil); err != nil && spec.Frame != nil && spec.Frame.Type == ast.Rows {
			return nil, nil, err
		}
	}
	s.aliases = b.out
	if x.GroupBy != nil {
		b.rollup = x.GroupBy.Rollup
		s.clause, s.aggregates = "group statement", false
		for _, item := range x.GroupBy.Items {
			if item.Desc || !item.NullOrder {
				return nil, nil, syntaxError("ASC or DESC in GROUP BY")
			}
			e, err := s.byItem(item.Expr)
			if err != nil {
				return nil, nil, err
			}
			b.group = append(b.group, e)
			b.texts = append(b.texts, normalized(item.Expr))
		}
		s.aggregates = true
	}
	if b.rollup {
		b.rollUp()
	}
	s.loose, s.aliasFirst = nil, true
	if x.Having != nil {
		s.clause = "having clause"
		var err error
		if b.having, err = s.compile(x.Having.Expr); err != nil {
			return nil, nil, err
		}
	}
	implied := b.group == nil && len(b.aggs) == 0 // aggregate functions only in ORDER BY, if any
	var orderLoose [][]looseColumn
	if x.OrderBy != nil {
		s.clause = "order clause"
		having := s.loose
		s.windows = true
		for _, item := range x.OrderBy.Items {
			before := len(s.loose)
			e, err := s.byItem(item.Expr)
			if err != nil {
				return nil, nil, err
			}
			b.orderBy = append(b.orderBy, orderKey{e, item.Desc})
			orderLoose = append(orderLoose, slices.Clone(s.loose[before:]))
		}
		if s.windows = false; b.group == nil && len(b.aggs) > 0 {
			s.loose = having // the order does not matter then
		}
	}
	for _, check := range s.groupings {
		if err := check(); err != nil {
			return nil, nil, err
		}
	}
	b.grouped = b.group != nil || len(b.aggs) > 0
	oneRow := b.grouped && b.group == nil
	if oneRow && implied && fullGroupBy {
		return nil, nil, mysql.NewError(3029, "Expression #1 of ORDER BY contains aggregate function and applies to the result of a non-aggregated query")
	}
	if b.distinct && fullGroupBy && !oneRow && (outer == nil || x.Limit != nil) {
		for i, loose := range orderLoose {
			for _, l := range loose {
				if !slices.ContainsFunc(b.out, func(o *output) bool { return o.src == l.src && o.col == l.col }) {
					return nil, nil, mysql.NewError(3065, "Expression #"+itoa(i+1)+" of ORDER BY clause is not in SELECT list, references column '"+l.name+
						"' which is not in SELECT list; this is incompatible with DISTINCT")
				}
			}
		}
	}
	if b.grouped {
		loose := s.loose
		for _, o := range b.out {
			if !slices.Contains(b.group, o.expr) {
				loose = append(loose, o.loose...)
			}
		}
		if fullGroupBy {
			if err := b.checkGrouping(loose, conds); err != nil {
				return nil, nil, err
			}
		}
		if oneRow {
			b.orderBy, b.distinct = nil, false
		}
	}
	s.clause, s.aggregates = "limit clause", false
	if err := s.limits(x.Limit); err != nil {
		return nil, nil, err
	}
	if unnest && !b.selfContained() {
		return nil, nil, nil
	}
	for _, o := range b.out {
		o.field = b.fieldOf(o)
	}
	b.pending = func(more []*cond) { b.join(append(conds, more...), fixed) }
	if !deferJoin {
		b.plan()
	}
	return b, keys, nil
}

// plan plans the joins unless that is done.
func (b *block) plan() {
	if pending := b.pending; pending != nil {
		b.pending = nil
		pending(nil)
	}
}

// rollUp lets expressions in GROUP BY be NULL in the rows with totals. Plain
// columns are set to NULL in the rows themselves.
func (b *block) rollUp() {
	for i, g := range b.group {
		if g.src >= 0 {
			continue
		}
		eval := g.eval
		g.eval = func(e *env) (store.Value, error) {
			if e.level > 0 && i >= e.level-1 {
				return store.Value{}, nil
			}
			return eval(e)
		}
	}
	for _, o := range b.out {
		o.notNull = false
	}
}

func (b *block) fieldOf(o *output) *mysql.Field {
	if o.src >= 0 && b.sources[o.src].table != nil {
		return columnField(b.sources[o.src].table, o.col, o.name, o.typ)
	}
	return typeField(o.name, o.typ)
}

// checkGrouping rejects columns outside aggregate functions that may differ
// within a group, as ONLY_FULL_GROUP_BY does.
func (b *block) checkGrouping(loose []looseColumn, conds []*cond) error {
	type column struct{ src, col int }
	fixed := map[column]bool{}
	for _, g := range b.group {
		if g.src >= 0 {
			fixed[column{g.src, g.col}] = true
		}
	}
	var keys []keyCond
	for _, c := range conds {
		keys = append(keys, c.keys...)
	}
	for i, s := range b.sources { // ON says nothing about the mandatory side
		for _, c := range s.on {
			for _, k := range c.keys {
				if k.src == i {
					keys = append(keys, k)
				}
			}
		}
	}
	var equals [][]*expr
	for _, c := range conds {
		if c.expr != nil && c.equal != nil {
			equals = append(equals, c.equal, []*expr{c.equal[1], c.equal[0]})
		}
	}
	known := func(e *expr) bool { return sourcesOnly(e.deps) == 0 || e.src >= 0 && fixed[column{e.src, e.col}] }
	for changed := true; changed; {
		before := len(fixed)
		for _, k := range keys { // a column equal to a fixed value is fixed
			if k.op == opcode.EQ && len(k.cols) == 1 && len(k.vals) == 1 && known(k.vals[0][0]) {
				fixed[column{k.src, k.cols[0]}] = true
			}
		}
		for _, e := range equals {
			if fixed[column{e[0].src, e[0].col}] {
				fixed[column{e[1].src, e[1].col}] = true
			}
		}
		for i, s := range b.sources { // so is every column of a row with a fixed key
			for _, key := range s.uniqueKeys() {
				if slices.ContainsFunc(key, func(c int) bool { return !fixed[column{i, c}] }) {
					continue
				}
				for c := range s.cols {
					fixed[column{i, c}] = true
				}
			}
		}
		changed = len(fixed) > before
	}
	for _, l := range loose {
		if fixed[column{l.src, l.col}] {
			continue
		}
		if b.group == nil {
			return mysql.NewError(mysql.ER_MIX_OF_GROUP_FUNC_AND_FIELDS, "In aggregated query without GROUP BY, expression contains nonaggregated column '"+
				l.name+"'; this is incompatible with sql_mode=only_full_group_by")
		}
		return mysql.NewError(mysql.ER_WRONG_FIELD_WITH_GROUP, "Expression contains nonaggregated column '"+l.name+
			"' which is not functionally dependent on columns in GROUP BY clause; this is incompatible with sql_mode=only_full_group_by")
	}
	return nil
}

// uniqueKeys lists column sets that identify a row of s.
func (s *source) uniqueKeys() [][]int {
	if s.table != nil {
		keys := [][]int{s.table.PrimaryKey}
		for _, ix := range s.table.Indexes {
			if ix.Unique && ix.State == store.IndexPublic &&
				!slices.ContainsFunc(ix.Columns, func(c int) bool { return !s.table.Columns[c].NotNull }) {
				keys = append(keys, ix.Columns)
			}
		}
		return keys
	}
	d := s.derived
	if d == nil {
		return nil
	}
	if !d.grouped && len(d.sources) == 1 && len(d.windows) == 0 {
		var keys [][]int
	key:
		for _, k := range d.sources[0].uniqueKeys() {
			var out []int
			for _, c := range k {
				i := slices.IndexFunc(d.out, func(o *output) bool { return o.src == 0 && o.col == c })
				if i < 0 {
					continue key
				}
				out = append(out, i)
			}
			keys = append(keys, out)
		}
		return keys
	}
	if !d.grouped || d.rollup {
		return nil
	}
	key := []int{}
	for _, g := range d.group {
		i := slices.IndexFunc(d.out, func(o *output) bool { return o.expr == g || g.src >= 0 && o.src == g.src && o.col == g.col })
		if i < 0 {
			return nil
		}
		key = append(key, i)
	}
	return [][]int{key}
}

// join chooses the order of the sources and how each is read, and assigns
// every condition to the first point at which it can be checked.
func (b *block) join(conds []*cond, fixed bool) {
	for i := range b.sources {
		b.push(i, conds)
	}
	all := conds
	bound := uint64(0)
	order := make([]int, 0, len(b.sources))
	remaining := slices.Clone(b.order)
	for len(remaining) > 0 {
		best := 0
		var chosen *path
		for i, n := range remaining {
			if b.sources[n].lateral&^bound != 0 {
				continue
			}
			p := b.bestPath(n, conds, bound, len(order) == 0)
			if chosen == nil || p.score > chosen.score {
				best, chosen = i, p
			}
			if fixed {
				break
			}
		}
		n := remaining[best]
		src := b.sources[n]
		if src.table != nil {
			src.path = chosen
		}
		src.once = len(order) > 0 && (src.table == nil && !src.isLateral || src.table != nil && chosen.deps == 0)
		order = append(order, n)
		remaining = slices.Delete(remaining, best, best+1)
		if src.once {
			from := conds
			if src.left {
				from = src.on
			}
			for _, c := range from {
				for _, k := range c.keys {
					if k.src == n && k.op == opcode.EQ && len(k.cols) == 1 && len(k.vals) == 1 && k.deps != 0 && k.deps&^bound == 0 {
						outer := k.vals[0][0]
						inner := src.cols[k.cols[0]]
						if hashable(inner.typ, outer.typ) {
							src.hash = append(src.hash, hashKey{&expr{col: k.cols[0]}, outer})
						}
					}
				}
			}
		}
		bound |= 1 << n
	}
	b.order = order
	for _, c := range conds {
		at := -1
		for _, n := range order {
			if c.deps&(1<<n) != 0 {
				at = n
			}
		}
		if c.deps&perRow != 0 {
			b.late = append(b.late, c)
		} else if at < 0 {
			b.always = append(b.always, c)
		} else {
			b.sources[at].where = append(b.sources[at].where, c)
		}
	}
	if !b.grouped && b.windows == nil {
		for _, o := range b.out {
			b.nested = b.nested || o.deps&perRow != 0
		}
	}
	b.sorted = b.orderBy == nil
	if len(order) == 0 {
		return
	}
	first := b.sources[order[0]]
	for i, src := range b.sources {
		if src.table != nil {
			for _, c := range all {
				b.keyless = b.keyless || !src.left && c.deps&outerRef != 0 && c.deps&(1<<i) != 0 &&
					!src.path.used[c] && src.path.eqCols < len(src.path.columns)
			}
			src.path.finish(src, i, b.locking)
		}
	}
	if first.table == nil {
		return
	}
	if !b.grouped && b.windows == nil && b.orderBy != nil {
		b.sorted, b.reverse = b.pathOrder(first.path, order[0])
	}
	b.extreme = len(b.sources) == 1 && len(b.order) == 1 && len(b.late) == 0 && b.group == nil && len(b.aggs) > 0 && b.windows == nil && b.isExtreme(first)
}

// hashable reports whether equal values of the two types have equal hash keys.
func hashable(a, b typ) bool {
	exact := func(t typ) bool { return t.isInteger() || t.kind == store.Decimal }
	return exact(a) && exact(b) || a.kind == b.kind && a.coll == b.coll && (a.isText() || a.isTime() || a.kind == store.Time)
}

// pathOrder reports whether reading the first source along p yields the order
// that ORDER BY asks for, possibly backwards.
func (b *block) pathOrder(p *path, src int) (sorted, reverse bool) {
	if p.lists {
		return false, false
	}
	isFixed := func(c int) bool { return slices.Contains(p.columns[:p.eqCols], c) }
	at := p.eqCols
	directed := false
	for _, k := range b.orderBy {
		if k.src != src {
			return false, false
		}
		if isFixed(k.col) {
			continue
		}
		for at < len(p.columns) && isFixed(p.columns[at]) {
			at++
		}
		if at == len(p.columns) {
			return p.total, reverse // no two rows are equal so far
		}
		if p.index.Prefix(at) > 0 || p.columns[at] != k.col || directed && k.desc != reverse {
			return false, false
		}
		directed, reverse = true, k.desc
		at++
	}
	return true, reverse
}

// isExtreme reports whether the block asks only for the smallest or only for
// the largest value of the column that follows the fixed ones in the index.
func (b *block) isExtreme(src *source) bool {
	p := src.path
	if p.lists || !p.exact || p.eqCols == len(p.columns) || p.index.Prefix(p.eqCols) > 0 {
		return false
	}
	col := p.columns[p.eqCols]
	if src.table.Columns[col].Type.IsList() {
		return false // in the order of their numbers, not of their texts
	}
	for _, a := range b.aggs {
		if a.kind != aggMin && a.kind != aggMax || a.kind != b.aggs[0].kind || a.arg.src < 0 || a.arg.col != col {
			return false
		}
	}
	b.reverse = b.aggs[0].kind == aggMax
	return b.reverse || src.table.Columns[col].NotNull // NULL comes first
}

// unquote returns what a string literal stands for.
func unquote(lit string) string {
	quote, body := lit[:1], strings.ReplaceAll(lit[1:max(len(lit)-1, 1)], lit[:1]+lit[:1], lit[:1])
	if !strings.Contains(body, `\`) {
		return body
	}
	return strings.NewReplacer(`\n`, "\n", `\t`, "\t", `\r`, "\r", `\0`, "\x00", `\\`, `\`, `\`+quote, quote, `\'`, "'", `\"`, `"`, `\`, "").Replace(body)
}

// withoutLastComment removes the comments at the end of an expression.
func withoutLastComment(text string) string {
	if !strings.HasSuffix(text, "*/") && !strings.ContainsAny(text, "#") && !strings.Contains(text, "--") {
		return text
	}
	end := 0
	for l := (&lexer{text: text}); l.next().kind != 0; {
		end = l.at
	}
	return text[:end]
}
