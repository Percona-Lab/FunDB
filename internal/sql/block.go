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
	// searches are the MATCH in it.
	searches []*search
	// late are the conditions with subqueries that depend on the row, except
	// for those that a source has as nested. They are checked last, for many rows at a time; so is the select list if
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
	guard    bool // the rows were asked for FOR UPDATE
	nowait   bool // do not wait for others
	skip     bool // leave out their rows
	// correlated blocks read columns of an enclosing block; outerDeps are
	// the sources they read of the directly enclosing one.
	correlated bool
	outerDeps  uint64
	// refs are those columns, unless deep tells that the block reads something
	// else from outside.
	refs []*expr
	deep bool
	// unnested computes a correlated subquery for all outer rows at once, which
	// is better if there are many.
	unnested *unnested
	// residual conditions of an unnested EXISTS compare its rows with the outer
	// one, other than by an equality.
	residual []*cond
	match    []*expr  // its columns in those equalities
	bound    *keyCond // see onlyExtreme

	// sorted tells that rows arrive in ORDER BY's order, or reversed.
	sorted, reverse bool
	windows         []*window
	rollup          bool     // totals of the first group columns, too
	texts           []string // of group, for GROUPING()
	// pending plans the joins. It waits for conditions of the enclosing block.
	pending func(more []*cond)
	scope   *scope   // in which conds were compiled
	conds   []*cond  // of WHERE and inner joins
	subs    []*block // subqueries, for EXPLAIN
	// asked is the subquery in the statement that it is the plan of, and whole the
	// plan of it for all rows of the enclosing block at once. Both are for EXPLAIN.
	asked   *ast.SubqueryExpr
	whole   *block
	planner *planner // for statistics
	planned *estimator
	// estimate is the expected number of rows of the result, cost that of
	// computing it in microseconds.
	estimate, cost float64
	// rough tells that estimate does not take all conditions into account yet.
	rough bool
	// parallel tells that rows may be computed in any order and at once.
	parallel bool
	scripts  []*store.Routine // functions in JavaScript that its expressions call
	// numbers tells that ROWNUM is in use, numbered are the conditions with it, and
	// ends that no row follows the first for which they do not hold.
	numbers  bool
	numbered []*cond
	ends     bool
	// extreme tells that the first row read answers MIN or MAX.
	extreme bool
	// counted tells that the number of rows of the only table is all it takes.
	counted bool
	// nearest is set if a VECTOR index may help with ORDER BY.
	nearest *proximity
	// closest is the same with a SPATIAL index.
	closest *closest
	// readers are the sources of enclosing blocks that this one computes, if all its rows
	// go to them. unread tells that nobody looks at the values.
	readers []*source
	unread  bool
	// anyRow tells that a single group also shows columns of some row in it.
	anyRow bool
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
	// skippable tells that it does not matter whether the expression is computed if nobody reads it.
	skippable bool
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
	secret        error  // for reading it, which is not allowed
}

