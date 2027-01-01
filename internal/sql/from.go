package sql

import (
	"cmp"
	"regexp"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// place is a column of a source.
type place struct{ src, col int }

// operand is a table or join in FROM.
type operand struct {
	conds []*cond // of its inner joins
	times []*cond // of FOR SYSTEM_TIME
	fixed bool    // the sources must be joined in the order of block.order
	cols  []place // what * stands for, and where names without a table are found
	low   int     // its first source
}

// from adds the sources of a FROM clause and returns the conditions of its
// inner joins. fixed reports that the sources must be joined in b.order.
func (s *scope) from(n ast.ResultSetNode) (conds []*cond, fixed bool, err error) {
	op, err := s.operand(n)
	if err != nil {
		return nil, false, err
	}
	s.visible, s.low = op.cols, 0
	return append(op.conds, op.times...), op.fixed, nil
}

// tables counts the tables that n joins.
func tables(n ast.ResultSetNode) int {
	switch x := n.(type) {
	case *ast.Join:
		if x.Right == nil {
			return tables(x.Left)
		}
		return tables(x.Left) + tables(x.Right)
	case *ast.TableSource:
		if inner, isJoin := x.Source.(*ast.Join); isJoin {
			return tables(inner)
		}
	}
	return 1
}

func (s *scope) operand(n ast.ResultSetNode) (*operand, error) {
	b := s.block
	switch x := n.(type) {
	case *ast.TableSource:
		if inner, isJoin := x.Source.(*ast.Join); isJoin {
			return s.operand(inner)
		}
		if name, isName := x.Source.(*ast.TableName); isName && s.changing != "" && s.outer == nil && s.cte(name) == nil {
			if t, err := s.resolve(name); err == nil && s.joinsTables(t, 0) {
				if op, err := s.joinView(cmp.Or(x.AsName.O, name.Name.O), t); op != nil || err != nil {
					return op, err
				}
			}
		}
		op := &operand{low: len(b.sources)}
		if err := s.addSource(x); err != nil {
			return nil, err
		}
		if src := b.sources[op.low]; src.times != nil {
			times, err := s.readPast(src, src.table, src.times)
			if err != nil {
				return nil, err
			}
			op.times = times
		}
		for c := range b.sources[op.low].cols {
			op.cols = append(op.cols, place{op.low, c})
		}
		return op, nil
	case *ast.Join:
		if x.Right == nil {
			return s.operand(x.Left)
		}
		return s.joinOperands(x)
	}
	return nil, unsupported("this kind of table")
}

// one compiles the optional side of an outer join, which has to be one source.
func (s *scope) one(n ast.ResultSetNode) (*operand, error) {
	if tables(n) > 1 {
		return s.nested(n)
	}
	return s.operand(n)
}

func (s *scope) joinOperands(x *ast.Join) (*operand, error) {
	b := s.block
	if x.Tp == ast.FullJoin {
		return nil, syntaxError("FULL OUTER JOIN, which MySQL does not have")
	}
	if x.Tp == ast.RightJoin {
		if t, isSource := x.Left.(*ast.TableSource); isSource {
			if _, _, isTable := jsonTableCall(t.Source); isTable { // it may read what is on the right
				turned := *x
				turned.Left, turned.Right, turned.Tp = x.Right, x.Left, ast.LeftJoin
				op, err := s.joinOperands(&turned)
				if err == nil && x.Using == nil && !x.NaturalJoin {
					last := len(b.sources) - 1
					at := slices.IndexFunc(op.cols, func(p place) bool { return p.src == last })
					op.cols = append(slices.Clone(op.cols[at:]), op.cols[:at]...)
				}
				return op, err
			}
		}
	}
	at := len(b.order)
	read, readRight := s.operand, s.operand
	switch x.Tp {
	case ast.RightJoin:
		read = s.one
	case ast.LeftJoin:
		readRight = s.one
	}
	left, err := read(x.Left)
	if err != nil {
		return nil, err
	}
	s.visible = left.cols // for LATERAL
	right, err := readRight(x.Right)
	if err != nil {
		return nil, err
	}
	conds, times := append(left.conds, right.conds...), []*cond(nil)
	switch x.Tp {
	case ast.LeftJoin:
		conds, times = append(conds, left.times...), right.times
	case ast.RightJoin:
		conds, times = append(conds, right.times...), left.times
	default:
		conds = append(append(conds, left.times...), right.times...)
	}
	op := &operand{conds: conds, fixed: left.fixed || right.fixed || x.StraightJoin, low: left.low}
	var on []*cond
	op.cols = append(slices.Clone(left.cols), right.cols...)
	s.visible, s.low = op.cols, op.low
	if x.On != nil {
		s.clause = "on clause"
		if on, err = s.conjuncts(nil, x.On.Expr); err != nil {
			return nil, err
		}
	}
	if x.NaturalJoin || len(x.Using) > 0 {
		if on, err = s.using(x, op, left.cols, right.cols); err != nil {
			return nil, err
		}
	}
	var optional *source
	switch x.Tp {
	case ast.LeftJoin:
		optional = b.sources[right.low]
	case ast.RightJoin:
		optional = b.sources[left.low]
		for _, src := range b.sources[right.low:] {
			if src.lateral&(1<<left.low) != 0 {
				return nil, mysql.NewError(3668, "INNER or LEFT JOIN must be used for LATERAL references made by '"+src.alias+"'")
			}
		}
		n := b.order[at]
		b.order = append(slices.Delete(b.order, at, at+1), n)
	default:
		op.conds = append(op.conds, on...)
		return op, nil
	}
	optional.left, optional.on = true, append(on, times...)
	return op, nil
}

// using joins by the columns that both sides have, or those listed. The result
// has each of them once, before all others.
func (s *scope) using(x *ast.Join, op *operand, left, right []place) (on []*cond, err error) {
	s.clause = "from clause"
	b := s.block
	name := func(p place) string { return strings.ToLower(b.sources[p.src].cols[p.col].name) }
	find := func(list []place, n string) (at int, err error) {
		at = -1
		for i, p := range list {
			if name(p) == n && !b.sources[p.src].cols[p.col].hidden {
				if at >= 0 {
					return -1, mysql.NewDefaultError(mysql.ER_NON_UNIQ_ERROR, n, s.clause)
				}
				at = i
			}
		}
		return at, nil
	}
	wanted := map[string]bool{}
	for _, c := range x.Using {
		l, err := find(left, c.Name.L)
		if err != nil {
			return nil, err
		}
		r, err := find(right, c.Name.L)
		if err != nil {
			return nil, err
		}
		if l < 0 || r < 0 {
			return nil, s.unknown(c.Name.O)
		}
		wanted[c.Name.L] = true
	}
	var common, rest []place
	taken := map[place]bool{}
	for _, l := range left {
		n := name(l)
		if b.sources[l.src].cols[l.col].hidden || len(x.Using) > 0 && !wanted[n] || x.NaturalJoin && b.sources[l.src].cols[l.col].invisible {
			continue
		}
		i, err := find(right, n)
		if err != nil {
			return nil, err
		}
		if i < 0 || x.NaturalJoin && b.sources[right[i].src].cols[right[i].col].invisible {
			continue
		}
		if _, err = find(left, n); err != nil {
			return nil, err
		}
		r := right[i]
		for _, p := range []place{l, r} {
			if err := b.sources[p.src].cols[p.col].secret; err != nil {
				return nil, err
			}
		}
		c, err := equality(opcode.EQ, s.use(l), s.use(r))
		if err != nil {
			return nil, err
		}
		on = append(on, c)
		if taken[l], taken[r] = true, true; x.Tp == ast.RightJoin {
			common = append(common, r)
		} else {
			common = append(common, l)
		}
	}
	if x.Tp == ast.RightJoin { // which is a left join the other way round
		op.cols = append(slices.Clone(right), left...)
	}
	for _, p := range op.cols {
		if !taken[p] {
			rest = append(rest, p)
		}
	}
	op.cols = append(common, rest...)
	return on, nil
}

// use returns a column of this block.
func (s *scope) use(p place) *expr {
	src := s.block.sources[p.src]
	if e := src.cols[p.col].computed; e != nil {
		own := *e
		own.src = -1
		return &own
	}
	src.used[p.col] = true
	t := src.cols[p.col].typ
	t.notNull = t.notNull && !src.left
	name := ""
	if src.table != nil {
		name = src.table.Columns[p.col].Name
	}
	if src.table != nil && src.table.Columns[p.col].Type == store.TimestampType {
		return &expr{typ: t, name: name, deps: 1 << p.src, src: p.src, col: p.col, eval: func(e *env) (store.Value, error) {
			if r := e.rows[p.src]; r != nil {
				if e.execution == nil {
					return r[p.col], nil
				}
				return e.session.local(r[p.col]), nil
			}
			return store.Value{}, nil
		}}
	}
	return &expr{typ: t, name: name, deps: 1 << p.src, src: p.src, col: p.col, eval: func(e *env) (store.Value, error) {
		if r := e.rows[p.src]; r != nil {
			return r[p.col], nil
		}
		return store.Value{}, nil
	}}
}

// nested compiles a join as a single source, whose columns keep the names of
// their tables.
func (s *scope) nested(n ast.ResultSetNode) (*operand, error) {
	in := &scope{planner: s.planner, block: &block{locking: s.block.locking}, outer: s.outer, clause: s.clause}
	inner, err := in.operand(n)
	if err != nil {
		return nil, err
	}
	b := in.block
	src := &source{joined: true, derived: b, outside: b.correlated}
	at := map[place]int{}
	for i, from := range b.sources {
		for c, col := range from.cols {
			at[place{i, c}] = len(src.cols)
			e := in.use(place{i, c})
			b.out = append(b.out, &output{expr: e, name: col.name})
			if col.alias == "" {
				col.alias, col.schema = from.alias, from.schema
			}
			col.typ = e.typ
			src.cols = append(src.cols, col)
		}
	}
	b.planner = s.planner
	b.pending = func(more []*cond) { b.join(append(append(inner.conds, inner.times...), more...), inner.fixed) }
	op := &operand{low: len(s.block.sources)}
	for _, p := range inner.cols {
		op.cols = append(op.cols, place{op.low, at[p]})
	}
	s.contains(b)
	return op, s.append(src)
}

// inherit notes that b reads the same enclosing blocks as from, a part of it.
func (b *block) inherit(from *block) {
	b.correlated, b.deep = true, b.deep || from.deep
	b.outerDeps |= from.outerDeps
	b.refs = append(b.refs, from.refs...)
}

// contains notes that b, a part of FROM, may read enclosing blocks.
func (s *scope) contains(b *block) {
	if b.correlated {
		s.block.inherit(b)
	}
}

func (s *scope) append(src *source) error {
	for _, o := range s.block.sources[s.bottom:] {
		if !src.joined && !o.joined && o.alias == src.alias && o.schema == src.schema {
			return mysql.NewDefaultError(mysql.ER_NONUNIQ_TABLE, src.alias)
		}
	}
	if len(s.block.sources) == maxSources {
		return mysql.NewDefaultError(mysql.ER_TOO_MANY_TABLES, maxSources)
	}
	if src.used == nil {
		src.used = make([]bool, len(src.cols))
	}
	s.block.order = append(s.block.order, len(s.block.sources))
	s.block.sources = append(s.block.sources, src)
	return nil
}

// checkHints returns an error if a table lacks an index that USE INDEX and the
// like name. MySQL accepts the beginning of a name too.
func checkHints(hints []*ast.IndexHint, t *store.Table, alias string) error {
	for _, h := range hints {
		for _, name := range h.IndexNames {
			begins := func(index string) bool { return strings.HasPrefix(strings.ToLower(index), name.L) }
			if t.View != nil || !(begins("PRIMARY") && !t.Columns[t.PrimaryKey[0]].Hidden) &&
				!slices.ContainsFunc(slices.Concat(t.Indexes, t.FullText), func(i *store.Index) bool { return begins(i.Name) }) {
				return mysql.NewDefaultError(mysql.ER_KEY_DOES_NOT_EXITS, name.O, alias)
			}
		}
	}
	return nil
}

// changeRights are the privileges for tables that a statement changes.
var changeRights = map[string]store.Privilege{"INSERT": store.Insert, "UPDATE": store.Update, "DELETE": store.Delete}

var settingTable = regexp.MustCompile("^(global|session)_(status|variables)$")

func (s *scope) addSource(n *ast.TableSource) (err error) {
	alias, times, err := aliasTimes(n.AsName.O)
	if err != nil {
		return err
	}
	src := &source{alias: alias}
	if x, isTable := n.Source.(*ast.TableName); isTable && x.AsOf != nil {
		if times, err = timesOf(x.AsOf.TsExpr); err != nil {
			return err
		}
	}
	if times != nil {
		defer func(before *timeRange) {
			if s.times = before; err == nil && !times.used && src.table == nil {
				err = notVersioned(src.alias)
			}
		}(s.times)
		s.times = times
	}
	switch x := n.Source.(type) {
	case *ast.TableName:
		src.alias = cmp.Or(src.alias, x.Name.O)
		if c := s.cte(x); c != nil {
			if times != nil {
				return s.addPastCTE(src, c)
			}
			return s.addCTE(src, c)
		}
		if schema := cmp.Or(x.Schema.O, s.schema); strings.EqualFold(schema, "information_schema") {
			v, err := s.informationSchema(x.Name.O)
			if err != nil {
				return err
			}
			if s.changing != "" && s.outer == nil {
				return s.access.deniedSchema("information_schema")
			}
			src.schema, src.virtual, src.some, src.cols, s.volatile = "information_schema", v.rows, v.some, v.cols, true
			src.asWritten = strings.HasPrefix(x.Name.L, "role_") || strings.HasSuffix(x.Name.L, "able_roles") || x.Name.L == "enabled_roles"
			break
		} else if name := strings.ToLower(x.Name.O); strings.EqualFold(schema, "performance_schema") && s.changing == "" && settingTable.MatchString(name) {
			v := s.session.settingRows(name, false)
			src.schema, src.virtual, src.cols, s.volatile = "performance_schema", v.rows, v.cols, true
			break
		} else if v, err := s.session.performanceTable(schema, name); err != nil {
			return err
		} else if v != nil && s.changing == "" {
			src.schema, src.virtual, src.cols, s.volatile = "performance_schema", v.rows, v.cols, true
			break
		} else if v := s.accountTable(schema, x.Name.O); v != nil {
			g := s.access.guard("mysql", strings.ToLower(x.Name.O), nil)
			if err := g.need(store.Select); err != nil {
				return err
			}
			src.schema, src.virtual, src.cols = "mysql", v.rows, v.cols
			src.protect(g)
			break
		}
		reads := s.changing == "" || s.outer != nil
		t, err := s.resolve(x)
		if err != nil && reads {
			if rows, cols := numberTable(x.Name.O); rows != nil {
				src.schema, src.virtual, src.cols = cmp.Or(x.Schema.O, s.schema), rows, cols
				break
			}
		}
		if err != nil {
			want := store.Select
			if !reads {
				want = changeRights[s.changing]
			}
			return cmp.Or(s.may(x, want), err)
		}
		g := s.access.guard(t.Schema, t.Name, t)
		if reads {
			if err := g.need(store.Select); err != nil {
				return err
			}
		}
		src.schema, src.hints = t.Schema, x.IndexHints
		if err := checkHints(x.IndexHints, t, src.alias); err != nil {
			return err
		}
		if t.Partitioning == nil && len(x.PartitionNames) > 0 {
			return errPartitionClause()
		}
		if t.View != nil && s.changing != "" && s.outer == nil {
			conds, err := s.base(src, t, 0)
			if err == nil && (s.changing != "INSERT" || !src.twice) {
				s.viewConds = append(s.viewConds, conds...)
				break
			}
			var my *mysql.MyError
			if asMySQL(err, &my) && my.Code == mysql.ER_VIEW_INVALID {
				return err
			}
			if s.changing == "INSERT" {
				return mysql.NewError(1471, "The target table "+src.alias+" of the INSERT is not insertable-into")
			}
			src = &source{alias: src.alias, schema: t.Schema}
			if err := g.need(store.Select); err != nil {
				return err
			}
		}
		if t.View != nil {
			d, err := s.view(t)
			if err != nil {
				return err
			}
			src.derived, src.view = d, t
			d.readers = append(d.readers, src)
			if err := src.columnsOfView(d, t.View); err != nil {
				if err == errInvalidView {
					err = mysql.NewDefaultError(mysql.ER_VIEW_INVALID, t.Schema, t.Name)
				}
				return err
			}
			src.protect(g)
			break
		}
		if t.Sequence != nil {
			if !reads {
				return mysql.NewError(1031, "Storage engine SEQUENCE of the table `"+t.Schema+"`.`"+t.Name+"` doesn't have this option")
			}
			src.virtual, src.cols = sequenceRow(t), tableColumns(t)
			src.protect(g)
			break
		}
		src.table = t
		if src.selected, err = partsNamed(t, x.PartitionNames); err != nil {
			return err
		}
		src.cols = tableColumns(t)
		src.protect(g)
		if src.times, err = s.wantsPast(t, times, src.alias); err != nil {
			return err
		}
	case *ast.SelectStmt, *ast.SetOprStmt:
		if doc, spec, ok := jsonTableCall(x); ok {
			if err := s.jsonTable(src, x.(*ast.SelectStmt), doc, spec); err != nil {
				return err
			}
			break
		}
		if src.alias == "" {
			return mysql.NewDefaultError(mysql.ER_DERIVED_MUST_HAVE_ALIAS)
		}
		outer := s.outer
		if n.Lateral {
			outer = s
		}
		s.deferJoin = true
		d, err := s.query(x, outer)
		if err != nil {
			return err
		}
		src.derived = d
		d.readers = append(d.readers, src)
		if n.Lateral {
			src.lateral = sourcesOnly(d.outerDeps)
			src.isLateral = d.correlated
			src.outside = d.outerDeps&outerRef != 0
		} else {
			src.outside = d.correlated
			s.contains(d)
		}
		var names []string
		for _, c := range n.ColumnNames {
			names = append(names, c.O)
		}
		if err := src.columnsOf(d, names); err != nil {
			return err
		}
	default:
		return unsupported("this kind of table")
	}
	return s.append(src)
}

// columnsOf gives src the columns of its query, by other names if there are any.
func (src *source) columnsOf(d *block, names []string) error {
	if len(names) > 0 && len(names) != len(d.out) {
		return mysql.NewError(1353, "In definition of view, derived table or common table expression, SELECT list and column names list have different column counts")
	}
	for i, o := range d.out {
		name := o.name
		if len(names) > 0 {
			name = names[i]
		}
		if src.column(name) >= 0 {
			return mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, name)
		}
		src.cols = append(src.cols, sourceColumn{typ: o.typ, name: name})
	}
	return nil
}

