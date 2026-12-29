package sql

import (
	"cmp"
	"maps"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file finds out which columns cannot differ within a group, given that
// others do not: functional dependencies, for ONLY_FULL_GROUP_BY.

// columnSet has columns of the sources of a block.
type columnSet map[place]bool

// checkGrouping rejects columns outside aggregate functions that may differ
// within a group, as ONLY_FULL_GROUP_BY does.
func (b *block) checkGrouping(loose []looseColumn) error {
	fixed := columnSet{}
	for _, g := range b.group {
		if g.src >= 0 {
			fixed[place{g.src, g.col}] = true
		}
	}
	varies := func(l looseColumn) bool { return !fixed[place{l.src, l.col}] }
	if !slices.ContainsFunc(loose, varies) {
		return nil
	}
	b.extend(fixed)
	i := slices.IndexFunc(loose, varies)
	if i < 0 {
		return nil
	}
	l := loose[i]
	if l.clause == "having clause" && !l.nested {
		return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, l.name, l.clause)
	}
	if l.nested && l.clause == "having clause" {
		l.clause = "#1 of HAVING clause"
	}
	name := b.fullName(l)
	if b.group == nil {
		return mysql.NewError(mysql.ER_MIX_OF_GROUP_FUNC_AND_FIELDS, "In aggregated query without GROUP BY, expression "+l.clause+
			" contains nonaggregated column '"+name+"'; this is incompatible with sql_mode=only_full_group_by")
	}
	return mysql.NewError(mysql.ER_WRONG_FIELD_WITH_GROUP, "Expression "+l.clause+" is not in GROUP BY clause and contains nonaggregated column '"+name+
		"' which is not functionally dependent on columns in GROUP BY clause; this is incompatible with sql_mode=only_full_group_by")
}

// fullName returns the name of a column with its table and database.
func (b *block) fullName(l looseColumn) string {
	from := b.sources[l.src]
	col := from.cols[l.col]
	name := cmp.Or(col.alias, from.alias) + "." + col.name
	if schema := cmp.Or(col.schema, from.schema); schema != "" {
		name = schema + "." + name
	}
	return name
}

