package sql

import (
	"bytes"
	"cmp"
	"maps"
	"math"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// plan is an executable statement. The writes it returns take effect only when
// the caller applies them, which it does if the plan is still current.
type plan interface {
	run(x *execution, ids *autoIDs, binary bool) (*mysql.Result, *store.Batch, error)
}

type selectPlan struct {
	*block
	fields []*mysql.Field
}

type insertPlan struct {
	table *store.Table
	cols  []int     // target columns
	rows  [][]*expr // nil: DEFAULT
	view  string    // through which it inserts
	extra int       // columns that from adds for update
	reads bool      // rows refer to columns
	from  *block    // INSERT ... SELECT
	load  *loadPlan // LOAD DATA

	history bool // the rows can say when they began and ended
	ignore  bool // INSERT IGNORE: leave out rows that cannot be stored
	replace bool // REPLACE: delete the rows in the way
	// update holds the assignments of ON DUPLICATE KEY UPDATE, for which source
	// 0 is the existing row and source 1 the new one.
	update    []assignment
	oldValues int // VALUES(column) in update, which MySQL wants to get rid of
	*program
	returning *returning
}

type assignment struct {
	src, col int
	*expr
	// cut is set for the columns of a period of which only a portion changes.
	cut bool
}

type updatePlan struct {
	*block
	set       []assignment
	programs  map[int]*program // by source
	ignore    bool
	unsafe    bool // reads all rows of a table that it changes
	returning *returning
	portion   *portion
}

type deletePlan struct {
	*block
	from      []int // sources to delete from
	ignore    bool
	unsafe    bool // reads all rows of one of them
	returning *returning
	portion   *portion
}

func (p *planner) plan(n ast.StmtNode) (plan, error) {
	switch s := n.(type) {
	case *ast.SelectStmt, *ast.SetOprStmt:
		b, err := p.query(s, nil)
		if err != nil {
			return nil, err
		}
		pl := &selectPlan{block: b}
		if v, changed := p.session.settings["sql_select_limit"]; changed && b.limit == nil {
			p.volatile, b.limit = true, constant(v)
		}
		for _, o := range b.out {
			pl.fields = append(pl.fields, o.field)
		}
		return pl, nil
	case *ast.InsertStmt:
		return p.insertStmt(s)
	case *ast.UpdateStmt:
		return p.updateStmt(s)
	case *ast.DeleteStmt:
		return p.deleteStmt(s)
	}
	return nil, unsupported("this statement")
}

func (p *selectPlan) run(x *execution, _ *autoIDs, binary bool) (*mysql.Result, *store.Batch, error) {
	if x.export != nil {
		return p.exportRows(x)
	}
	if x.into != nil {
		var rows [][]store.Value
		err := p.block.run(x, nil, func(_ *env, vals []store.Value) error {
			rows = append(rows, slices.Clone(vals))
			return x.keep(vals)
		})
		if err == nil {
			x.session.taken = len(p.fields)
			err = x.into(rows)
		}
		return ok(uint64(len(rows)), 0), nil, err
	}
	if x.direct {
		return p.deliver(x, binary)
	}
	b := &resultBuilder{fields: p.fields, binary: binary}
	err := p.block.run(x, nil, func(_ *env, vals []store.Value) error {
		b.add(vals)
		return x.keep(vals)
	})
	return b.result(), nil, err
}

// target starts a block that reads the tables a statement changes. fill adds
// the conditions once the select list, if any, is compiled.
func (p *planner) target(what string, refs *ast.TableRefsClause) (s *scope, fill func(ast.ExprNode, *ast.OrderByClause, *ast.Limit) error, err error) {
	s = &scope{planner: p, block: &block{locking: true, lock: true}, clause: "field list", changing: what}
	conds, fixed, err := s.from(refs.TableRefs)
	conds, s.changing = append(conds, s.viewConds...), ""
	s.clause = "field list"
	return s, func(where ast.ExprNode, order *ast.OrderByClause, limit *ast.Limit) error {
		return s.rowsToChange(conds, fixed, where, order, limit)
	}, err
}

func (s *scope) rowsToChange(conds []*cond, fixed bool, where ast.ExprNode, order *ast.OrderByClause, limit *ast.Limit) (err error) {
	if where != nil {
		s.clause = "where clause"
		if conds, err = s.conjuncts(conds, where); err != nil {
			return err
		}
		conds = s.block.withoutNumbered(conds)
	}
	if order != nil {
		s.clause = "order clause"
		for _, item := range order.Items {
			e, err := s.compile(item.Expr)
			if err != nil {
				return err
			}
			s.block.orderBy = append(s.block.orderBy, orderKey{e, item.Desc})
		}
	}
	if err = s.limits(limit); err == nil {
		s.block.conds, s.block.planner = conds, s.planner
		s.block.join(conds, fixed)
	}
	return err
}

func (p *planner) insertStmt(x *ast.InsertStmt) (*insertPlan, error) {
	p.present = true
	s, _, err := p.target("INSERT", x.Table)
	if err != nil {
		return nil, err
	}
	if v := s.block.sources[0].joinView; v != nil {
		if x.IsReplace {
			return nil, mysql.NewDefaultError(mysql.ER_VIEW_DELETE_MERGE_VIEW, v.Schema, v.Name)
		}
		if err := s.insertInto(v, x.Columns); err != nil {
			return nil, err
		}
	}
	into := s.block.sources[0]
	if err := into.need(store.Insert); err != nil {
		return nil, err
	}
	if x.IsReplace {
		if err := into.need(store.Delete); err != nil {
			return nil, err
		}
	}
	if len(x.OnDuplicate) > 0 {
		if err := into.need(store.Update); err != nil {
			return nil, err
		}
	}
	t := into.table
	if t == nil {
		return nil, unsupported("inserting into this kind of table")
	}
	if t.Overlaps() && (x.IsReplace || len(x.OnDuplicate) > 0) {
		return nil, noOverlapsYet()
	}
	pl := &insertPlan{table: t, ignore: x.IgnoreErr, replace: x.IsReplace}
	if pl.program, err = p.program(t); err != nil {
		return nil, err
	}
	pl.program.selected = s.block.sources[0].selected // of a view
	if len(x.PartitionNames) > 0 && pl.program.selected == nil {
		if pl.program.selected, err = partsNamed(t, x.PartitionNames); err != nil {
			return nil, err
		}
	}
	pl.program.checkView(s.block.sources[0], 0)
	pl.program.checks = slices.DeleteFunc(pl.program.checks, func(c checked) bool { // what depends on other tables of a view
		return c.view != "" && sourcesOnly(c.deps)&^perRow&^(1<<c.src) != 0
	})
	if src := s.block.sources[0]; src.columns != nil || src.joinView != nil {
		pl.view = src.schema + "." + src.alias
	}
	if x.OnDuplicate != nil {
		own := s.visible
		added := *s.block.sources[0]
		added.alias, added.qualified, added.given = x.RowAlias.O, true, true
		if len(x.ColumnAliases) > 0 {
			if added.cols, err = s.renamedRow(x); err != nil {
				return nil, err
			}
			added.qualified = false
			if s.visible != nil {
				for i, c := range added.cols {
					if c.name != "" {
						s.visible = append(slices.Clip(s.visible), place{1, i})
					}
				}
			}
		}
		s.block.sources = append(s.block.sources, &added)
		if q, isSelect := x.Select.(*ast.SelectStmt); isSelect && q.Kind == ast.SelectStmtKindSelect && q.GroupBy == nil &&
			!slices.ContainsFunc(q.Fields.Fields, func(f *ast.SelectField) bool { return f.Expr != nil && hasAggregate(f.Expr) }) {
			seen, err := p.insertFrom(pl, q, s, x.OnDuplicate)
			if err != nil {
				return nil, err
			}
			at := len(s.block.sources)
			s.block.sources = append(s.block.sources, seen)
			for i, c := range seen.cols {
				if s.visible != nil && s.block.sources[0].column(c.name) < 0 {
					s.visible = append(slices.Clip(s.visible), place{at, i})
				}
			}
		}
		if pl.update, err = s.assignments(x.OnDuplicate); err != nil {
			return nil, err
		}
		s.block.sources, s.visible = s.block.sources[:1], own
		if !p.session.maria() {
			pl.oldValues = p.oldValues
		}
		if pl.replace || slices.ContainsFunc(pl.update, func(a assignment) bool { return a.src != 0 }) {
			return nil, unsupported("this form of INSERT")
		}
	}
	for _, n := range x.Columns {
		_, c, err := s.find(n)
		if err != nil {
			return nil, err
		}
		if c < 0 {
			return nil, s.unknown(n.OrigColName())
		}
		if s.block.sources[0].cols[c].computed != nil {
			return nil, notUpdatable(n.Name.O)
		}
		if t.Columns[c].RowTime != "" {
			p.volatile = true
			if pl.history = !x.IsReplace && p.session.isOn(insertHistory); t.Columns[c].Implicit && !pl.history {
				return nil, s.unknown(n.Name.O)
			}
		}
		if slices.Contains(pl.cols, c) {
			return nil, mysql.NewDefaultError(mysql.ER_FIELD_SPECIFIED_TWICE, n.Name.O)
		}
		pl.cols = append(pl.cols, c)
	}
	if columns := s.block.sources[0].columns; len(x.Columns) == 0 && columns != nil {
		for _, c := range columns {
			if col := s.block.sources[0].cols[c]; col.computed != nil {
				return nil, notUpdatable(col.name)
			}
		}
		pl.cols = columns
	} else if len(x.Columns) == 0 {
		for i, c := range t.Columns {
			if !c.Hidden && !c.Invisible {
				pl.cols = append(pl.cols, i)
			}
			if c.RowTime != "" && !c.Implicit {
				p.volatile, pl.history = true, !x.IsReplace && p.session.isOn(insertHistory)
			}
		}
	}
	if slices.ContainsFunc(s.block.sources, func(src *source) bool {
		return slices.ContainsFunc(src.cols, func(c sourceColumn) bool { return c.computed != nil && !c.hidden })
	}) {
		return nil, notInsertable(s.block.sources[0].alias)
	}
	for _, c := range pl.cols {
		if err := into.needColumn(store.Insert, c); err != nil {
			if len(x.Columns) == 0 {
				err = into.guards[0].error(into.guards[0].deniedTable("INSERT", into.guards[0].name))
			}
			return nil, err
		}
	}
	if pl.returning, err = s.returned("INSERT", x.Returning, 0); err != nil {
		return nil, err
	}
	if l := p.session.loading; l != nil && l.node == x {
		return pl, (&scope{planner: p, block: &block{sources: s.block.sources[:1:1]}, clause: "field list"}).loadPlan(l, pl)
	}
	lists := x.Lists
	if q, isSelect := x.Select.(*ast.SelectStmt); isSelect && q.Kind == ast.SelectStmtKindValues && q.OrderBy == nil && q.Limit == nil && q.With == nil && pl.from == nil {
		for _, r := range q.Lists { // VALUES ROW(...), where DEFAULT is possible
			lists = append(lists, r.Values)
		}
	} else if x.Select != nil {
		if pl.from == nil {
			if pl.from, err = p.query(x.Select, nil); err != nil {
				return nil, err
			}
		}
		if len(pl.from.out)-pl.extra != len(pl.cols) {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_VALUE_COUNT_ON_ROW, 1)
		}
		return pl, nil
	}
	values := &scope{planner: p, block: &block{sources: s.block.sources[:1:1]}, clause: "field list"}
	for r, list := range lists {
		if len(list) != len(pl.cols) && (len(list) > 0 || len(x.Columns) > 0 && len(pl.cols) > 0) {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_VALUE_COUNT_ON_ROW, r+1)
		}
		row := make([]*expr, len(list))
		for i, e := range list {
			if d, isDefault := e.(*ast.DefaultExpr); isDefault && d.Name == nil {
				if noGeometry(t.Columns[pl.cols[i]]) {
					return nil, cannotGetGeometry()
				}
				continue
			}
			if c := t.Columns[pl.cols[i]]; c.Generated != "" && !p.session.maria() {
				return nil, givenGenerated(c, t)
			}
			if row[i], err = values.compile(e); err != nil {
				return nil, err
			}
			pl.reads = pl.reads || row[i].deps != 0
		}
		pl.rows = append(pl.rows, row)
	}
	return pl, nil
}