// accessWithin returns whose rights count within a view.
func (p *planner) accessWithin(view *store.Table) (*rights, error) {
	if view.View.Security == "INVOKER" {
		return p.access, nil
	}
	return p.session.definer(p.catalog, view.View.Definer)
}

// view plans the query of a view.
func (s *scope) view(t *store.Table) (*block, error) {
	if s.viewDepth > 32 {
		return nil, mysql.NewDefaultError(mysql.ER_VIEW_RECURSIVE, t.Schema, t.Name)
	}
	n, err := parseQuery(t.View.Query)
	if err != nil {
		return nil, err
	}
	p := *s.planner
	p.schema, p.ctes, p.deferJoin, p.names, p.origin, p.blocks = t.View.Schema, nil, true, nil, nil, nil
	p.catalog = p.catalog.Shared()
	p.viewDepth++
	if p.access, err = s.accessWithin(t); err != nil {
		return nil, err
	}
	d, err := p.query(n, nil)
	s.uses, s.calls = p.uses, s.calls || p.calls
	if s.volatile = s.volatile || p.volatile; err != nil {
		var my *mysql.MyError
		if asMySQL(err, &my) {
			switch my.Code {
			case mysql.ER_NO_SUCH_TABLE, mysql.ER_BAD_FIELD_ERROR, mysql.ER_BAD_DB_ERROR, mysql.ER_SP_DOES_NOT_EXIST,
				mysql.ER_TABLEACCESS_DENIED_ERROR, mysql.ER_COLUMNACCESS_DENIED_ERROR, mysql.ER_PROCACCESS_DENIED_ERROR:
				return nil, mysql.NewDefaultError(mysql.ER_VIEW_INVALID, t.Schema, t.Name)
			}
		}
		return nil, err
	}
	return d, nil
}