// extend adds to fixed the columns that depend on those in it.
func (b *block) extend(fixed columnSet) {
	var keys []keyCond
	var equals [][]*expr
	for _, c := range b.conds {
		keys = append(keys, c.keys...)
		if c.expr != nil && c.equal != nil {
			equals = append(equals, c.equal, []*expr{c.equal[1], c.equal[0]})
		}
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
	var present columnSet // those that are not NULL, found out when needed
	notNull := func(i, c int) bool {
		if s := b.sources[i]; s.cols[c].notNull || s.table != nil && s.table.Columns[c].NotNull {
			return true
		}
		if present == nil {
			present = b.present()
		}
		return present[place{i, c}]
	}
	known := func(e *expr) bool { return sourcesOnly(e.deps) == 0 || e.src >= 0 && fixed[place{e.src, e.col}] }
	for changed := true; changed; {
		before := len(fixed)
		for _, k := range keys { // a column equal to a fixed value is fixed
			if k.op == opcode.EQ && len(k.cols) == 1 && len(k.vals) == 1 && known(k.vals[0][0]) {
				fixed[place{k.src, k.cols[0]}] = true
			}
		}
		for _, e := range equals {
			if fixed[place{e[0].src, e[0].col}] {
				fixed[place{e[1].src, e[1].col}] = true
			}
		}
		for i, s := range b.sources {
			own := map[int]bool{}
			for c := range s.cols {
				if fixed[place{i, c}] {
					own[c] = true
				}
			}
			if len(own) == len(s.cols) {
				continue
			}
			// Rows without a match have only NULLs. A column that is never NULL
			// otherwise tells them apart.
			if s.left && !slices.ContainsFunc(slices.Collect(maps.Keys(own)), func(c int) bool { return notNull(i, c) }) {
				continue
			}
			for c := range s.dependent(own, func(c int) bool { return notNull(i, c) }) {
				fixed[place{i, c}] = true
			}
		}
		changed = len(fixed) > before
	}
}

// dependent returns the columns of s that have one value in all rows with the
// same values of the columns in own.
func (s *source) dependent(own map[int]bool, notNull func(int) bool) map[int]bool {
	all := func() map[int]bool {
		for c := range s.cols {
			own[c] = true
		}
		return own
	}
	if s.table == nil {
		if s.derived == nil {
			return own
		}
		return s.derived.dependent(own)
	}
	missing := func(c int) bool { return !own[c] }
	if !slices.ContainsFunc(s.table.PrimaryKey, missing) {
		return all()
	}
	for _, ix := range s.table.Indexes {
		if ix.Unique && ix.State == store.IndexPublic && !slices.ContainsFunc(ix.Columns, func(c int) bool { return !own[c] || !notNull(c) }) {
			return all()
		}
	}
	for i, c := range s.table.Columns { // they can only read earlier generated columns
		if c.Generated == "" || own[i] {
			continue
		}
		if !slices.ContainsFunc(columnsIn(c.Generated), func(name string) bool { return !own[s.table.Column(name)] }) {
			own[i] = true
		}
	}
	return own
}

// dependent does the same for the select list.
func (b *block) dependent(own map[int]bool) map[int]bool {
	if b.rollup || b.scope == nil {
		return own
	}
	fixed := columnSet{}
	for i := range own {
		if i < len(b.out) && b.out[i].src >= 0 {
			fixed[place{b.out[i].src, b.out[i].col}] = true
		}
	}
	b.extend(fixed)
	oneRow := b.grouped && !slices.ContainsFunc(b.group, func(g *expr) bool {
		if g.src >= 0 {
			return !fixed[place{g.src, g.col}]
		}
		return !slices.ContainsFunc(b.out, func(o *output) bool { return o.expr == g && own[slices.Index(b.out, o)] })
	})
	for i, o := range b.out {
		same := !o.aggregates && !strings.Contains(o.text, "rand(") && !strings.Contains(o.text, "uuid") && o.deps&perRow == 0 && !slices.ContainsFunc(o.loose, func(l looseColumn) bool { return !fixed[place{l.src, l.col}] })
		if !o.window && (oneRow || same) {
			own[i] = true
		}
	}
	return own
}

// present returns columns that are not NULL in any row that the conditions let
// through.
func (b *block) present() columnSet {
	found := columnSet{}
	add := func(conds []*cond, only int) {
		for _, c := range conds {
			if c.node == nil {
				continue
			}
			for p := range b.scope.rejected(c.node, false) {
				if only < 0 || p.src == only {
					found[p] = true
				}
			}
		}
	}
	add(b.conds, -1)
	for i, s := range b.sources {
		add(s.on, i)
	}
	return found
}

// rejected returns columns that cannot be NULL if n is true, or with not, if it
// is false.
func (s *scope) rejected(n ast.ExprNode, not bool) columnSet {
	switch x := n.(type) {
	case *ast.ParenthesesExpr:
		return s.rejected(x.Expr, not)
	case *ast.UnaryOperationExpr:
		if x.Op == opcode.Not || x.Op == opcode.Not2 {
			return s.rejected(x.V, !not)
		}
	case *ast.BinaryOperationExpr:
		if x.Op == opcode.LogicAnd || x.Op == opcode.LogicOr {
			l, r := s.rejected(x.L, not), s.rejected(x.R, not)
			if (x.Op == opcode.LogicAnd) != not {
				maps.Copy(l, r)
			} else {
				maps.DeleteFunc(l, func(p place, _ bool) bool { return !r[p] })
			}
			return l
		}
		if _, compares := mirrored[x.Op]; compares || x.Op == opcode.NE {
			return s.strict(x.L, x.R)
		}
	case *ast.IsNullExpr:
		if x.Not != not {
			return s.strict(x.Expr)
		}
	case *ast.IsTruthExpr:
		if x.Not == not {
			return s.rejected(x.Expr, x.True == 0)
		}
	case *ast.PatternLikeOrIlikeExpr:
		return s.strict(x.Expr, x.Pattern)
	case *ast.PatternRegexpExpr:
		return s.strict(x.Expr, x.Pattern)
	case *ast.BetweenExpr:
		return s.strict(x.Expr)
	case *ast.PatternInExpr:
		if x.Sel == nil || x.Not == not {
			return s.strict(x.Expr)
		}
	}
	return columnSet{}
}

// strict returns columns that make one of list NULL if they are NULL.
func (s *scope) strict(list ...ast.ExprNode) columnSet {
	found := columnSet{}
	for _, n := range list {
		switch x := n.(type) {
		case *ast.ParenthesesExpr:
			maps.Copy(found, s.strict(x.Expr))
		case *ast.ColumnNameExpr:
			if src, col, err := s.find(x.Name); err == nil && src >= 0 {
				found[place{src, col}] = true
			}
		case *ast.UnaryOperationExpr:
			if x.Op == opcode.Minus || x.Op == opcode.Plus {
				maps.Copy(found, s.strict(x.V))
			}
		case *ast.BinaryOperationExpr:
			switch x.Op {
			case opcode.Plus, opcode.Minus, opcode.Mul, opcode.Div, opcode.Mod, opcode.IntDiv:
				maps.Copy(found, s.strict(x.L, x.R))
			}
		}
	}
	return found
}