// insertFrom plans q, whose rows are inserted, with the columns of its tables
// that ON DUPLICATE KEY UPDATE reads. It returns them as a source for s.
func (p *planner) insertFrom(pl *insertPlan, q *ast.SelectStmt, s *scope, set []*ast.Assignment) (*source, error) {
	own := *q
	own.Fields = &ast.FieldList{Fields: slices.Clone(q.Fields.Fields)}
	seen := &source{joined: true}
	var targets []*ast.ColumnName
	for _, as := range set {
		for _, n := range columnsRead(as.Expr) {
			src, _, err := s.find(n)
			switch {
			case err != nil:
				return nil, err
			case src >= 0:
				targets = append(targets, n)
				continue
			case slices.ContainsFunc(seen.cols, func(c sourceColumn) bool {
				return strings.EqualFold(c.name, n.Name.O) && c.alias == n.Table.O && c.schema == n.Schema.O
			}):
				continue
			}
			copied := *n
			own.Fields.Fields = append(own.Fields.Fields, &ast.SelectField{Expr: &ast.ColumnNameExpr{Name: &copied}})
			seen.cols = append(seen.cols, sourceColumn{name: n.Name.O, alias: n.Table.O, schema: n.Schema.O})
		}
	}
	var err error
	if pl.from, err = p.query(&own, nil); err != nil {
		return nil, err
	}
	in := &scope{planner: p, block: pl.from, clause: "field list"}
	for _, n := range targets {
		if src, _, err := in.find(n); err != nil || src >= 0 {
			return nil, mysql.NewDefaultError(mysql.ER_NON_UNIQ_ERROR, n.OrigColName(), "field list")
		}
	}
	pl.extra = len(seen.cols)
	for i := range seen.cols {
		c, o := &seen.cols[i], pl.from.out[len(pl.from.out)-pl.extra+i]
		if c.typ = o.typ; o.src < 0 {
			continue
		}
		from := pl.from.sources[o.src] // named as there, and only once
		if c.alias, c.schema = from.alias, from.schema; from.joined {
			c.alias, c.schema = from.cols[o.col].alias, from.cols[o.col].schema
		}
		c.hidden = slices.ContainsFunc(pl.from.out[len(pl.from.out)-pl.extra:][:i], func(b *output) bool { return b.src == o.src && b.col == o.col })
	}
	seen.used = make([]bool, pl.extra)
	return seen, nil
}

