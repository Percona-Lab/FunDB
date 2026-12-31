package sql

import (
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// maxRecursion is MySQL's default for cte_max_recursion_depth.
const maxRecursion = 1000

// cte is a common table expression.
type cte struct {
	name  string
	names []string // of the columns, if given
	query ast.Node
	*block
	cols []sourceColumn
	// open tells that the expression is being defined: its name then stands for
	// the rows that the last round has added.
	open  bool
	refs  int // in the SELECT being planned
	outer *scope
}

// cte returns the common table expression that n names, if any.
func (p *planner) cte(n *ast.TableName) *cte {
	if n.Schema.O != "" {
		return nil
	}
	for _, c := range slices.Backward(p.ctes) {
		if strings.EqualFold(c.name, n.Name.O) {
			return c
		}
	}
	return nil
}

func (s *scope) addCTE(src *source, c *cte) error {
	src.shared = true
	if c.open {
		if c.block == nil && c.cols == nil {
			return mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, s.schema, c.name)
		}
		c.refs++
		src.cols = c.cols
		src.round, src.shared, src.common = c, false, c.name
		return s.append(src)
	}
	src.derived, src.common = c.block, c.name
	if c.block.correlated { // the enclosing block may be another one here
		p := *s.planner
		p.ctes = p.ctes[:slices.Index(p.ctes, c)]
		again := &cte{name: c.name, names: c.names, query: c.query}
		if err := p.define(again, s.outer, c.recursive()); err != nil {
			return err
		}
		src.derived, src.shared, src.outside = again.block, false, true
		s.contains(again.block)
	}
	src.derived.readers = append(src.derived.readers, src)
	src.cols = slices.Clone(c.cols)
	return s.append(src)
}

type tableFinder struct {
	name  string
	found bool
	all   bool // count all of them
	count int
}

func (f *tableFinder) Enter(n ast.Node) (ast.Node, bool) {
	if t, isTable := n.(*ast.TableName); isTable && t.Schema.O == "" && strings.EqualFold(t.Name.O, f.name) {
		f.found = true
		f.count++
	}
	return n, f.found && !f.all
}

func (f *tableFinder) Leave(n ast.Node) (ast.Node, bool) { return n, true }

func mentions(n ast.Node, table string) bool {
	f := &tableFinder{name: table}
	n.Accept(f)
	return f.found
}

func (c *cte) recursive() bool { return mentions(c.query, c.name) }

// with defines the expressions of a WITH clause. The function returned forgets
// them again.
func (p *planner) with(w *ast.WithClause, outer *scope) (func(), error) {
	before := p.ctes
	forget := func() { p.ctes = before }
	if w == nil {
		return forget, nil
	}
	p.ctes = slices.Clone(before)
	for _, x := range w.CTEs {
		c := &cte{name: x.Name.O, query: x.Query.Query}
		if slices.ContainsFunc(p.ctes[len(before):], func(o *cte) bool { return strings.EqualFold(o.name, c.name) }) {
			forget()
			return forget, mysql.NewDefaultError(mysql.ER_NONUNIQ_TABLE, c.name)
		}
		for _, n := range x.ColNameList {
			c.names = append(c.names, n.O)
		}
		if err := p.define(c, outer, w.IsRecursive && c.recursive()); err != nil {
			forget()
			return forget, err
		}
		p.ctes = append(p.ctes, c)
	}
	return forget, nil
}

func (p *planner) define(c *cte, outer *scope, recursive bool) (err error) {
	if recursive {
		return p.recursive(c, outer)
	}
	if c.block, err = p.query(c.query, outer); err != nil {
		return err
	}
	src := &source{}
	err = src.columnsOf(c.block, c.names)
	c.cols = src.cols
	return err
}

// alone returns a SELECT without the parentheses around it.
func alone(n ast.Node) ast.Node {
	if l, isList := n.(*ast.SetOprSelectList); isList && len(l.Selects) == 1 && l.With == nil && l.Limit == nil && l.OrderBy == nil {
		return alone(l.Selects[0])
	}
	return n
}