// push hands the conditions on a derived table on to its query, where an index
// may help. They are checked again outside.
func (b *block) push(n int, conds []*cond) {
	src := b.sources[n]
	d := src.derived
	if d == nil || d.pending == nil {
		return
	}
	pending := d.pending
	d.pending = nil
	if src.left {
		conds = src.on
	}
	pending(d.translated(n, conds, nil))
}

// translated returns what conditions on source n, which is the result of d, mean for the
// sources of d. If d is only a part of a UNION, cols are the columns that this returns.
func (d *block) translated(n int, conds []*cond, cols []sourceColumn) (more []*cond) {
	if d.limit != nil || d.numbers || len(d.windows) > 0 || d.rollup || d.grouped && d.group == nil {
		return nil
	}
	for _, c := range conds {
		for _, k := range slices.Concat(c.keys, c.nulls) {
			if k.src == n && k.deps == 0 && !slices.ContainsFunc(k.vals, func(v []*expr) bool { return depsOf(v) != 0 }) {
				if in := d.inner(k, cols); in != nil {
					more = append(more, in)
				}
			}
		}
		areas := c.areas
		if cols != nil {
			areas = slices.DeleteFunc(slices.Clone(areas), func(a *area) bool {
				return a.src == n && (a.col >= len(cols) || !cols[a.col].typ.same(d.out[a.col].typ))
			})
		}
		more = append(more, d.innerAreas(n, areas)...)
	}
	return more
}