type columnFinder struct{ names []*ast.ColumnName }

func (f *columnFinder) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.ValuesExpr, *ast.SubqueryExpr:
		return n, true
	case *ast.ColumnNameExpr:
		f.names = append(f.names, x.Name)
	}
	return n, false
}

func (f *columnFinder) Leave(n ast.Node) (ast.Node, bool) { return n, true }

// columnsRead lists the columns in an expression, without those in subqueries.
func columnsRead(n ast.Node) []*ast.ColumnName {
	f := &columnFinder{}
	n.Accept(f)
	return f.names
}

// insertInto leaves only the table of a join view to which all columns belong.
func (s *scope) insertInto(view *store.Table, columns []*ast.ColumnName) error {
	name := "'" + view.Schema + "." + view.Name + "'"
	if len(columns) == 0 {
		return mysql.NewError(1394, "Can not insert into join view "+name+" without fields list")
	}
	target := -1
	for _, n := range columns {
		src, c, err := s.find(n)
		switch {
		case err != nil:
			return err
		case src < 0:
			return s.unknown(n.OrigColName())
		case s.block.sources[src].cols[c].computed != nil:
			return notUpdatable(n.Name.O)
		case target >= 0 && src != target:
			return severalTables(view)
		}
		target = src
	}
	if slices.ContainsFunc(s.block.sources, func(src *source) bool {
		return slices.ContainsFunc(src.cols, func(c sourceColumn) bool { return c.computed != nil && !c.hidden })
	}) {
		return notInsertable(view.Name)
	}
	s.block.sources, s.block.order = s.block.sources[target:target+1:target+1], []int{0}
	s.visible, s.low = nil, 0
	return nil
}

func notInsertable(name string) error {
	return mysql.NewError(1471, "The target table "+name+" of the INSERT is not insertable-into")
}

func severalTables(view *store.Table) error {
	return mysql.NewError(1393, "Can not modify more than one base table through a join view '"+view.Schema+"."+view.Name+"'")
}

// assignments compiles a SET clause.
func (s *scope) assignments(list []*ast.Assignment) (out []assignment, err error) {
	for _, as := range list {
		src, c, err := s.find(as.Column)
		if err != nil {
			return nil, err
		}
		if src < 0 {
			return nil, s.unknown(as.Column.OrigColName())
		}
		t := s.block.sources[src].table
		if from := s.block.sources[src]; t == nil || from.joinView != nil && from.left {
			return nil, mysql.NewDefaultError(mysql.ER_NON_UPDATABLE_TABLE, s.block.sources[src].alias, "UPDATE")
		}
		if s.block.sources[src].cols[c].computed != nil {
			return nil, notUpdatable(as.Column.Name.O)
		}
		if t.Columns[c].Generated != "" {
			if d, isDefault := as.Expr.(*ast.DefaultExpr); isDefault && d.Name == nil {
				continue
			}
			if v, isValue := as.Expr.(ast.ValueExpr); isValue && v.GetValue() == nil && s.session.maria() {
				continue
			}
			s.volatile = true
			if err := s.session.generatedGiven(t.Columns[c], t); err != nil {
				return nil, err
			}
			continue
		}
		if err := s.block.sources[src].needColumn(store.Update, c); err != nil {
			return nil, err
		}
		if col := t.Columns[c]; col.RowTime != "" {
			if col.Implicit {
				return nil, s.unknown(as.Column.Name.O)
			}
			if d, isDefault := as.Expr.(*ast.DefaultExpr); isDefault && d.Name == nil {
				continue
			}
			if s.volatile = true; s.session.modes.strict {
				return nil, rowTimeGiven(t, col)
			}
			s.session.noteError("Warning", rowTimeGiven(t, col))
			continue
		}
		if t.IsPast() {
			return nil, notLocked(s.block.sources[src].alias)
		}
		a := assignment{src: src, col: c}
		if d, isDefault := as.Expr.(*ast.DefaultExpr); isDefault && d.Name == nil {
			if a.expr, err = s.defaultOf(t, c); err != nil {
				return nil, err
			}
		} else if a.expr, err = s.compile(as.Expr); err != nil {
			return nil, err
		}
		out = append(out, a)
	}
	for i, src := range s.block.sources { // ON UPDATE CURRENT_TIMESTAMP
		if src.table == nil || !slices.ContainsFunc(out, func(a assignment) bool { return a.src == i }) {
			continue
		}
		for c, col := range src.table.Columns {
			if col.UpdateNow && !slices.ContainsFunc(out, func(a assignment) bool { return a.src == i && a.col == c }) {
				out = append(out, assignment{src: i, col: c})
			}
		}
	}
	return out, nil
}

func (p *planner) updateStmt(x *ast.UpdateStmt) (*updatePlan, error) {
	p.present = true
	forget, err := p.with(x.With, nil)
	if err != nil {
		return nil, err
	}
	defer forget()
	s, fill, err := p.target("UPDATE", x.TableRefs)
	if err != nil {
		return nil, err
	}
	pl := &updatePlan{block: s.block, ignore: x.IgnoreErr, programs: map[int]*program{}}
	if len(s.block.sources) == 1 {
		if err := s.block.sources[0].need(store.Update); err != nil {
			return nil, err
		}
	}
	if call := portionSet(x); call != nil {
		if pl.portion, err = s.portionOf(call); err != nil {
			return nil, err
		}
		x.List, x.Where = x.List[1:], pl.portion.and(x.Where)
	}
	if pl.set, err = s.assignments(x.List); err != nil {
		return nil, err
	}
	if err := s.block.movesTwice(pl.set); err != nil {
		return nil, err
	}
	if p.session.modes.together {
		for i, a := range pl.set {
			if slices.ContainsFunc(pl.set[:i], func(o assignment) bool { return o.src == a.src && o.col == a.col }) {
				t := s.block.sources[a.src]
				return nil, mysql.NewError(4140, "The column `"+t.alias+"`.`"+t.table.Columns[a.col].Name+"` cannot be changed more than once in a single UPDATE statement")
			}
		}
	}
	if pl.portion != nil {
		if pl.set, err = pl.portion.assignments(pl.set); err != nil {
			return nil, err
		}
	}
	for i, src := range s.block.sources {
		if !slices.ContainsFunc(pl.set, func(a assignment) bool { return a.src == i }) {
			if err := src.need(store.Select); err != nil {
				return nil, err
			}
		}
	}
	for _, a := range pl.set {
		if v := s.block.sources[a.src].joinView; v != nil {
			for _, o := range pl.set {
				if o.src != a.src && s.block.sources[o.src].joinView == v && s.block.sources[o.src].alias == s.block.sources[a.src].alias {
					return nil, severalTables(v)
				}
			}
		}
		if pl.programs[a.src] == nil {
			if pl.programs[a.src], err = p.program(s.block.sources[a.src].table); err != nil {
				return nil, err
			}
			pl.programs[a.src].selected = s.block.sources[a.src].selected
			pl.programs[a.src].checkView(s.block.sources[a.src], a.src)
		}
	}
	if len(x.Returning) > 0 {
		if len(pl.programs) > 1 {
			return nil, unsupported("RETURNING when several tables change")
		}
		if pl.returning, err = s.returned("UPDATE", x.Returning, pl.set[0].src); err != nil {
			return nil, err
		}
	}
	err = fill(x.Where, x.Order, x.Limit)
	pl.unsafe = err == nil && s.block.readsAll(slices.Collect(maps.Keys(pl.programs)))
	return pl, err
}