// source is a table or derived table in FROM.
type source struct {
	alias, schema string
	asWritten     bool         // MySQL names the columns of this table as the statement does, not as the table
	given         bool         // the new row of an INSERT, for ON DUPLICATE KEY UPDATE
	table         *store.Table // nil: derived
	times         *timeRange   // of FOR SYSTEM_TIME
	definition    *store.Table // of which expressions are part of, without table
	derived       *block
	virtual       func(*execution, []bool) ([]store.Row, error)                          // computed rows; only the columns marked are needed
	some          func(*execution, []bool, func(*store.Table) bool) ([]store.Row, error) // see listing
	round         *cte                                                                   // the recursive WITH that this reads the last round of
	compute       func(*execution, *env) ([]store.Row, error)                            // computed rows, given the enclosing block's env
	function      string                                                                 // that computes the rows, for EXPLAIN
	joined        bool                                                                   // derived from a join; its columns belong to different tables
	shared        bool                                                                   // derived is used in several places and has to run once only
	columns       []int                                                                  // of a view that is being changed: its columns in the table
	twice         bool                                                                   // the view has columns twice or subqueries, which rules out INSERT
	checks        []*expr                                                                // WITH CHECK OPTION
	number        int                                                                    // in its block, for a part of a join view
	view          *store.Table                                                           // what derived comes from
	guards        []*guard                                                               // of the table, preceded by those of the views that it is part of
	joinView      *store.Table                                                           // the join view that is being changed and that the table is a part of
	parts         []member                                                               // of a UNION or the like, for EXPLAIN
	// isLateral tells that derived reads the sources in lateral, which are
	// before it in FROM.
	isLateral bool
	lateral   uint64
	outside   bool // derived reads enclosing blocks
	qualified bool // columns are found only by "alias.name"
	cols      []sourceColumn
	used      []bool
	hints     []*ast.IndexHint // only heeded for VECTOR indexes, whose results may differ

	// left marks the optional side of a LEFT JOIN: on decides which rows
	// match, where applies afterwards. Otherwise where has all conditions
	// that can be checked once this source has a row.
	left      bool
	on, where []*cond
	// nested are conditions with subqueries that depend on the row. They are checked for
	// many joined rows at a time before the next source is read.
	nested []*cond

	selected []bool // the parts of a partitioned table that the statement names, nil for all

	path *path // tables only
	// once tells that the rows do not depend on sources joined earlier. They
	// are read a single time and matched by hash, if there is an equality.
	once bool
	hash []hashKey
	// whole is the other way to read a source of which path looks rows up: all
	// of it at once, matched by hash. That costs setup, against each for every
	// row before the source.
	whole       *path
	each, setup float64
	before      float64 // rows that come from the sources before, as the planner expects
	// lookup is the other way if path reads all at once, for when fewer rows come than
	// expected.
	lookup      *path
	expected    float64 // rows after joining the source, for EXPLAIN
	perLoop     float64 // rows read each time
	cost, total float64 // of reading the source each time, and of the join up to it
	common      string  // name of the WITH that it stands for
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
	node ast.ExprNode
	keys []keyCond // equivalent or implied conditions an index can use
	// sides are the two operands of an equality.
	sides [2]*expr
	// derived conditions follow from others and need not be checked.
	derived bool
	search  *search // it is true only for rows that this finds
	unsafe  bool    // to evaluate while planning
	hint    bool    // it is always true, and only has areas
	early   bool    // may be checked for rows that will not be joined; set for hash joins
	// either has, for an OR, what each part says about one column: all of one
	// element of the list have to be true.
	either [][]keyCond
	col    place // that column
	// parts are what an OR consists of: all of one of them is true. nulls is about columns
	// that are NULL. Both are for finding out which partitions to read.
	parts [][]*cond
	nulls []keyCond
	// share is the expected part of the rows it is true for, if known.
	share float64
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
	if n.TableSample != nil {
		return nil, unsupported("table modifiers")
	}
	if n.AsOf != nil {
		if _, err := timesOf(n.AsOf.TsExpr); err != nil {
			return nil, err
		}
	}
	catalog := p.catalog
	if p.session != nil && p.session.filling == n {
		catalog = catalog.Shared()
	}
	if t := catalog.Table(schema, n.Name.O); t != nil {
		p.uses = append(p.uses, t)
		return t, nil
	}
	return nil, mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, n.Name.O)
}

// conjuncts splits a condition at its ANDs and appends the parts to list.
func (s *scope) conjuncts(list []*cond, n ast.ExprNode) ([]*cond, error) {
	before := len(list)
	list, err := s.split(list, n)
	for i := before; i < len(list); i++ {
		if list[i].node == nil {
			list[i].node = n
		}
	}
	return list, err
}