// same tells whether values of type u, a part of a UNION with the type t, are found by the
// same conditions there.
func (t typ) same(u typ) bool {
	if t.isInteger() && u.isInteger() {
		return (t.width == store.YearType) == (u.width == store.YearType)
	}
	return t.kind == u.kind && !t.isList() && t.coll == u.coll && t.scale == u.scale && t.short == u.short && t.json == u.json &&
		(t.width == u.width || t.isText())
}

// inner translates a condition on the result of d to one on its sources.
func (d *block) inner(k keyCond, cols []sourceColumn) *cond {
	left := make([]*expr, len(k.cols))
	for i, c := range k.cols {
		o := d.out[c].expr
		if cols != nil && o.known != nil && o.src < 0 { // like the name of a kind of rows
			t := cols[c].typ
			left[i] = constant(t.coerce(*o.known))
			left[i].typ = t
			continue
		}
		if cols != nil && !cols[c].typ.same(o.typ) {
			return nil
		}
		if o.src < 0 || d.sources[o.src].left || d.grouped && !slices.ContainsFunc(d.group, func(g *expr) bool { return g.src == o.src && g.col == o.col }) {
			return nil
		}
		left[i] = o
	}
	var e *expr
	var err error
	if k.op == opcode.EQ {
		if e, err = inExpr(left, k.vals, false); err != nil {
			return nil
		}
	} else {
		e = compared(k.op, left[0], k.vals[0][0])
	}
	c := &cond{expr: e}
	if c.key(k.op, left, k.vals); k.op == opcode.NullEQ {
		c.keys, c.nulls = nil, c.keys
	}
	return c
}