// readsAll reports whether the block has to read a whole table among targets,
// which sql_safe_updates does not allow.
func (b *block) readsAll(targets []int) bool {
	if b.limit != nil {
		return false
	}
	conds := slices.Clone(b.conds)
	for _, src := range b.sources {
		conds = append(conds, src.on...)
	}
	return slices.ContainsFunc(targets, func(i int) bool {
		p := b.sources[i].path
		if p != nil && p.eqCols == 0 && len(p.limits) == 0 && p.any == nil {
			e := b.estimator(conds) // is there a key that joins it?
			for _, q := range e.paths(i, (1<<len(b.sources)-1)&^(1<<i)) {
				if q.eqCols > 0 || len(q.limits) > 0 || q.any != nil {
					p = q
				}
			}
		}
		return p == nil || p.eqCols == 0 && len(p.limits) == 0 && p.any == nil
	})
}

func (x *execution) allow(b *block, unsafe bool) error {
	if !unsafe || !x.session.isOn("sql_safe_updates") {
		return nil
	}
	for _, c := range b.always {
		if c.deps == 0 {
			if v, err := c.eval(&env{execution: x}); err != nil || !truth(v) {
				return err // there are no rows
			}
		}
	}
	return mysql.NewError(1175, "You are using safe update mode and you tried to update a table without a WHERE that uses a KEY column. ")
}

func (p *planner) deleteStmt(x *ast.DeleteStmt) (plan, error) {
	p.present = true
	if pl, err := p.deleteHistory(x); pl != nil || err != nil {
		return pl, err
	}
	forget, err := p.with(x.With, nil)
	if err != nil {
		return nil, err
	}
	defer forget()
	s, fill, err := p.target("DELETE", x.TableRefs)
	if err != nil {
		return nil, err
	}
	pl := &deletePlan{block: s.block, from: []int{0}, ignore: x.IgnoreErr}
	if x.IsMultiTable {
		pl.from = nil
		for _, n := range x.Tables.Tables {
			i := slices.IndexFunc(s.block.sources, func(src *source) bool {
				return src.alias == n.Name.O && (n.Schema.O == "" || n.Schema.O == src.schema)
			})
			if i < 0 {
				return nil, mysql.NewDefaultError(mysql.ER_UNKNOWN_TABLE, n.Name.O, "MULTI DELETE")
			}
			pl.from = append(pl.from, i)
		}
	}
	for i, src := range s.block.sources {
		want := store.Select
		if slices.Contains(pl.from, i) {
			want = store.Delete
		}
		if err := src.need(want); err != nil {
			return nil, err
		}
	}
	for _, i := range pl.from {
		if v := s.block.sources[i].joinView; v != nil {
			return nil, mysql.NewError(1395, "Can not delete from join view '"+v.Schema+"."+v.Name+"'")
		}
		if s.block.sources[i].table == nil {
			return nil, mysql.NewDefaultError(mysql.ER_NON_UPDATABLE_TABLE, s.block.sources[i].alias, "DELETE")
		}
		if s.block.sources[i].table.IsPast() {
			return nil, notLocked(s.block.sources[i].alias)
		}
	}
	if len(x.Returning) > 0 {
		if len(pl.from) > 1 {
			return nil, unsupported("RETURNING when several tables change")
		}
		if pl.returning, err = s.returned("DELETE", x.Returning, pl.from[0]); err != nil {
			return nil, err
		}
	}
	if call, rest := portionWhere(x.Where); call != nil {
		if pl.portion, err = s.portionOf(call); err != nil {
			return nil, err
		}
		x.Where = pl.portion.and(rest)
	}
	err = fill(x.Where, x.Order, x.Limit)
	pl.unsafe = err == nil && s.block.readsAll(pl.from)
	return pl, err
}

func currentTimestamp(scale int) *expr {
	return &expr{typ: typ{kind: store.Datetime, scale: scale, notNull: true}, src: -1, eval: func(e *env) (store.Value, error) {
		return store.DatetimeValue(e.clock(), scale), nil
	}}
}

func notUpdatable(column string) error {
	return mysql.NewDefaultError(mysql.ER_NONUPDATEABLE_COLUMN, column)
}

func givenGenerated(c *store.Column, t *store.Table) error {
	return mysql.NewError(erNonDefaultForGenerated, "The value specified for generated column '"+c.Name+"' in table '"+t.Name+"' is not allowed.")
}

// columnDefault compiles DEFAULT(column).
func (s *scope) columnDefault(x *ast.DefaultExpr) (*expr, error) {
	if x.Name == nil {
		return nil, mysql.NewError(mysql.ER_PARSE_ERROR, "You have an error in your SQL syntax near 'DEFAULT'")
	}
	src, col, err := s.find(x.Name)
	if err != nil {
		return nil, err
	}
	if src < 0 {
		return nil, s.unknown(x.Name.OrigColName())
	}
	t := cmp.Or(s.block.sources[src].table, s.block.sources[src].definition)
	if t == nil {
		return nil, unsupported("DEFAULT() for this kind of table")
	}
	c := t.Columns[col]
	switch {
	case c.DefaultExpr != "":
		return nil, mysql.NewError(3773, "DEFAULT function cannot be used with default value expressions")
	case c.NotNull && c.Default == nil && !c.DefaultNow:
		return nil, noDefault(c)
	}
	return s.defaultOf(t, col)
}

// defaultOf returns the DEFAULT of a column.
func (p *planner) defaultOf(t *store.Table, col int) (*expr, error) {
	c := t.Columns[col]
	switch {
	case c.DefaultExpr != "":
		x, err := p.program(t)
		if err != nil {
			return nil, err
		}
		return x.defaults[col], nil
	case c.DefaultNow:
		return currentTimestamp(c.Scale), nil
	case c.Default != nil:
		if c.Type == store.TimestampType {
			v := *c.Default
			return &expr{typ: columnType(c), src: -1, eval: func(e *env) (store.Value, error) { return e.session.local(v), nil }}, nil
		}
		return constant(*c.Default), nil
	case noGeometry(c):
		return nil, cannotGetGeometry()
	case c.NotNull && p.session.modes.strict && (c.Type != store.EnumType || p.session.maria()):
		return nil, noDefault(c)
	case c.NotNull:
		return constant(implicitDefault(c)), nil
	}
	return constant(store.Value{}), nil
}

// autoIDs keeps the ids allocated for a statement, so that running it again
// after a conflict does not leave gaps.
type autoIDs struct {
	first, count uint64
	hidden       bool // the ids are not visible to the client
	unused       bool // no row got them
	portions     [][2]uint64
}