// named counts how often a FROM clause names the table, not in subqueries, and
// tells whether it is where another table has to be read before it.
func (c *cte) named(n ast.ResultSetNode, right, straight bool) (count int, second bool) {
	switch x := n.(type) {
	case *ast.Join:
		if x.Right == nil {
			return c.named(x.Left, right, straight)
		}
		l, l2 := c.named(x.Left, right || x.Tp == ast.RightJoin, straight)
		r, r2 := c.named(x.Right, right || x.Tp == ast.LeftJoin || x.StraightJoin, straight)
		return l + r, l2 || r2
	case *ast.TableSource:
		if t, isTable := x.Source.(*ast.TableName); isTable && t.Schema.L == "" && strings.EqualFold(t.Name.O, c.name) {
			return 1, right
		}
		if j, isJoin := x.Source.(*ast.Join); isJoin {
			return c.named(j, right, straight)
		}
	}
	return 0, false
}

// first reports whether the FROM clause begins with the table.
func (c *cte) first(n ast.ResultSetNode) bool {
	for {
		j, isJoin := n.(*ast.Join)
		if !isJoin {
			break
		}
		n = j.Left
	}
	count, _ := c.named(n, false, false)
	return count == 1
}

func cteError(code uint16, name, text string) error {
	return mysql.NewError(code, "Recursive Common Table Expression '"+name+"' "+text)
}

// cteRound is what the last round of a recursive WITH added.
type cteRound struct {
	cte    *cte
	rows   []store.Row
	around *cteRound // of another WITH
}

// lastRound returns the rows for the reference to c in its recursive part.
func (e *env) lastRound(c *cte) []store.Row {
	for ; e != nil; e = e.outer {
		for r := e.round; r != nil; r = r.around {
			if r.cte == c {
				return r.rows
			}
		}
	}
	return nil
}

