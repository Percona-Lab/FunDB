package sql

import (
	"cmp"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/format"
	"github.com/pingcap/tidb/pkg/parser/opcode"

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
	// extreme tells that the first row read answers MIN or MAX.
	extreme bool
}

type output struct {
	*expr
	name  string
	field *mysql.Field
	text  string        // of the expression, unless it is a plain column
	loose []looseColumn // columns used outside aggregate functions
}

type orderKey struct {
	*expr
	desc bool
}

type sourceColumn struct {
	typ
	name   string
	hidden bool
}

// source is a table or derived table in FROM.
type source struct {
	alias, schema string
	table         *store.Table // nil: derived
	derived       *block
	virtual       func(*execution, []bool) ([]store.Row, error) // computed rows; only the columns marked are needed
	merged        []string                                      // columns that USING equates with those of an earlier source
	qualified     bool                                          // columns are found only by "alias.name"
	cols          []sourceColumn
	used          []bool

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
		return t, nil
	}
	return nil, mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, n.Name.O)
}

func (s *scope) addSource(n *ast.TableSource) error {
	src := &source{alias: n.AsName.O}
	switch x := n.Source.(type) {
	case *ast.TableName:
		if schema := cmp.Or(x.Schema.O, s.schema); strings.EqualFold(schema, "information_schema") {
			v, err := s.informationSchema(x.Name.O)
			if err != nil {
				return err
			}
			src.schema, src.virtual, src.cols = "information_schema", v.rows, v.cols
			src.alias = cmp.Or(src.alias, x.Name.O)
			break
		}
		t, err := s.resolve(x)
		if err != nil {
			return err
		}
		if src.alias == "" {
			src.alias = x.Name.O
		}
		src.table, src.schema = t, t.Schema
		for _, c := range t.Columns {
			src.cols = append(src.cols, sourceColumn{columnType(c), c.Name, c.Hidden})
		}
	case *ast.SelectStmt, *ast.SetOprStmt:
		if n.Lateral || len(n.ColumnNames) > 0 {
			return unsupported("LATERAL and column lists of derived tables")
		}
		d, err := s.query(x, nil)
		if err != nil {
			return err
		}
		src.derived = d
		for _, o := range d.out {
			if src.column(o.name) >= 0 {
				return mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, o.name)
			}
			src.cols = append(src.cols, sourceColumn{typ: o.typ, name: o.name})
		}
	default:
		return unsupported("this kind of table")
	}
	for _, o := range s.block.sources {
		if o.alias == src.alias && o.schema == src.schema {
			return mysql.NewDefaultError(mysql.ER_NONUNIQ_TABLE, src.alias)
		}
	}
	if len(s.block.sources) == maxSources {
		return mysql.NewDefaultError(mysql.ER_TOO_MANY_TABLES, maxSources)
	}
	src.used = make([]bool, len(src.cols))
	s.block.order = append(s.block.order, len(s.block.sources))
	s.block.sources = append(s.block.sources, src)
	return nil
}

// from adds the sources of a FROM clause and returns the conditions of its
// inner joins. fixed reports that the sources must be joined in b.order.
func (s *scope) from(n ast.ResultSetNode) (conds []*cond, fixed bool, err error) {
	if src, single := n.(*ast.TableSource); single {
		return nil, false, s.addSource(src)
	}
	j, isJoin := n.(*ast.Join)
	switch {
	case !isJoin:
		return nil, false, unsupported("this kind of table")
	case j.Right == nil:
		return s.from(j.Left)
	case j.NaturalJoin || len(j.Using) > 0 && j.Tp == ast.RightJoin:
		return nil, false, unsupported("NATURAL JOIN, and RIGHT JOIN with USING")
	}
	conds, fixed, err = s.from(j.Left)
	if err != nil {
		return nil, false, err
	}
	if len(j.Using) > 0 {
		right, single := j.Right.(*ast.TableSource)
		if !single {
			return nil, false, unsupported("USING with several tables on the right side")
		}
		on, columns, err := s.using(j.Using, right)
		if err != nil {
			return nil, false, err
		}
		joined := *j
		joined.On, joined.Using, joined.Left = &ast.OnCondition{Expr: on}, nil, nil
		j = &joined
		defer func() {
			if err == nil {
				s.block.sources[len(s.block.sources)-1].merged = columns
			}
		}()
	}
	if j.Tp == ast.CrossJoin || j.StraightJoin {
		c, f, err := s.from(j.Right)
		if err != nil {
			return nil, false, err
		}
		conds, fixed = append(conds, c...), fixed || f || j.StraightJoin
		if j.On != nil {
			s.clause = "on clause"
			if conds, err = s.conjuncts(conds, j.On.Expr); err != nil {
				return nil, false, err
			}
		}
		return conds, fixed, nil
	}
	b := s.block
	if _, single := j.Right.(*ast.TableSource); !single || j.Tp == ast.RightJoin && len(b.sources) != 1 {
		return nil, false, unsupported("outer joins with several tables on the optional side")
	}
	if _, _, err = s.from(j.Right); err != nil {
		return nil, false, err
	}
	optional := b.sources[len(b.sources)-1]
	if j.Tp == ast.RightJoin {
		optional = b.sources[0]
		slices.Reverse(b.order)
	}
	s.clause = "on clause"
	optional.on, err = s.conjuncts(nil, j.On.Expr)
	optional.left = true
	return conds, true, err
}