// take returns the first of so many ids for a portion of the rows. first and count are
// about all of them, which follow each other unless there are several portions.
func (a *autoIDs) take(portion int, count uint64, allocate func() (uint64, error)) (uint64, error) {
	if portion < len(a.portions) && a.portions[portion][1] >= count {
		return a.portions[portion][0], nil
	}
	first, err := allocate()
	if err != nil {
		return 0, err
	}
	a.portions = append(a.portions[:min(portion, len(a.portions))], [2]uint64{first, count})
	a.first, a.count = a.portions[0][0], a.count+count
	return first, nil
}

// insertion turns the values of one statement into rows.
type insertion struct {
	*insertPlan
	auto int
	// constants has the plain defaults.
	constants store.Row
	missing   []store.Row // rows that need an automatic id
	hidden    int         // hidden key that needs another one, or -1
	largest   uint64      // largest explicit id
	explicit  bool
	base      int // rows of the statement before these, for messages
	rows      []store.Row
	// full is called when there are many rows, and takes them. It is nil if all are needed
	// at once.
	full     func() error
	size     int // bytes, if there is full
	done     int // rows written
	updated  int // of done, by ON DUPLICATE KEY UPDATE
	portions int // that needed ids
	x        *execution
	modes    *modes
	// extras are the columns for ON DUPLICATE KEY UPDATE, by the first value of the row.
	extras map[*store.Value]store.Row
	adjust bool // store the nearest valid value instead of failing
	defers bool // NULLs are checked after the triggers
	given  [][]bool
	back   *returned
	fast   *fastLoad // takes the rows, if it is not nil
}

func (n *insertion) add(vals []store.Value, given func(i int) bool) error {
	t, number := n.table, n.base+len(n.rows)+1
	row := slices.Clone(n.constants)
	auto := n.auto >= 0
	set := make([]bool, len(row))
	for i, v := range vals {
		c := n.cols[i]
		if !given(i) {
			continue
		}
		if c == n.auto {
			if v.IsText() {
				if d, ok := exactNumber(v); ok {
					v = d
				}
			}
			if v.IsNull() || !v.IsText() && v.Float() == 0 && !n.modes.zeroID {
				continue // NULL and 0 both ask for the next id
			}
			auto = false
		}
		// MySQL never replaces the NULL of a single row.
		adjust := n.adjust && !(v.IsNull() && len(n.insertPlan.rows) == 1 && !n.ignore)
		var err error
		if t.Columns[c].Generated != "" {
			if v.IsNull() && n.x.session.maria() {
				continue
			}
			if err := n.x.session.generatedGiven(t.Columns[c], t); err != nil {
				return err
			}
			continue
		}
		if t.Columns[c].RowTime != "" && v.IsNull() {
			if set[c] = n.history; n.history {
				row[c] = n.x.tx.Now
			}
			continue
		}
		if t.Columns[c].RowTime != "" && !n.history {
			if err := n.x.refuseRowTime(t, t.Columns[c]); err != nil {
				return err
			}
			continue
		}
		if n.defers && v.IsNull() {
			row[c], set[c] = v, true
			continue
		}
		if row[c], err = assignIn(n.x, t.Columns[c], v, number, adjust); err != nil {
			return err
		}
		set[c] = true
	}
	for i, c := range t.Columns {
		if e := n.defaults[i]; e != nil && !set[i] {
			v, err := e.eval(&env{execution: n.x, rows: []store.Row{row}})
			if err != nil {
				return err
			}
			if row[i], err = assignIn(n.x, c, e.coerce(v), number, n.adjust); err != nil {
				return err
			}
		}
		// The first member is the default of an ENUM column that cannot be NULL.
		if c.Type == store.EnumType && c.NotNull && !set[i] && row[i].IsNull() && !n.defers {
			row[i] = implicitDefault(c)
		}
		if row[i].IsNull() && c.NotNull && i != n.auto && i != n.hidden && c.Generated == "" && c.RowTime == "" && !n.defers { // neither a value nor a default
			if n.load != nil && !noGeometry(c) { // MySQL does not mind here
				row[i] = implicitDefault(c)
				continue
			}
			if !n.adjust && n.view != "" {
				return mysql.NewError(1423, "Field of view '"+n.view+"' underlying table doesn't have a default value")
			}
			if !n.adjust || noGeometry(c) {
				return noDefault(c)
			}
			if n.view != "" {
				n.x.warn("Warning", 1423, "Field of view '"+n.view+"' underlying table doesn't have a default value")
			} else {
				n.x.warn("Warning", mysql.ER_NO_DEFAULT_FOR_FIELD, "Field '"+c.Name+"' doesn't have a default value")
			}
			row[i] = implicitDefault(c)
		}
	}
	if auto {
		n.missing = append(n.missing, row)
	} else if n.auto >= 0 {
		if id := row[n.auto]; id.K == store.Uint || id.Int() > 0 {
			n.largest, n.explicit = max(n.largest, id.N), true
		}
	}
	n.rows = append(n.rows, row)
	if n.defers {
		n.given = append(n.given, set)
	}
	return nil
}

// ready is to be called when the last row is complete.
func (n *insertion) ready() error {
	if n.full == nil {
		return nil
	}
	if n.size += rowBytes(n.rows[len(n.rows)-1]); len(n.rows) < mostPortion && n.size < largestPortion {
		return nil
	}
	return n.full()
}

// The rows of large statements are written in portions, so that they need not be kept both
// as values and as what is stored.
const (
	mostPortion    = 4096
	largestPortion = 4 << 20
)

func (p *insertPlan) run(x *execution, ids *autoIDs, binary bool) (*mysql.Result, *store.Batch, error) {
	t := p.table
	hidden, _ := t.RowIDs()
	n := &insertion{insertPlan: p, auto: t.AutoIncrement(), hidden: hidden, constants: make(store.Row, len(t.Columns)),
		x: x, modes: x.session.modes, adjust: p.ignore || !x.session.modes.strict}
	for i, c := range t.Columns {
		if c.DefaultNow {
			n.constants[i] = x.current(c)
		} else if c.Default != nil {
			n.constants[i] = *c.Default
		}
	}
	b := x.tx.NewBatch()
	w, err := x.changer(b, t)
	if err != nil {
		return nil, nil, err
	}
	if n.fast, err = x.fastFor(p, w); err != nil {
		return nil, nil, err
	}
	w.set = p.update
	w.alone(!p.replace && p.update == nil)
	n.defers = w.has("BEFORE", "INSERT")
	n.back = p.returning.start(x, binary)
	affected, last := uint64(0), store.Row(nil) // the last row stored
	write := func() error {
		if err := n.number(ids); err != nil {
			return err
		}
		count, row, err := p.write(x, b, w, n)
		if affected += count; row != nil {
			last = row
		}
		n.done += len(n.rows)
		return err
	}
	if (p.from != nil || p.load != nil) && !w.active {
		n.full = func() error {
			err := write()
			n.base += len(n.rows)
			clear(n.rows)
			n.rows, n.missing, n.extras, n.size = n.rows[:0], n.missing[:0], nil, 0
			return err
		}
	}
	if err := p.collect(x, n); err != nil {
		return nil, nil, err
	}
	if w.active {
		if err := n.number(ids); err != nil {
			return nil, nil, err
		}
		n.done = len(n.rows)
		return p.each(x, ids, n, w)
	}
	if err := write(); err != nil {
		return nil, nil, err
	}
	res, err := n.finished(ids, affected, last)
	return res, b, err
}