// star adds the columns that * or table.* stands for to the select list.
func (s *scope) star(w *ast.WildCardField) error {
	b := s.block
	if len(b.sources) == 0 {
		return mysql.NewDefaultError(mysql.ER_NO_TABLES_USED)
	}
	var denied error
	add := func(p place) {
		src := b.sources[p.src]
		col := src.cols[p.col]
		if col.hidden || col.invisible {
			return
		}
		if col.secret != nil {
			denied = col.secret
			if src.guards != nil {
				g := src.guards[0]
				denied = g.error(g.deniedTable("SELECT", g.name))
			}
		}
		b.out = append(b.out, &output{star: true, name: col.name, loose: []looseColumn{{src: p.src, col: p.col, name: cmp.Or(col.alias, src.alias) + "." + col.name}}, expr: s.use(p)})
	}
	if w.Table.O == "" {
		if s.visible == nil {
			for i, src := range b.sources {
				for c := range src.cols {
					add(place{i, c})
				}
			}
		}
		for _, p := range s.visible {
			add(p)
		}
		return denied
	}
	found := false
	for i, src := range b.sources {
		for c, col := range src.cols {
			if src.names(col, w.Table.O, w.Schema.O) {
				found = true
				add(place{i, c})
			}
		}
	}
	if !found {
		return mysql.NewDefaultError(mysql.ER_BAD_TABLE_ERROR, w.Table.O)
	}
	return denied
}