// using turns USING into a condition. merged are the columns that the result of
// the join has only once.
func (s *scope) using(cols []*ast.ColumnName, right *ast.TableSource) (on ast.ExprNode, merged []string, err error) {
	alias := right.AsName
	if n, isTable := right.Source.(*ast.TableName); isTable && alias.O == "" {
		alias = n.Name
	}
	s.clause = "from clause"
	for _, c := range cols {
		src, _, err := s.find(c)
		if err != nil {
			return nil, nil, err
		}
		if src < 0 {
			return nil, nil, s.unknown(c.OrigColName())
		}
		eq := &ast.BinaryOperationExpr{Op: opcode.EQ,
			L: &ast.ColumnNameExpr{Name: &ast.ColumnName{Table: ast.NewCIStr(s.block.sources[src].alias), Name: c.Name}},
			R: &ast.ColumnNameExpr{Name: &ast.ColumnName{Table: alias, Name: c.Name}}}
		if merged = append(merged, c.Name.L); on == nil {
			on = eq
		} else {
			on = &ast.BinaryOperationExpr{Op: opcode.LogicAnd, L: on, R: eq}
		}
	}
	return on, merged, nil
}

// conjuncts splits a condition at its ANDs and appends the parts to list.
func (s *scope) conjuncts(list []*cond, n ast.ExprNode) ([]*cond, error) {
	add := func(op opcode.Op, l, r *expr) error {
		l, r, err := aligned(op.String(), l, r)
		if err != nil {
			return err
		}
		c := &cond{expr: compared(op, l, r)}
		if flipped, isKey := mirrored[op]; isKey {
			c.key(op, []*expr{l}, [][]*expr{{r}})
			c.key(flipped, []*expr{r}, [][]*expr{{l}})
		}
		list = append(list, c)
		return nil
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
		if err := add(opcode.GE, v[0], v[1]); err != nil {
			return nil, err
		}
		return list, add(opcode.LE, v[0], v[2])
	case *ast.PatternInExpr:
		if x.Not || x.Sel != nil {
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
	return strings.TrimSpace(f.Text())
}

func (s *scope) selectList(fields []*ast.SelectField) error {
	b := s.block
	s.clause = "field list"
	for _, f := range fields {
		if f.WildCard == nil {
			s.loose = nil
			e, err := s.compile(f.Expr)
			if err != nil {
				return err
			}
			name := fieldName(f)
			if e.src >= 0 && f.AsName.O == "" && b.sources[e.src].schema == "information_schema" {
				name = b.sources[e.src].cols[e.col].name // whatever case the statement uses
			}
			b.out = append(b.out, &output{expr: e, name: name, text: normalized(f.Expr), loose: s.loose})
			continue
		}
		if len(b.sources) == 0 {
			return mysql.NewDefaultError(mysql.ER_NO_TABLES_USED)
		}
		found := false
		expand := func(i int, src *source, wanted func(name string) bool) {
			for c, col := range src.cols {
				if col.hidden || !wanted(strings.ToLower(col.name)) {
					continue
				}
				t := col.typ
				t.notNull = t.notNull && !src.left
				src.used[c] = true
				b.out = append(b.out, &output{name: col.name, loose: []looseColumn{{i, c, src.alias + "." + col.name}}, expr: &expr{
					typ: t, deps: 1 << i, src: i, col: c, eval: func(e *env) (store.Value, error) {
						if r := e.rows[i]; r != nil {
							return r[c], nil
						}
						return store.Value{}, nil
					}}})
			}
		}
		var merged []string // columns named in USING come first, and once
		if f.WildCard.Table.O == "" {
			for _, src := range b.sources {
				merged = append(merged, src.merged...)
			}
		}
		if len(merged) > 0 {
			expand(0, b.sources[0], func(name string) bool { return slices.Contains(merged, name) })
		}
		for i, src := range b.sources {
			if q := f.WildCard.Table.O; q != "" && q != src.alias || f.WildCard.Schema.O != "" && f.WildCard.Schema.O != src.schema {
				continue
			}
			found = true
			expand(i, src, func(name string) bool {
				return !slices.Contains(src.merged, name) && !(i == 0 && slices.Contains(merged, name))
			})
		}
		if !found {
			return mysql.NewDefaultError(mysql.ER_BAD_TABLE_ERROR, f.WildCard.Table.O)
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
	b, _, err := p.buildBlock(x, outer, false)
	return b, err
}

// query plans a SELECT or a UNION.
func (p *planner) query(n ast.Node, outer *scope) (*block, error) {
	switch x := n.(type) {
	case *ast.SelectStmt:
		return p.selectBlock(x, outer)
	case *ast.SetOprStmt:
		return p.unionBlock(x)
	}
	return nil, unsupported("this kind of query")
}

// buildBlock plans a SELECT. With unnest set, the plan covers all rows of the
// enclosing block at once: conditions "column = outer value" are left out, the
// result is grouped by those columns, and keys returns the outer values to look
// it up with. It is nil if the statement does not allow that.
func (p *planner) buildBlock(x *ast.SelectStmt, outer *scope, unnest bool) (_ *block, keys []*expr, err error) {
	switch {
	case x.Kind != ast.SelectStmtKindSelect || x.With != nil || x.SelectIntoOpt != nil:
		return nil, nil, unsupported("this form of SELECT")
	case len(x.WindowSpecs) > 0:
		return nil, nil, unsupported("window functions")
	}
	b := &block{distinct: x.Distinct, calc: x.SelectStmtOpts != nil && x.SelectStmtOpts.CalcFoundRows}
	fullGroupBy := p.session.modes.fullGroupBy
	s := &scope{planner: p, block: b, outer: outer}
	if x.LockInfo != nil {
		switch x.LockInfo.LockType {
		case ast.SelectLockNone:
		case ast.SelectLockForUpdateSkipLocked, ast.SelectLockForShareSkipLocked:
			return nil, nil, unsupported("SKIP LOCKED")
		case ast.SelectLockForUpdate, ast.SelectLockForUpdateNoWait:
			// Subqueries can run in parallel, but a transaction can wait for
			// only one lock.
			b.lock = outer == nil
			b.nowait = x.LockInfo.LockType == ast.SelectLockForUpdateNoWait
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
	s.aggregates = true
	if err := s.selectList(x.Fields.Fields); err != nil {
		return nil, nil, err
	}
	s.aliases = b.out
	if x.GroupBy != nil {
		if x.GroupBy.Rollup {
			return nil, nil, unsupported("ROLLUP")
		}
		s.clause, s.aggregates = "group statement", false
		for _, item := range x.GroupBy.Items {
			e, err := s.byItem(item.Expr)
			if err != nil {
				return nil, nil, err
			}
			b.group = append(b.group, e)
		}
		s.aggregates = true
	}
	s.loose, s.aliasFirst = nil, true
	if x.Having != nil {
		s.clause = "having clause"
		var err error
		if b.having, err = s.compile(x.Having.Expr); err != nil {
			return nil, nil, err
		}
	}
	b.grouped = b.group != nil || len(b.aggs) > 0
	oneRow := b.grouped && b.group == nil
	if x.OrderBy != nil {
		s.clause = "order clause"
		having := s.loose
		for _, item := range x.OrderBy.Items {
			e, err := s.byItem(item.Expr)
			if err != nil {
				return nil, nil, err
			}
			b.orderBy = append(b.orderBy, orderKey{e, item.Desc})
			if b.distinct && fullGroupBy && !slices.ContainsFunc(b.out, func(o *output) bool {
				return o.expr == e || e.src >= 0 && o.src == e.src && o.col == e.col
			}) {
				return nil, nil, unsupported("ORDER BY columns that SELECT DISTINCT does not return")
			}
		}
		if oneRow {
			s.loose = having // the order does not matter then
		}
	}
	if len(b.aggs) > 0 && !b.grouped { // only in ORDER BY
		return nil, nil, unsupported("aggregate functions in ORDER BY only")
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
	b.join(conds, fixed)
	for _, o := range b.out {
		o.field = b.fieldOf(o)
	}
	return b, keys, nil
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
	known := func(e *expr) bool { return sourcesOnly(e.deps) == 0 || e.src >= 0 && fixed[column{e.src, e.col}] }
	for changed := true; changed; {
		before := len(fixed)
		for _, k := range keys { // a column equal to a fixed value is fixed
			if k.op == opcode.EQ && len(k.cols) == 1 && len(k.vals) == 1 && known(k.vals[0][0]) {
				fixed[column{k.src, k.cols[0]}] = true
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
	if d == nil || !d.grouped {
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
	all := conds
	bound := uint64(0)
	order := make([]int, 0, len(b.sources))
	remaining := slices.Clone(b.order)
	for len(remaining) > 0 {
		best := 0
		var chosen *path
		for i, n := range remaining {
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
		src.once = len(order) > 0 && (src.table == nil || chosen.deps == 0)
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
	if !b.grouped {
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
	if !b.grouped && b.orderBy != nil {
		b.sorted, b.reverse = b.pathOrder(first.path, order[0])
	}
	b.extreme = len(b.sources) == 1 && len(b.late) == 0 && b.group == nil && len(b.aggs) > 0 && b.isExtreme(first)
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