// number gives the rows the ids that they need.
func (n *insertion) number(ids *autoIDs) error {
	t, db := n.table, n.x.session.db
	if n.explicit {
		if err := db.NoteID(t, n.largest); err != nil {
			return err
		}
		n.explicit = false
	}
	if !n.defers {
		if err := n.give(ids, n.missing); err != nil {
			return err
		}
	}
	if n.hidden >= 0 && len(n.rows) > 0 {
		_, rowIDs := t.RowIDs()
		first, err := db.AllocateIDs(rowIDs, uint64(len(n.rows)))
		if err != nil {
			return err
		}
		for i, row := range n.rows {
			row[n.hidden] = store.UintValue(first + uint64(i))
		}
	}
	return nil
}

// give allocates automatic ids for the rows.
func (n *insertion) give(ids *autoIDs, rows []store.Row) error {
	t, db := n.table, n.x.session.db
	if want := uint64(len(rows)); want > 0 {
		c := t.Columns[n.auto]
		first, err := ids.take(n.portions, want, func() (uint64, error) { return db.AllocateIDs(t, want) })
		if err != nil {
			return err
		}
		ids.hidden = c.Hidden
		n.portions++
		last := first + want - 1
		if last > maxInteger(c) || last < first || last == math.MaxUint64 {
			return mysql.NewDefaultError(mysql.ER_AUTOINC_READ_FAILED)
		}
		for i, row := range rows {
			v, err := assign(c, store.UintValue(first+uint64(i)), i+1)
			if err != nil {
				return err
			}
			row[n.auto] = v
		}
	}
	return nil
}

// write has the batch store the rows. It returns the number of affected rows and the last
// one stored.
func (p *insertPlan) write(x *execution, b *store.Batch, w *changer, n *insertion) (affected uint64, last store.Row, err error) {
	t := p.table
	valid := make([]store.Row, 0, len(n.rows))
	for i, row := range n.rows {
		if err := p.program.finish(x, row, n.base+i+1, n.adjust); err != nil {
			if !p.ignore || !x.warnError(err) {
				return 0, nil, err
			}
			continue
		}
		valid = append(valid, row)
	}
	if p.history {
		ended := uint64(0)
		if valid, ended, err = storePast(x, b, t, valid, p.ignore); err != nil {
			return 0, nil, err
		}
		affected += ended
	}
	if err := w.expectParents(valid); err != nil {
		return 0, nil, err
	}
	if n.fast != nil {
		n.fast.rows = append(n.fast.rows, valid...)
		return uint64(len(valid)), nil, nil
	}
	if !p.ignore && !p.replace && p.update == nil {
		for i, row := range valid {
			if missing := w.needParents(nil, row); missing != nil {
				if err := b.Insert(t, valid[:i]); err != nil { // which comes first
					return 0, nil, err
				}
				return 0, nil, missing
			}
		}
		if err := b.Insert(t, valid); err != nil {
			return 0, nil, err
		}
		if err := w.full(); err != nil {
			return 0, nil, err
		}
		if len(valid) > 0 {
			last = valid[len(valid)-1]
		}
		for _, row := range valid {
			if err := n.back.add(row); err != nil {
				return 0, nil, err
			}
		}
		return affected + uint64(len(valid)), last, nil
	}
	if len(valid) > 1 {
		if err := b.Expect(t, valid); err != nil {
			return 0, nil, err
		}
	}
	for _, row := range valid {
		stored, count, err := p.store(x, w, row, n.extras[&row[0]], n.back)
		if err != nil {
			if !p.ignore || !x.warnError(toMySQL(err)) {
				return 0, nil, err
			}
			stored, count = nil, 0
		}
		if err := w.full(); err != nil {
			return 0, nil, err
		}
		if p.update != nil && count > 1 {
			n.updated++
		}
		if affected += count; stored != nil {
			last = stored
		}
	}
	return affected, last, nil
}

// each stores the rows one after the other, for the sake of foreign keys and
// triggers.
func (p *insertPlan) each(x *execution, ids *autoIDs, n *insertion, w *changer) (*mysql.Result, *store.Batch, error) {
	affected, last := uint64(0), store.Row(nil)
	// Rows that their triggers refuse take no id: the first one that passes
	// reserves as many as the statement has rows without an id, as MySQL does.
	waiting, numbered := n.missing, []store.Row(nil)
	one := func(i int, row store.Row) error {
		if n.defers {
			own := row
			row = slices.Clone(row)
			waits := len(waiting) > 0 && &waiting[0][0] == &own[0]
			if waits {
				waiting = waiting[1:]
				row[n.auto] = store.IntValue(0)
			}
			if err := w.fire("BEFORE", "INSERT", nil, row); err != nil {
				return err
			}
			if waits && (row[n.auto].IsNull() || row[n.auto].N == 0) {
				if numbered == nil {
					numbered = n.missing
					if err := n.give(ids, numbered); err != nil {
						return err
					}
				}
				row[n.auto], numbered = numbered[0][n.auto], numbered[1:]
			} else if n.auto >= 0 && (row[n.auto].K == store.Uint || row[n.auto].Int() > 0) {
				if err := x.session.db.NoteID(p.table, row[n.auto].N); err != nil {
					return err
				}
			}
			if !x.session.maria() { // what giveDefaults did not do because of the trigger
				for c, col := range p.table.Columns {
					if col.Type == store.EnumType && col.NotNull && row[c].IsNull() && !n.given[i][c] {
						row[c] = implicitDefault(col)
					}
				}
			}
			if err := checkNulls(p.table, row, n.given[i]); err != nil {
				if !n.adjust {
					return err
				}
				x.warnError(err)
				for c, col := range p.table.Columns {
					if row[c].IsNull() && col.NotNull && col.Generated == "" {
						row[c] = implicitDefault(col)
					}
				}
			}
		}
		if err := p.program.finish(x, row, n.base+i+1, n.adjust); err != nil {
			return err
		}
		if p.history {
			if rest, _, err := storePast(x, w.b, p.table, []store.Row{row}, p.ignore); err != nil || len(rest) == 0 {
				affected++
				return err
			}
		}
		stored, count, err := p.store(x, w, row, n.extras[&n.rows[i][0]], n.back)
		if err != nil {
			return err
		}
		if p.update != nil && count > 1 {
			n.updated++
		}
		if affected += count; stored != nil {
			last = stored
		}
		return nil
	}
	for i, row := range n.rows {
		if err := one(i, row); err != nil && (!p.ignore || !x.warnError(toMySQL(err))) {
			return nil, nil, err
		}
	}
	res, err := n.finished(ids, affected, last)
	return res, w.b, err
}

