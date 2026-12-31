package sql

import (
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// member is one SELECT of a UNION, INTERSECT or EXCEPT, or several of them that
// INTERSECT combines first.
type member struct {
	*block
	op ast.SetOprType // how its rows are combined with those before it
}

func (p *planner) unionBlock(x *ast.SetOprStmt, outer *scope) (*block, error) {
	deferred := p.deferJoin
	p.deferJoin = false
	forget, err := p.with(x.With, outer)
	if err != nil {
		return nil, err
	}
	defer forget()
	if x.SelectList.With != nil {
		forget, err := p.with(x.SelectList.With, outer)
		if err != nil {
			return nil, err
		}
		defer forget()
	}
	if len(x.SelectList.Selects) == 1 && (x.OrderBy != nil || x.Limit != nil) {
		// (SELECT ..) ORDER BY .. sorts by any column of the tables.
		only := x.SelectList.Selects[0]
		for {
			in, isList := only.(*ast.SetOprSelectList)
			if !isList || len(in.Selects) != 1 || in.With != nil || in.OrderBy != nil || in.Limit != nil {
				break
			}
			only = in.Selects[0]
		}
		if q, isSelect := only.(*ast.SelectStmt); isSelect && q.Limit == nil && (q.OrderBy == nil || x.OrderBy != nil) && q.SelectIntoOpt == nil && p.blocks == nil {
			own := *q
			own.Limit = x.Limit
			if x.OrderBy != nil {
				own.OrderBy = x.OrderBy
			}
			p.deferJoin = deferred
			return p.selectBlock(&own, outer)
		}
	}
	members, err := p.members(x.SelectList, outer, deferred)
	if err != nil {
		return nil, err
	}
	return p.combined(members, x.OrderBy, x.Limit, deferred)
}

// combined plans several queries as a SELECT of all rows from a computed
// source, so that ORDER BY and LIMIT work as usual. With deferred set, the members still wait
// for conditions, and so does the result.
func (p *planner) combined(members []member, order *ast.OrderByClause, limit *ast.Limit, deferred bool) (*block, error) {
	if len(members) == 1 && order == nil && limit == nil {
		return members[0].block, nil
	}
	cols, err := unionColumns(members)
	if err != nil {
		return nil, err
	}
	b, err := p.computed(cols, func(x *execution, outer *env) (rows []store.Row, err error) {
		for i, m := range members {
			part := &rowBag{cols: cols}
			if err := part.add(x, outer, m); err != nil {
				return nil, err
			}
			switch m.op {
			case ast.UnionAll:
				rows = append(rows, part.rows...)
			case ast.Union: // applies to everything so far
				if rows = append(rows, part.rows...); i > 0 {
					if rows, err = distinctRows(x, rows, map[string]bool{}); err != nil {
						return nil, err
					}
				}
			default:
				count := map[string]int{}
				for _, r := range part.rows {
					k := rowKey(r)
					if count[k]++; count[k] == 1 {
						if err := x.grow(len(k) + 32); err != nil {
							return nil, err
						}
					}
				}
				if m.op == ast.Intersect || m.op == ast.Except {
					if rows, err = distinctRows(x, rows, map[string]bool{}); err != nil {
						return nil, err
					}
				}
				rows = slices.DeleteFunc(rows, func(r store.Row) bool {
					k := rowKey(r)
					in := count[k] > 0
					if m.op == ast.IntersectAll || m.op == ast.ExceptAll {
						count[k]--
					}
					return in == (m.op == ast.Except || m.op == ast.ExceptAll)
				})
			}
		}
		return rows, nil
	}, order, limit)
	if my, isMySQL := err.(*mysql.MyError); isMySQL && my.Code == mysql.ER_INVALID_GROUP_FUNC_USE && len(members) > 1 {
		return nil, mysql.NewError(3028, "Expression #1 of ORDER BY contains aggregate function and applies to a UNION, EXCEPT or INTERSECT")
	}
	if err != nil {
		return nil, err
	}
	b.calc = members[0].calc
	src := b.sources[0]
	src.parts = members
	b.pending = func(more []*cond) {
		for _, m := range members {
			// What is true for a row of the result is true for the rows of the members that
			// it comes from, or that decide whether it is there.
			if pending := m.pending; pending != nil {
				m.pending = nil
				pending(m.translated(0, more, src.cols))
			}
		}
		b.join(nil, true)
	}
	if !deferred {
		b.plan()
	}
	for i, o := range b.out {
		o.generated = members[0].out[i].generated
	}
	for _, m := range members {
		if m.correlated {
			b.inherit(m.block)
		}
	}
	return b, nil
}

func unionColumns(members []member) (cols []sourceColumn, err error) {
	// Integers that are not from a column count as BIGINT here.
	wide := func(t typ) typ {
		if len(members) > 1 && t.isInteger() && t.width == "" {
			t.width, t.truth = store.BigInt, false
		}
		return t
	}
	for i, o := range members[0].out {
		t := wide(o.typ)
		for _, m := range members[1:] {
			if len(m.out) != len(members[0].out) {
				return nil, mysql.NewDefaultError(mysql.ER_WRONG_NUMBER_OF_COLUMNS_IN_SELECT)
			}
			if t.comparesAsText() && m.out[i].comparesAsText() && t.firm > pliable && m.out[i].firm == t.firm && t.coll != m.out[i].coll {
				return nil, mysql.NewError(mysql.ER_CANT_AGGREGATE_NCOLLATIONS, "Illegal mix of collations for operation 'UNION'")
			}
			if err := mergeable("UNION", t, m.out[i].typ); err != nil {
				return nil, err
			}
			t = merge(t, wide(m.out[i].typ))
		}
		cols = append(cols, sourceColumn{typ: t, name: o.name, generated: o.generated})
	}
	return cols, nil
}

func outputsOf(cols []sourceColumn) (out []*output) {
	for _, c := range cols {
		out = append(out, &output{expr: &expr{typ: c.typ, src: -1}, name: c.name, generated: c.generated})
	}
	return out
}

// rowBag collects rows with the types of cols.
type rowBag struct {
	cols   []sourceColumn
	strict bool // texts must not be longer than the columns
	rows   []store.Row
}

func (b *rowBag) add(x *execution, outer *env, m member) error {
	return m.run(x, outer, func(_ *env, vals []store.Value) error {
		row := make(store.Row, len(vals))
		for i, v := range vals {
			t := b.cols[i].typ
			if v = t.coerce(v); v.K == store.Decimal {
				v = v.Rescale(t.scale)
			}
			if b.strict && v.IsText() && t.length < utf8.RuneCountInString(v.S) {
				if x.session.modes.strict {
					return mysql.NewDefaultError(mysql.ER_DATA_TOO_LONG, b.cols[i].name, 1)
				}
				v.S = string([]rune(v.S)[:t.length])
			}
			row[i] = v
		}
		b.rows = append(b.rows, row)
		return x.keep(row)
	})
}

func rowKey(r store.Row) string {
	var key []byte
	for _, v := range r {
		key = appendWeight(key, v, false)
	}
	return string(key)
}

func distinctRows(x *execution, rows []store.Row, seen map[string]bool) (out []store.Row, err error) {
	for _, r := range rows {
		k := rowKey(r)
		if !seen[k] {
			seen[k] = true
			if err := x.grow(len(k) + 32); err != nil {
				return nil, err
			}
			out = append(out, r)
		}
	}
	return out, nil
}

// computed is a SELECT of all rows from a computed source. It still has to be planned.
func (p *planner) computed(cols []sourceColumn, rows func(*execution, *env) ([]store.Row, error), order *ast.OrderByClause, limit *ast.Limit) (*block, error) {
	src := &source{cols: cols, used: make([]bool, len(cols)), compute: rows}
	b := &block{sources: []*source{src}, order: []int{0}}
	s := &scope{planner: p, block: b}
	if err := s.star(&ast.WildCardField{}); err != nil {
		return nil, err
	}
	if order != nil {
		s.clause, s.global = "order clause", true
		for _, item := range order.Items {
			e, err := s.byItem(item.Expr)
			if err != nil {
				return nil, err
			}
			b.orderBy = append(b.orderBy, orderKey{e, item.Desc})
		}
	}
	s.clause = "limit clause"
	if err := s.limits(limit); err != nil {
		return nil, err
	}
	b.pending = func([]*cond) { b.join(nil, true) }
	for _, o := range b.out {
		o.field = typeField(o.name, o.typ)
	}
	return b, nil
}

// members plans the SELECTs of a list. INTERSECT binds stronger than the others.
// With deferred set, they wait for more conditions.
func (p *planner) members(list *ast.SetOprSelectList, outer *scope, deferred bool) ([]member, error) {
	var out []member
	for i, n := range list.Selects {
		var op *ast.SetOprType
		var b *block
		var err error
		p.deferJoin = deferred
		switch x := n.(type) {
		case *ast.SelectStmt:
			op = x.AfterSetOperator
			if !x.IsInBraces && (x.OrderBy != nil || x.Limit != nil) && i < len(list.Selects)-1 {
				return nil, mysql.NewError(mysql.ER_PARSE_ERROR, "You have an error in your SQL syntax; ORDER BY and LIMIT before "+strings.ToUpper(followed(list.Selects[i+1]))+" need parentheses around their SELECT")
			}
			b, err = p.selectBlock(x, outer)
		case *ast.SetOprSelectList: // in parentheses
			op = x.AfterSetOperator
			b, err = p.unionBlock(&ast.SetOprStmt{SelectList: x, OrderBy: x.OrderBy, Limit: x.Limit}, outer)
		default:
			err = unsupported("this kind of UNION")
		}
		if err != nil {
			return nil, err
		}
		if len(list.Selects) > 1 && b.limit == nil {
			b.orderBy = nil // has no effect
		}
		m := member{b, ast.UnionAll}
		if op != nil {
			m.op = *op
		}
		if len(out) > 0 && (m.op == ast.Intersect || m.op == ast.IntersectAll) {
			last := &out[len(out)-1]
			if last.block, err = p.combined([]member{{last.block, ast.UnionAll}, m}, nil, nil, deferred); err != nil {
				return nil, err
			}
			continue
		}
		out = append(out, m)
	}
	return out, nil
}

// followed returns the set operator before n.
func followed(n ast.Node) string {
	switch x := n.(type) {
	case *ast.SelectStmt:
		if x.AfterSetOperator != nil {
			return x.AfterSetOperator.String()
		}
	case *ast.SetOprSelectList:
		if x.AfterSetOperator != nil {
			return x.AfterSetOperator.String()
		}
	}
	return "UNION"
}

// valuesBlock plans VALUES ROW(...), ROW(...).
func (p *planner) valuesBlock(x *ast.SelectStmt, outer *scope) (*block, error) {
	s := &scope{planner: p, block: &block{}, outer: outer, clause: "field list"}
	var lists [][]*expr
	var cols []sourceColumn
	for _, r := range x.Lists {
		row, err := s.compileAll(r.Values)
		if err != nil {
			return nil, err
		}
		if len(lists) > 0 && len(row) != len(cols) {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_VALUE_COUNT_ON_ROW, len(lists)+1)
		}
		for i, e := range row {
			if len(lists) == 0 {
				name := "column_" + itoa(i)
				if p.session.maria() {
					name = p.session.valueName(r.Values[i])
				}
				cols = append(cols, sourceColumn{typ: e.typ, name: name})
			} else {
				if err := mergeable("TABLE VALUE CONSTRUCTOR", cols[i].typ, e.typ); err != nil {
					return nil, err
				}
				cols[i].typ = merge(cols[i].typ, e.typ)
			}
		}
		lists = append(lists, row)
	}
	b, err := p.computed(cols, func(x *execution, outer *env) (rows []store.Row, err error) {
		e := &env{execution: x, outer: outer}
		for _, list := range lists {
			row := make(store.Row, len(list))
			for i, c := range list {
				v, err := c.eval(e)
				if err != nil {
					return nil, err
				}
				if v = cols[i].coerce(v); v.K == store.Decimal {
					v = v.Rescale(cols[i].scale)
				}
				row[i] = v
			}
			rows = append(rows, row)
		}
		return rows, nil
	}, x.OrderBy, x.Limit)
	if err != nil {
		return nil, err
	}
	if s.block.correlated {
		b.inherit(s.block)
	}
	b.plan()
	return b, nil
}

func parseOne(text string) (ast.Node, error) {
	n, err := newParser().ParseOneStmt(strings.TrimSpace(text), "", "")
	if err != nil {
		return nil, parseError(text, err)
	}
	return n, nil
}