func (s *scope) split(list []*cond, n ast.ExprNode) ([]*cond, error) {
	add := func(op opcode.Op, l, r *expr) error {
		c, err := equality(op, l, r)
		if err == nil {
			c.areas = areasIn(op, l, r)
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
		if _, found := isJSONKind(x.R); found {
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
		if err := s.checkVectors(x, append(slices.Clone(lv), rv...)); err != nil {
			return nil, err
		}
		for i := range lv {
			if err := s.checkCompared(x.Op, lv[i], rv[i]); err != nil {
				return nil, err
			}
			if err := add(x.Op, asYear(lv[i], rv[i]), asYear(rv[i], lv[i])); err != nil {
				return nil, err
			}
			list[len(list)-1].searching(x.Op, lv[i], rv[i])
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
		if err := s.checkVectors(x, v); err != nil {
			return nil, err
		}
		betweenTimes(v)
		if v, err = betweenAddresses(v); err != nil {
			return nil, err
		}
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
	if err != nil {
		return nil, err
	}
	c := &cond{expr: e, search: e.search, nulls: s.nullKeys(n)}
	return append(append(list, c), s.alternatives(c, n)...), nil
}

// alternatives finds what an OR implies: a condition that is in all of its parts,
// conditions on single tables, and ranges of one column.
func (s *scope) alternatives(c *cond, n ast.ExprNode) (more []*cond) {
	x, isBinary := n.(*ast.BinaryOperationExpr)
	if !isBinary || x.Op != opcode.LogicOr || s.implying || !harmless(n) {
		return nil
	}
	s.implying = true
	defer func() { s.implying = false }()
	var parts [][]*cond
	var walk func(ast.ExprNode) bool
	walk = func(n ast.ExprNode) bool {
		n = unparenthesized(n)
		if x, isBinary := n.(*ast.BinaryOperationExpr); isBinary && x.Op == opcode.LogicOr {
			return walk(x.L) && walk(x.R)
		}
		list, err := s.conjuncts(nil, n)
		parts = append(parts, list)
		return err == nil && len(parts) < 500
	}
	loose := s.loose
	complete := walk(x)
	if s.loose = loose; !complete {
		return nil
	}
	// The same condition in every part.
	for _, first := range parts[0] {
		text := s.canonical(first.node)
		if text == "" || len(first.keys) == 0 && first.sides[0] == nil {
			continue
		}
		everywhere := true
		for _, part := range parts[1:] {
			everywhere = everywhere && slices.ContainsFunc(part, func(c *cond) bool { return c.node != nil && s.canonical(c.node) == text })
		}
		if everywhere {
			more = append(more, first)
		}
	}
	// What the parts say about each table alone.
	for src := range s.block.sources {
		bit := uint64(1) << src
		if c.deps&^outerRef == bit {
			break // it is about one table anyway
		}
		if own := ownParts(parts, bit); own != nil {
			more = append(more, anyOf(own, bit))
		}
	}
	c.ranges(parts)
	c.parts = parts
	return more
}

// ownParts returns what each part of an OR says about one source alone, nil if one says nothing.
func ownParts(parts [][]*cond, bit uint64) (own [][]*cond) {
	for _, part := range parts {
		var mine []*cond
		for _, c := range part {
			if c.deps == bit {
				mine = append(mine, c)
			}
		}
		if mine == nil {
			return nil
		}
		own = append(own, mine)
	}
	return own
}

// anyOf is the condition that all of one of the parts is true, which are about one source.
func anyOf(parts [][]*cond, bit uint64) *cond {
	c := &cond{derived: true, parts: parts, expr: &expr{typ: truthType, src: -1, deps: bit, eval: func(e *env) (store.Value, error) {
		for _, part := range parts {
			if ok, err := allHold(part, e); ok || err != nil {
				return boolean(ok), err
			}
		}
		return boolean(false), nil
	}}}
	c.ranges(parts)
	return c
}

func unparenthesized(n ast.ExprNode) ast.ExprNode {
	for {
		p, is := n.(*ast.ParenthesesExpr)
		if !is {
			return n
		}
		n = p.Expr
	}
}

// ranges notes a column that every part limits.
func (c *cond) ranges(parts [][]*cond) {
	for _, first := range parts[0] {
		for _, k := range first.keys {
			if len(k.cols) != 1 || k.deps != 0 {
				continue
			}
			list := make([][]keyCond, len(parts))
			for i, part := range parts {
				for _, p := range part {
					for _, q := range p.keys {
						if q.src == k.src && len(q.cols) == 1 && q.cols[0] == k.cols[0] && q.deps == 0 && (q.op != opcode.EQ || len(q.vals) == 1) {
							list[i] = append(list[i], q)
						}
					}
				}
			}
			if !slices.ContainsFunc(list, func(l []keyCond) bool { return l == nil }) {
				c.either, c.col = list, place{k.src, k.cols[0]}
				return
			}
		}
	}
}

// equality returns a comparison that an index may help with.
func equality(op opcode.Op, l, r *expr) (*cond, error) {
	l, r, err := addressed(comparisonNames[op], l, r)
	if err != nil {
		return nil, err
	}
	l, r, err = aligned(op.String(), l, r)
	if err != nil {
		return nil, err
	}
	c := &cond{expr: compared(op, l, r)}
	if op == opcode.EQ {
		c.sides = [2]*expr{l, r}
	}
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
		return strings.TrimLeft(f.AsName.O, " ")
	}
	inner := f.Expr
	for p, is := inner.(*ast.ParenthesesExpr); is; p, is = inner.(*ast.ParenthesesExpr) {
		inner = p.Expr
	}
	if c, isColumn := inner.(*ast.ColumnNameExpr); isColumn {
		return c.Name.Name.O
	}
	text := withoutLastComment(strings.TrimSpace(f.OriginalText()))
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
	return writtenElement(text)
}

func (s *scope) selectList(fields []*ast.SelectField) error {
	b := s.block
	if s.clause, s.fields = "field list", fields; s.returns != "" {
		s.clause = "RETURNING"
	}
	for _, f := range fields {
		if f.WildCard == nil {
			s.loose = nil
			windows, aggregates := len(b.windows), len(b.aggs)
			e, err := s.compile(f.Expr)
			if err != nil {
				return err
			}
			name := fieldName(f)
			if e.src >= 0 && f.AsName.O == "" && b.sources[e.src].schema == "information_schema" && !b.sources[e.src].asWritten && !s.session.maria() {
				name = b.sources[e.src].cols[e.col].name // whatever case the statement uses
			}
			b.out = append(b.out, &output{expr: e, name: name, generated: e.src < 0 && f.AsName.O == "", text: s.canonical(f.Expr), loose: s.loose, window: len(b.windows) > windows, aggregates: len(b.aggs) > aggregates, skippable: e.src < 0 && skippable(f.Expr)})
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

// canonical is normalized with columns replaced by their positions, so that it
// does not matter how they are written.
func (s *scope) canonical(n ast.ExprNode) string {
	if text := normalized(n); strings.Contains(text, "SELECT") {
		return text // columns can belong to the subquery
	}
	for _, c := range columnsRead(n) {
		if src, col, err := s.find(c); err == nil && src >= 0 {
			defer func(before ast.ColumnName) { *c = before }(*c)
			c.Schema, c.Table, c.Name = ast.CIStr{}, ast.NewCIStr("source "+itoa(src)), ast.NewCIStr(itoa(col))
		}
	}
	return normalized(n)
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
		text := s.canonical(n)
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
	b, _, err := p.buildBlock(x, outer, nested)
	return b, err
}

// query plans a SELECT or a UNION.
func (p *planner) query(n ast.Node, outer *scope) (*block, error) {
	switch x := n.(type) {
	case *ast.SelectStmt:
		return p.selectBlock(x, outer)
	case *ast.SetOprStmt:
		return p.unionBlock(x, outer)
	}
	return nil, unsupported("this kind of query")
}

// buildBlock plans a SELECT. With unnest set, the plan covers all rows of the
// enclosing block at once: conditions "column = outer value" are left out, the
// result is grouped by those columns, and keys returns the outer values to look
// it up with. It is nil if the statement does not allow that.
func (p *planner) buildBlock(x *ast.SelectStmt, outer *scope, unnest unnesting) (_ *block, keys []*expr, err error) {
	if x.SelectIntoOpt != nil {
		return nil, nil, errMisplacedInto // see parseExport
	}
	deferJoin := p.deferJoin
	p.deferJoin = false
	existence := p.existence
	p.existence = false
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
			b.lock, b.guard = outer == nil, true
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
		if b.guard && x.LockInfo.LockType != ast.SelectLockForShareSkipLocked && b.stores(x.LockInfo.Tables) {
			p.exclusive = true
		}
	}
	if x.Where != nil {
		s.clause = "where clause"
		var err error
		if conds, err = s.conjuncts(conds, x.Where); err != nil {
			return nil, nil, err
		}
	}
	if conds = b.withoutNumbered(conds); b.numbers && unnest != nested {
		return nil, nil, nil
	}
	if unnest != nested {
		ok := false
		if conds, keys, ok = b.unnestConds(conds, unnest); !ok || keys == nil && outer.members == 0 {
			return nil, nil, nil
		}
	}
	b.scope, b.conds, b.planner = s, conds, p
	s.aggregates, s.windows = true, true
	fields := []*ast.SelectField{{WildCard: &ast.WildCardField{}}} // TABLE t
	if x.Fields != nil {
		fields = x.Fields.Fields
	}
	if x.GroupBy != nil {
		for _, item := range x.GroupBy.Items {
			s.groupTexts = append(s.groupTexts, s.canonical(item.Expr))
		}
	}
	var used [][]bool
	if existence && len(fields) == 1 && fields[0].WildCard != nil && x.GroupBy == nil && x.Having == nil {
		for _, src := range b.sources {
			used = append(used, slices.Clone(src.used))
		}
	}
	if err := s.selectList(fields); err != nil {
		return nil, nil, err
	}
	b.unread = existence
	for i := range used { // EXISTS (SELECT * ...) needs no column for that
		b.sources[i].used = used[i]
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
			b.texts = append(b.texts, s.canonical(item.Expr))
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
	having := s.loose
	implied := b.group == nil && len(b.aggs) == 0 // aggregate functions only in ORDER BY, if any
	var orderLoose [][]looseColumn
	if x.OrderBy != nil {
		s.clause = "order clause"
		s.windows = true
		for _, item := range x.OrderBy.Items {
			before := len(s.loose)
			e, err := s.byItem(item.Expr)
			if err != nil {
				return nil, nil, err
			}
			b.orderBy = append(b.orderBy, orderKey{e, item.Desc})
			if b.group != nil && slices.Contains(b.texts, s.canonical(item.Expr)) {
				s.loose = s.loose[:before]
			}
			orderLoose = append(orderLoose, slices.Clone(s.loose[before:]))
		}
		s.windows = false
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
					return nil, nil, mysql.NewError(3065, "Expression #"+itoa(i+1)+" of ORDER BY clause is not in SELECT list, references column '"+b.fullName(l)+
						"' which is not in SELECT list; this is incompatible with DISTINCT")
				}
			}
		}
	}
	if b.grouped {
		if fullGroupBy {
			var loose []looseColumn
			add := func(list []looseColumn, clause string) {
				for _, l := range list {
					l.clause = clause
					loose = append(loose, l)
				}
			}
			for i, o := range b.out {
				if !slices.Contains(b.group, o.expr) {
					add(o.loose, "#"+itoa(i+1)+" of SELECT list")
				}
			}
			add(having, "having clause")
			if (b.group != nil || len(b.aggs) == 0) && (outer == nil || x.Limit != nil) { // the order of one row or in a subquery does not matter
				for i, list := range orderLoose {
					add(list, "#"+itoa(i+1)+" of ORDER BY clause")
				}
			}
			if err := b.checkGrouping(loose); err != nil {
				return nil, nil, err
			}
		}
		if oneRow {
			b.anyRow = len(having) > 0 || slices.ContainsFunc(b.out, func(o *output) bool { return len(o.loose) > 0 })
			b.orderBy, b.distinct = nil, false
		}
	}
	s.clause, s.aggregates = "limit clause", false
	if err := s.limits(x.Limit); err != nil {
		return nil, nil, err
	}
	if unnest == matches { // the rows themselves count
		var compared []*expr
		for _, o := range b.out[:outer.members] {
			compared = append(compared, o.expr)
		}
		b.match = append(compared, b.match...)
		b.out, b.orderBy, b.distinct = nil, nil, false
		b.onlyExtreme(s)
	}
	if unnest != nested && (b.numbers || !b.selfContained() || unnest == matches && depsOf(b.match)&(outerRef|perRow) != 0) {
		return nil, nil, nil
	}
	if unnest != nested && !b.deep { // what referred to the enclosing row is now in keys and residual
		b.correlated, b.outerDeps, b.refs = false, 0, nil
	}
	for _, o := range b.out {
		o.field = b.fieldOf(o)
	}
	b.parallel, b.scripts = s.steady(x)
	b.parallel = b.parallel && !b.numbers
	if !b.grouped && b.windows == nil && b.having != nil {
		conds = append(conds, conditionsOf(b.having.areas)...)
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
	f := b.plainField(o)
	if !o.isVector() || b.scope == nil || b.scope.session.compat != store.MySQL97 {
		return f // older clients do not know the type
	}
	if f.Type, f.Decimal = mysql.MYSQL_TYPE_VECTOR, 31; o.src >= 0 {
		f.Flag |= mysql.BLOB_FLAG
	}
	f.Data = nil
	return seal(f)
}

func (b *block) plainField(o *output) *mysql.Field {
	if o.src >= 0 && b.sources[o.src].table != nil {
		return columnField(b.sources[o.src].table, o.col, o.name, o.typ)
	}
	return typeField(o.name, o.typ)
}

// join chooses the order of the sources and how each is read, and assigns
// every condition to the first point at which it can be checked.
func (b *block) join(conds []*cond, fixed bool) {
	for i := range b.sources {
		b.push(i, conds)
	}
	wanted := 0.0
	if b.limit != nil {
		wanted = 1000 // unless it is a constant
		if b.limit.known != nil && b.limit.known.IsInteger() {
			wanted = float64(b.limit.known.N)
		}
		if b.offset != nil && b.offset.known != nil && b.offset.known.IsInteger() {
			wanted += float64(b.offset.known.N)
		}
		wanted = max(wanted, 1)
	}
	conds = b.infer(b.joinSubqueries(conds, fixed, wanted))
	e := b.estimator(conds)
	b.planned = e
	b.estimate, b.cost = 1, 1
	if len(b.order) > 0 {
		plan := e.simple(fixed)
		b.rough = plan != nil && plan.rows > 1
		if plan == nil {
			plan = e.search(fixed, wanted)
		}
		if plan == nil { // no order lets every source see what it needs
			plan = e.search(true, wanted)
		}
		b.follow(e, plan)
		b.estimate, b.cost = e.result(plan.rows, wanted), plan.cost(1)
		if len(b.scripts) > 0 {
			b.cost += b.scriptCost(e, plan.rows)
		}
	}
	b.assign(conds, e.classes)
	for _, src := range b.sources {
		if src.once || src.whole != nil {
			for _, c := range src.matching() {
				c.early = !c.unsafe && (c.node == nil || harmless(c.node))
			}
		}
	}
	if !b.grouped && b.windows == nil {
		for _, o := range b.out {
			b.nested = b.nested || o.deps&perRow != 0
		}
	}
	b.sorted = b.orderBy == nil
	if len(b.order) == 0 {
		return
	}
	first := b.sources[b.order[0]]
	for i, src := range b.sources {
		if src.table != nil && src.path != nil {
			src.path.finish(src, i, b.locking)
			if src.whole != nil {
				src.whole.finish(src, i, b.locking)
			}
			if src.lookup != nil {
				src.lookup.finish(src, i, b.locking)
			}
		}
	}
	if first.table == nil {
		return
	}
	if !b.grouped && b.windows == nil && b.orderBy != nil {
		b.sorted, b.reverse = b.pathOrder(first.path, b.order[0])
	}
	b.nearest, b.closest = b.findNearest(), b.findClosest()
	b.extreme = len(b.sources) == 1 && len(b.order) == 1 && len(b.late) == 0 && b.group == nil && len(b.aggs) > 0 && b.windows == nil && b.isExtreme(first)
	b.counted = len(b.sources) == 1 && len(b.late) == 0 && b.group == nil && len(b.aggs) > 0 && first.table.Counting == store.Counted &&
		!b.anyRow && !b.locking && len(first.where) == 0 && !slices.ContainsFunc(b.aggs, func(a *aggregate) bool { return !a.countsAll() })
}

// expected returns how many rows the block should return. For a table that is
// read alone this takes its conditions into account only now, because most such
// statements do not need to know.
func (b *block) expected() float64 {
	if b.rough {
		b.rough = false
		b.estimate = min(b.estimate, b.planned.result(b.planned.size(b.order[0]), 0))
	}
	return b.estimate
}

// follow makes p the plan of the block.
func (b *block) follow(e *estimator, p *partial) {
	order := make([]int, 0, len(b.order))
	for at := p; at != nil; at = at.before {
		order = append(order, at.last)
		src, a := b.sources[at.last], at.access
		src.expected, src.perLoop, src.cost, src.total = at.rows, a.read, a.setup, at.cost(1)
		if !a.once {
			src.cost = a.each
		}
		if src.table != nil {
			src.path = a.path
		}
		if at.before != nil {
			src.before = at.before.rows
		}
		if src.once = at.before != nil && a.once; !src.once || at.before == nil {
			if at.before == nil || a.whole == nil {
				continue
			}
			src.whole, src.each, src.setup = a.whole.path, a.each, a.whole.setup
			if e.spread() && src.setup > ParallelCost {
				src.each /= lookupSpeedup
			}
		}
		if l := a.lookup; src.once && a.hashed && l != nil && a.setup > worthWaiting && !e.locking {
			src.lookup, src.each, src.setup = l.path, l.each, a.setup
		}
		list := e.conds
		if src.left {
			list = src.on
		}
		for _, c := range list {
			if inner, outer, ok := c.ends(at.last, at.before.bound); ok {
				src.hash = append(src.hash, hashKey{inner, outer})
			}
		}
	}
	slices.Reverse(order)
	b.order = order
}

// assign has every condition checked at the first point where that is possible.
// Of columns that are all equal, it is enough to compare one with another.
func (b *block) assign(conds []*cond, classes []int) {
	at := make([]int, len(conds)) // position in the order
	type pair struct{ class, at int }
	done := map[pair]bool{}
	for i, c := range conds {
		at[i] = -1
		for pos, n := range b.order {
			if c.deps&(1<<n) != 0 {
				at[i] = pos
			}
		}
	}
	for i, c := range conds {
		switch {
		case c.expr == nil || c.hint:
		case c.deps&perRow != 0:
			if src := b.fewest(c, at[i]); src != nil {
				src.nested = append(src.nested, c)
			} else {
				b.late = append(b.late, c)
			}
		case at[i] < 0:
			b.always = append(b.always, c)
		default:
			if classes[i] > 0 {
				p := pair{classes[i], at[i]}
				if done[p] {
					continue
				}
				done[p] = true
			}
			src := b.sources[b.order[at[i]]]
			src.where = append(src.where, c)
		}
	}
}

// fewest returns the source after which to check a condition with a subquery, which can be
// checked from a position on: where there are the fewest rows. It returns nil if that is at
// the end.
func (b *block) fewest(c *cond, from int) *source {
	if from < 0 || c.node == nil || !skippable(c.node) {
		return nil
	}
	var best *source
	last := len(b.order) - 1
	for _, n := range b.order[from:last] {
		if src := b.sources[n]; src.expected > 0 && (best == nil || src.expected < best.expected) {
			best = src
		}
	}
	if best == nil || best.expected > b.sources[b.order[last]].expected {
		return nil
	}
	return best
}

// hashable reports whether equal values of the two types have equal hash keys.
func hashable(a, b typ) bool {
	exact := func(t typ) bool { return t.isInteger() || t.kind == store.Decimal }
	return exact(a) && exact(b) || a.kind == b.kind && a.coll == b.coll && (a.isText() || a.isTime() || a.kind == store.Time)
}

// pathOrder reports whether reading the first source along p yields the order
// that ORDER BY asks for, possibly backwards.
func (b *block) pathOrder(p *path, src int) (sorted, reverse bool) {
	if p.search != nil {
		return b.ordersBySearch(p), false
	}
	if p.lists || p.area != nil || p.any != nil || b.sources[src].table.IsPast() {
		return false, false
	}
	isFixed := func(c int) bool { return slices.Contains(p.columns[:p.eqCols], c) }
	at := p.eqCols
	directed := false
	for i, k := range b.orderBy {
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
			// No two rows of this source are equal so far, but each may meet several of others.
			own := !slices.ContainsFunc(b.orderBy[i:], func(o orderKey) bool { return o.src != src })
			return p.total && own, reverse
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
	if b.numbers || p.search != nil || p.area != nil || p.any != nil || p.lists || src.table.IsPast() || !p.exact || p.eqCols == len(p.columns) || p.index.Prefix(p.eqCols) > 0 {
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

// stores reports whether b reads stored tables in FROM, itself or through views.
// If of is not empty, only the tables that it names count.
func (b *block) stores(of []*ast.TableName) bool {
	return slices.ContainsFunc(b.sources, func(src *source) bool {
		if src.joined {
			return src.derived.stores(of)
		}
		if len(of) > 0 && !slices.ContainsFunc(of, func(n *ast.TableName) bool { return strings.EqualFold(n.Name.O, src.alias) }) {
			return false
		}
		return src.table != nil && !src.table.Temporary || src.view != nil && src.derived.stores(nil)
	})
}