// names reports whether "schema.table." stands for the table of col.
func (src *source) names(col sourceColumn, table, schema string) bool {
	alias, in := src.alias, src.schema
	if src.joined {
		alias, in = col.alias, col.schema
	}
	return table == alias && (schema == "" || schema == in)
}

// find looks a column up in this block only; src is -1 if it is not there.
func (s *scope) find(n *ast.ColumnName) (src, col int, err error) {
	src, col = -1, -1
	ambiguous := func() (int, int, error) {
		return -1, -1, mysql.NewDefaultError(mysql.ER_NON_UNIQ_ERROR, n.OrigColName(), s.clause)
	}
	if n.Table.O == "" && s.visible != nil {
		for _, p := range s.visible {
			if c := &s.block.sources[p.src].cols[p.col]; !c.hidden && strings.EqualFold(c.name, n.Name.O) {
				if src >= 0 {
					return ambiguous()
				}
				src, col = p.src, p.col
			}
		}
		return src, col, nil
	}
	for i := s.low; i < len(s.block.sources); i++ {
		from := s.block.sources[i]
		if n.Table.O == "" && from.qualified {
			continue
		}
		schema := n.Schema.O
		if from.table == nil && from.schema == "" && schema == s.schema {
			schema = "" // tables without a database seem to belong to the current one
		}
		if !from.joined && n.Table.O != "" && !from.names(sourceColumn{}, n.Table.O, schema) {
			continue
		}
		for c := range from.cols {
			x := &from.cols[c]
			if x.hidden || !strings.EqualFold(x.name, n.Name.O) || n.Table.O != "" && !from.names(*x, n.Table.O, schema) {
				continue
			}
			if src >= 0 {
				return ambiguous()
			}
			src, col = i, c
		}
	}
	return src, col, nil
}