// recursive plans a common table expression that reads itself: the SELECTs
// that do not are run once, the others until they add no rows.
func (p *planner) recursive(c *cte, outer *scope) error {
	x, isUnion := c.query.(*ast.SetOprStmt)
	if !isUnion {
		return cteError(3573, c.name, "should contain a UNION")
	}
	if x.With != nil {
		forget, err := p.with(x.With, outer)
		if err != nil {
			return err
		}
		defer forget()
	}
	selects := x.SelectList.Selects
	split := slices.IndexFunc(selects, func(n ast.Node) bool { return mentions(n, c.name) })
	if split == 0 {
		return cteError(3574, c.name, "should have one or more non-recursive query blocks followed by one or more recursive ones")
	}
	if x.OrderBy != nil {
		return unsupported("ORDER BY over UNION in recursive Common Table Expression")
	}
	seed, err := p.members(&ast.SetOprSelectList{Selects: selects[:split]}, outer, false)
	if err != nil {
		return err
	}
	cols, err := unionColumns(seed)
	if err != nil {
		return err
	}
	named := &source{}
	if err := named.columnsOf(&block{out: outputsOf(cols)}, c.names); err != nil {
		return err
	}
	c.cols = named.cols
	for i := range c.cols {
		c.cols[i].notNull = false
	}
	c.open = true
	p.ctes = append(p.ctes, c)
	defer func() { c.open, p.ctes = false, p.ctes[:len(p.ctes)-1] }()
	var steps []member
	for _, n := range selects[split:] {
		n = alone(n)
		if sel, isSelect := n.(*ast.SelectStmt); isSelect {
			if !mentions(n, c.name) {
				return cteError(3574, c.name, "should have one or more non-recursive query blocks followed by one or more recursive ones")
			}
			if sel.OrderBy != nil || sel.Limit != nil || sel.Distinct {
				return mysql.NewError(1235, "This version of MySQL doesn't yet support 'ORDER BY / LIMIT / SELECT DISTINCT in recursive query block of Common Table Expression'")
			}
		}
		if sel, isSelect := n.(*ast.SelectStmt); isSelect {
			if sel.GroupBy != nil {
				return cteError(3575, c.name, "can contain neither aggregation nor window functions in recursive query block")
			}
			direct, second := 0, false
			if sel.From != nil {
				direct, second = c.named(sel.From.TableRefs, false, false)
			}
			f := &tableFinder{name: c.name, all: true}
			n.Accept(f)
			if direct != 1 || f.count != 1 {
				return mysql.NewError(3577, "In recursive query block of Recursive Common Table Expression '"+c.name+"', the recursive table must be referenced only once, and not in any subquery")
			}
			if second || sel.SelectStmtOpts != nil && sel.SelectStmtOpts.StraightJoin && !c.first(sel.From.TableRefs) {
				return mysql.NewError(3576, "In recursive query block of Recursive Common Table Expression '"+c.name+"', the recursive table must neither be in the right argument of a LEFT JOIN, nor be forced to be non-first with join order hints")
			}
		}
		c.refs = 0
		m, err := p.members(&ast.SetOprSelectList{Selects: []ast.Node{n}}, outer, false)
		if err != nil {
			return err
		}
		if c.refs != 1 {
			return cteError(3577, c.name, "must be referenced only once, and not in any subquery")
		}
		if m[0].grouped || len(m[0].windows) > 0 {
			return cteError(3575, c.name, "can contain neither aggregation nor window functions in recursive query block")
		}
		if len(m[0].out) != len(c.cols) {
			return mysql.NewDefaultError(mysql.ER_WRONG_NUMBER_OF_COLUMNS_IN_SELECT)
		}
		steps = append(steps, m[0])
	}
	cols = c.cols
	stop := func(*execution) (uint64, error) { return 0, nil }
	if x.Limit != nil && x.OrderBy == nil {
		ls := &scope{planner: p, block: &block{}, clause: "limit clause"}
		if err := ls.limits(x.Limit); err != nil {
			return err
		}
		stop = func(x *execution) (uint64, error) { // rows after which to stop
			e := &env{execution: x}
			limit, err := rowCount(ls.block.limit, e, 0)
			if err != nil {
				return 0, err
			}
			offset, err := rowCount(ls.block.offset, e, 0)
			return limit + offset, err
		}
	}
	rows := func(x *execution, outer *env) (rows []store.Row, err error) {
		enough, err := stop(x)
		if err != nil {
			return nil, err
		}
		all := &rowBag{cols: cols}
		for _, m := range seed {
			if err := all.add(x, outer, m); err != nil {
				return nil, err
			}
		}
		seen := map[string]bool{}
		distinct := slices.ContainsFunc(steps, func(m member) bool { return m.op == ast.Union })
		fresh := all.rows
		if distinct {
			if fresh, err = distinctRows(x, fresh, seen); err != nil {
				return nil, err
			}
		}
		limit := "cte_max_recursion_depth"
		if x.session.maria() {
			limit = "max_recursive_iterations"
		}
		depth, err := x.session.number(limit)
		if err != nil {
			return nil, err
		}
		for round := int64(1); len(fresh) > 0; round++ {
			if rows = append(rows, fresh...); enough > 0 && uint64(len(rows)) >= enough {
				break
			}
			if err := x.check(); err != nil {
				return nil, err
			}
			// Other rows of the enclosing block can be in another round of
			// theirs at the same time, so the rows are kept in the env.
			around := &env{execution: x}
			if outer != nil {
				*around = *outer
				around.stack = nil
			}
			around.round = &cteRound{c, fresh, around.round}
			next := &rowBag{cols: cols, strict: true}
			for _, m := range steps {
				if err := next.add(x, around, m); err != nil {
					return nil, err
				}
			}
			if fresh = next.rows; distinct {
				if fresh, err = distinctRows(x, fresh, seen); err != nil {
					return nil, err
				}
			}
			if round >= depth && len(fresh) > 0 && x.session.maria() {
				x.warn("Warning", 1931, "Query execution was interrupted. The query exceeded max_recursive_iterations = "+itoa(int(depth))+". The query result may be incomplete")
				break
			}
			if round > depth && len(fresh) > 0 {
				return nil, mysql.NewError(3636, "Recursive query aborted after "+itoa(int(depth)+1)+" iterations. Try increasing @@cte_max_recursion_depth to a larger value.")
			}
		}
		return rows, nil
	}
	if c.block, err = p.computed(cols, rows, nil, x.Limit); err != nil {
		return err
	}
	c.block.plan()
	c.block.sources[0].parts = append(seed, steps...)
	for _, m := range append(seed, steps...) {
		if m.correlated {
			c.block.inherit(m.block)
		}
	}
	return err
}

// parseQuery parses the text of a view.
func parseQuery(text string) (ast.Node, error) {
	n, err := parseOne(text)
	return n, err
}