// finished returns the result of an INSERT. last is the last row stored.
func (n *insertion) finished(ids *autoIDs, affected uint64, last store.Row) (*mysql.Result, error) {
	p, x, t := n.insertPlan, n.x, n.table
	// The id reported is the first generated one, else that of the last row.
	id := ids.first
	switch {
	case n.auto < 0 || t.Columns[n.auto].Hidden:
		id = 0
	case x.newInsertID != 0:
		id = x.newInsertID
	case last != nil && (n.portions == 0 || affected == 0 || p.update != nil && n.done == 1):
		id = last[n.auto].N
	case last == nil:
		id = 0
	}
	if last == nil || p.update != nil && n.done == 1 && ids.count > 0 && last[max(n.auto, 0)].N != ids.first {
		ids.unused = true
	}
	for n := p.oldValues; n > 0 && !x.session.binary; n-- {
		x.warn("Warning", mysql.ER_WARN_DEPRECATED_SYNTAX, oldValuesText)
	}
	res := ok(affected, id)
	if p.from != nil || len(p.rows) > 1 {
		duplicates := int(affected) - n.done // rows deleted
		if p.ignore && p.update == nil && !p.replace {
			duplicates = -duplicates
		} else if p.update != nil {
			duplicates = n.updated
		}
		informed(res, insertedRows, n.done, max(duplicates, 0))
	}
	return n.back.result(res)
}

// store inserts a row that may be in conflict with others. It returns the row
// that is in the table afterwards, unless nothing changed, and the number of
// affected rows as MySQL counts them.
func (p *insertPlan) store(x *execution, w *changer, row, extra store.Row, back *returned) (store.Row, uint64, error) {
	t, b := p.table, w.b
	insert := func(row store.Row, count uint64) (store.Row, uint64, error) {
		if err := w.insert(row); err != nil {
			return nil, 0, err
		}
		return row, count, back.add(row)
	}
	if w.active && !p.ignore && !p.replace && p.update == nil {
		return insert(row, 1)
	}
	conflicts, err := b.Conflicts(t, row)
	if err != nil {
		return nil, 0, err
	}
	if len(conflicts) == 0 {
		if w.active {
			return insert(row, 1)
		}
		if err := w.needParents(nil, row); err != nil {
			return nil, 0, err
		}
		if err := b.InsertNew(t, row); err != nil {
			return nil, 0, err
		}
		return row, 1, back.add(row)
	}
	switch {
	case p.replace:
		if len(conflicts) == 1 && w.replaces(conflicts[0], row) {
			if err := w.fire("AFTER", "INSERT", nil, row); err != nil {
				return nil, 0, err
			}
			return row, 1, back.add(row) // MySQL counts the new row, but not the old one
		}
		for _, old := range conflicts {
			if err := w.delete(old); err != nil {
				return nil, 0, err
			}
		}
		return insert(row, uint64(len(conflicts))*rowsChanged(t)+1)
	case p.update == nil:
		x.warnError(toMySQL(t.Duplicate(conflicts[0], row)))
		return nil, 0, nil
	}
	e := &env{execution: x, rows: []store.Row{conflicts[0], row, extra}}
	updated, changed, err := change(e, w, 0, p.update, p.program, p.ignore, 1)
	if err != nil {
		return nil, 0, err
	}
	if changed {
		if err := w.update(conflicts[0], updated); err != nil {
			return nil, 0, err
		}
	}
	if err := w.fire("AFTER", "UPDATE", conflicts[0], updated); err != nil {
		return nil, 0, err
	}
	count := uint64(0)
	if x.session.countsFound() {
		count = 1 // for a row that stays as it is
	}
	if err := back.add(updated); err != nil || !changed {
		return nil, count, err
	}
	return updated, 1 + rowsChanged(t), nil
}

// change applies those assignments in set that are for source src, whose
// current row is in e.
func change(e *env, w *changer, src int, set []assignment, computed *program, ignore bool, number int) (row store.Row, changed bool, err error) {
	old, t := e.rows[src], w.t
	before := w.has("BEFORE", "UPDATE")
	row = slices.Clone(old)
	m := e.session.modes
	if !m.together {
		e.rows[src] = row // SET clauses see the effect of those before them
	}
	e.number = uint64(number)
	defer func() { e.rows[src] = old }()
	for _, a := range set {
		if a.cut {
			row[a.col] = w.portion.within(a.col, old[a.col])
			continue
		}
		if a.src != src || a.expr == nil {
			continue
		}
		v, err := a.eval(e)
		if err != nil {
			return nil, false, err
		}
		if before && v.IsNull() {
			row[a.col] = v
			continue
		}
		if row[a.col], err = assignIn(e.execution, t.Columns[a.col], a.coerce(v), number, ignore || !m.strict); err != nil {
			return nil, false, err
		}
	}
	e.rows[src] = row
	if before {
		if err := w.fire("BEFORE", "UPDATE", old, row); err != nil {
			return nil, false, err
		}
		if err := checkNulls(t, row, nil); err != nil {
			return nil, false, err
		}
	}
	if slices.Equal(row, old) {
		return row, false, nil // MySQL does not count or write unchanged rows
	}
	for _, a := range set {
		if a.src == src && a.expr == nil && !a.cut {
			row[a.col] = e.current(t.Columns[a.col])
		}
	}
	return row, true, computed.finish(e.execution, row, number, ignore || !m.strict, e.rows...)
}

func (p *insertPlan) collect(x *execution, n *insertion) error {
	if p.load != nil {
		return p.load.collect(x, n)
	}
	if p.from != nil {
		// The rows copied must still be there at commit, except at the levels at which
		// InnoDB does not lock them either.
		x.locking = !strings.HasPrefix(x.session.currentLevel(), "READ-")
		return p.from.run(x, nil, func(_ *env, vals []store.Value) error {
			if p.extra > 0 {
				own := len(vals) - p.extra
				extra := slices.Clone(vals[own:])
				if err := n.add(vals[:own], func(int) bool { return true }); err != nil {
					return err
				}
				if n.extras == nil {
					n.extras = map[*store.Value]store.Row{}
				}
				n.extras[&n.rows[len(n.rows)-1][0]] = extra
				if err := x.keep(vals[own:]); err != nil {
					return err
				}
				return n.ready()
			}
			if err := n.add(vals, func(int) bool { return true }); err != nil {
				return err
			}
			return n.ready()
		})
	}
	e := &env{execution: x}
	for number, exprs := range p.rows {
		e.number = uint64(number + 1)
		if p.reads { // expressions see the columns set before, and the defaults of others
			row := make(store.Row, len(p.table.Columns))
			for i, c := range p.table.Columns {
				if c.Default != nil {
					row[i] = *c.Default
				} else if c.NotNull {
					row[i] = implicitDefault(c)
				}
			}
			e.rows = []store.Row{row}
		}
		vals := make([]store.Value, len(exprs))
		for i, v := range exprs {
			if v == nil {
				continue
			}
			var err error
			if vals[i], err = v.eval(e); err != nil {
				return err
			}
			if p.reads {
				c, before := p.cols[i], x.session.diag
				if e.rows[0][c], err = assignIn(x, p.table.Columns[c], vals[i], number+1, true); err != nil {
					return err
				}
				x.session.diag = before
			}
		}
		if err := n.add(vals, func(i int) bool { return exprs[i] != nil }); err != nil {
			return err
		}
	}
	return nil
}

