package sql

import (
	"slices"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// member is one SELECT of a UNION.
type member struct {
	*block
	all bool // UNION ALL: may add rows that are already there
}

// unionBlock plans a UNION as a SELECT of all rows from a computed source, so
// that ORDER BY and LIMIT work as usual.
func (p *planner) unionBlock(x *ast.SetOprStmt) (*block, error) {
	if x.With != nil || x.SelectList.With != nil {
		return nil, unsupported("WITH")
	}
	members, err := p.members(x.SelectList)
	if err != nil {
		return nil, err
	}
	src := &source{}
	for i, o := range members[0].out {
		t := o.typ
		for _, m := range members[1:] {
			if len(m.out) != len(members[0].out) {
				return nil, mysql.NewDefaultError(mysql.ER_WRONG_NUMBER_OF_COLUMNS_IN_SELECT)
			}
			t = merge(t, m.out[i].typ)
		}
		src.cols = append(src.cols, sourceColumn{typ: t, name: o.name})
	}
	src.used = make([]bool, len(src.cols))
	src.virtual = func(x *execution, _ []bool) (rows []store.Row, err error) {
		seen := map[string]bool{}
		for _, m := range members {
			err := m.run(x, nil, func(_ *env, vals []store.Value) error {
				row := make(store.Row, len(vals))
				for i, v := range vals {
					t := src.cols[i].typ
					if v = t.coerce(v); v.K == store.Decimal {
						v = v.Rescale(t.scale)
					}
					row[i] = v
				}
				rows = append(rows, row)
				return nil
			})
			if err != nil {
				return nil, err
			}
			if !m.all { // applies to everything so far
				clear(seen)
				rows = slices.DeleteFunc(rows, func(r store.Row) bool {
					var key []byte
					for _, v := range r {
						key = appendWeight(key, v, false)
					}
					dup := seen[string(key)]
					seen[string(key)] = true
					return dup
				})
			}
		}
		return rows, nil
	}
	b := &block{sources: []*source{src}, order: []int{0}}
	s := &scope{planner: p, block: b}
	if err := s.selectList([]*ast.SelectField{{WildCard: &ast.WildCardField{}}}); err != nil {
		return nil, err
	}
	if x.OrderBy != nil {
		s.clause = "order clause"
		for _, item := range x.OrderBy.Items {
			e, err := s.byItem(item.Expr)
			if err != nil {
				return nil, err
			}
			b.orderBy = append(b.orderBy, orderKey{e, item.Desc})
		}
	}
	s.clause = "limit clause"
	if err := s.limits(x.Limit); err != nil {
		return nil, err
	}
	b.join(nil, true)
	for _, o := range b.out {
		o.field = typeField(o.name, o.typ)
	}
	return b, nil
}

func (p *planner) members(list *ast.SetOprSelectList) ([]member, error) {
	var out []member
	for _, n := range list.Selects {
		var op *ast.SetOprType
		var b *block
		var err error
		switch x := n.(type) {
		case *ast.SelectStmt:
			op = x.AfterSetOperator
			b, err = p.selectBlock(x, nil)
		case *ast.SetOprSelectList: // in parentheses
			op = x.AfterSetOperator
			b, err = p.unionBlock(&ast.SetOprStmt{SelectList: x, OrderBy: x.OrderBy, Limit: x.Limit})
		default:
			err = unsupported("this kind of UNION")
		}
		if err != nil {
			return nil, err
		}
		m := member{block: b, all: true}
		if op != nil {
			switch *op {
			case ast.Union:
				m.all = false
			case ast.UnionAll:
			default:
				return nil, unsupported("INTERSECT and EXCEPT")
			}
		}
		out = append(out, m)
	}
	return out, nil
}