func (p *updatePlan) run(x *execution, ids *autoIDs, binary bool) (*mysql.Result, *store.Batch, error) {
	if err := x.allow(p.block, p.unsafe); err != nil {
		return nil, nil, err
	}
	x.locking = true // in subqueries too
	b := x.tx.NewBatch()
	back := p.returning.start(x, binary)
	matched, changed := 0, uint64(0)
	var targets []int
	for _, a := range p.set {
		if !slices.Contains(targets, a.src) {
			targets = append(targets, a.src)
		}
	}
	writers := map[int]*changer{}
	active := false
	for _, src := range targets {
		w, err := x.changer(b, p.sources[src].table)
		if err != nil {
			return nil, nil, err
		}
		writers[src], active = w, active || w.active
	}
	for _, a := range p.set {
		w := writers[a.src]
		w.set = append(w.set, a)
	}
	b.Later = !p.ignore && !active && p.portion == nil
	if p.portion != nil {
		var err error
		if writers[0].portion, err = p.portion.begin(x, ids, !p.ignore && x.session.modes.strict); err != nil {
			return nil, nil, err
		}
	}
	once := newRowSet(p.block)
	err := p.block.collected(x, active, func(e *env) error {
		for _, src := range targets {
			if !once.add(e, src) || !writers[src].portion.covers(e.rows[src]) {
				continue
			}
			matched++
			t, w := p.sources[src].table, writers[src]
			row, isChanged, err := change(e, w, src, p.set, p.programs[src], p.ignore, matched)
			if err != nil {
				if p.ignore && x.warnError(err) {
					continue
				}
				return err
			}
			if isChanged && p.ignore {
				conflicts, err := b.Conflicts(t, row)
				if err != nil {
					return err
				}
				key := t.RowKey(e.rows[src])
				conflicts = slices.DeleteFunc(conflicts, func(o store.Row) bool { return bytes.Equal(t.RowKey(o), key) })
				if len(conflicts) > 0 {
					x.warnError(toMySQL(t.Duplicate(conflicts[0], row)))
					continue
				}
			}
			if isChanged {
				changed++
				if err := w.update(e.rows[src], row); err != nil {
					if p.ignore && x.warnError(err) {
						changed--
						continue
					}
					return err
				}
				if err := w.portion.leave(w, e.rows[src]); err != nil {
					return err
				}
			}
			if err := w.fire("AFTER", "UPDATE", e.rows[src], row); err != nil {
				return err
			}
			if err := back.changed(e.rows, row); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		return nil, nil, err
	}
	if err := b.Checked(); err != nil {
		return nil, nil, err
	}
	affected := changed
	if x.session.countsFound() {
		affected = uint64(matched)
	}
	res, err := back.result(informed(ok(affected, x.newInsertID), matchedRows, matched, changed))
	return res, b, err
}

func (p *deletePlan) run(x *execution, ids *autoIDs, binary bool) (*mysql.Result, *store.Batch, error) {
	if err := x.allow(p.block, p.unsafe); err != nil {
		return nil, nil, err
	}
	x.locking = true // in subqueries too
	b := x.tx.NewBatch()
	back := p.returning.start(x, binary)
	n := uint64(0)
	writers := map[int]*changer{}
	active := false
	for _, src := range p.from {
		w, err := x.changer(b, p.sources[src].table)
		if err != nil {
			return nil, nil, err
		}
		writers[src], active = w, active || w.active
	}
	if p.portion != nil {
		var err error
		if writers[0].portion, err = p.portion.begin(x, ids, false); err != nil {
			return nil, nil, err
		}
	}
	once := newRowSet(p.block)
	err := p.block.collected(x, active, func(e *env) error {
		for _, src := range p.from {
			if once.add(e, src) && writers[src].portion.covers(e.rows[src]) {
				if err := writers[src].delete(e.rows[src]); err != nil {
					if p.ignore && x.warnError(err) {
						continue
					}
					return err
				}
				if n++; back != nil {
					if err := back.changed(e.rows, e.rows[src]); err != nil {
						return err
					}
				}
			}
		}
		return nil
	})
	if err != nil {
		return nil, nil, err
	}
	res, err := back.result(ok(n, 0))
	return res, b, err
}

// collected runs the block and calls fn for its rows, after the last one was
// read if active is set because fn changes what the block reads.
func (b *block) collected(x *execution, active bool, fn func(*env) error) error {
	if !active {
		return b.run(x, nil, func(e *env, _ []store.Value) error { return fn(e) })
	}
	var all [][]store.Row
	err := b.run(x, nil, func(e *env, _ []store.Value) error {
		all = append(all, slices.Clone(e.rows))
		return nil
	})
	if err != nil {
		return err
	}
	for _, rows := range all {
		if err := fn(&env{execution: x, rows: rows}); err != nil {
			return err
		}
	}
	return nil
}

// rowSet tells which rows a statement on several tables has already changed,
// since a join can return a row more than once.
type rowSet struct {
	*block
	seen map[string]bool // nil: rows cannot repeat
}

func newRowSet(b *block) *rowSet {
	s := &rowSet{block: b}
	if len(b.sources) > 1 {
		s.seen = map[string]bool{}
	}
	return s
}

// add notes the current row of source src and reports whether it is new.
func (s *rowSet) add(e *env, src int) bool {
	if e.rows[src] == nil {
		return false // of an outer join
	}
	if s.seen == nil {
		return true
	}
	k := string(s.sources[src].table.RowKey(e.rows[src]))
	if s.seen[k] {
		return false
	}
	s.seen[k] = true
	return true
}

// newValue compiles VALUES(column) in ON DUPLICATE KEY UPDATE. It is NULL
// anywhere else.
func (s *scope) newValue(x *ast.ValuesExpr) (*expr, error) {
	if len(s.block.sources) < 2 || !s.block.sources[1].given {
		src, _, err := s.find(x.Column.Name)
		if err == nil && src < 0 {
			err = s.unknown(x.Column.Name.OrigColName())
		}
		return constant(store.Value{}), err
	}
	src := s.block.sources[1]
	c := s.block.sources[0].column(x.Column.Name.Name.O)
	if c < 0 {
		return nil, s.unknown(x.Column.Name.OrigColName())
	}
	s.oldValues++
	return &expr{typ: src.cols[c].typ, deps: 1 << 1, src: 1, col: c, eval: func(e *env) (store.Value, error) {
		return e.rows[1][c], nil
	}}, nil
}

const oldValuesText = "'VALUES function' is deprecated and will be removed in a future release. Please use an alias (INSERT INTO ... VALUES (...) AS alias) " +
	"and replace VALUES(col) in the ON DUPLICATE KEY UPDATE clause with alias.col instead"

// renamedRow returns the columns of the new row of an INSERT ... AS alias (names).
func (s *scope) renamedRow(x *ast.InsertStmt) ([]sourceColumn, error) {
	cols, names := slices.Clone(s.block.sources[0].cols), x.ColumnAliases
	var at []int
	for i := range cols {
		if len(x.Columns) == 0 && !cols[i].hidden {
			at = append(at, i)
		}
	}
	for _, n := range x.Columns {
		c := s.block.sources[0].column(n.Name.O)
		if c < 0 {
			return nil, s.unknown(n.OrigColName())
		}
		at = append(at, c)
	}
	if len(at) != len(names) {
		return nil, mysql.NewError(mysql.ER_VIEW_WRONG_LIST, "In definition of view, derived table or common table expression, SELECT list and column names list have different column counts")
	}
	for i := range cols {
		cols[i].name = ""
	}
	for i, n := range names {
		if slices.ContainsFunc(names[:i], func(o ast.CIStr) bool { return o.L == n.L }) {
			return nil, mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, n.O)
		}
		cols[at[i]].name = n.O
	}
	return cols, nil
}
