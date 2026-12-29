package sql

import (
	"slices"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file is about INSERT, REPLACE, UPDATE and DELETE ... RETURNING, which
// MariaDB has and MySQL does not. They return the rows that they changed.

// returning is the compiled clause.
type returning struct {
	*block
	src    int // the source that changes
	fields []*mysql.Field
}

// returned compiles the clause of a statement, what, that changes source src of s. It
// returns nil if there is none.
func (s *scope) returned(what string, fields []*ast.SelectField, src int) (*returning, error) {
	if len(fields) == 0 {
		return nil, nil
	}
	b := &block{sources: slices.Clone(s.block.sources)}
	r := &returning{block: b, src: src}
	in := &scope{planner: s.planner, block: b, visible: s.visible, returns: what}
	if err := in.selectList(fields); err != nil {
		return nil, err
	}
	for _, o := range b.out {
		o.field = b.fieldOf(o)
		r.fields = append(r.fields, o.field)
	}
	return r, nil
}

// oldValue compiles OLD_VALUE(column), which is what the row had before the
// UPDATE.
func (s *scope) oldValue(x *ast.FuncCallExpr) (*expr, error) {
	if len(x.Args) != 1 {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, x.FnName.O)
	}
	arg, err := s.compile(x.Args[0])
	if err != nil {
		return nil, err
	}
	return &expr{typ: arg.typ, src: -1, deps: arg.deps, eval: func(e *env) (store.Value, error) {
		before := *e
		if e.old != nil {
			before.rows = e.old
		}
		return arg.eval(&before)
	}}, nil
}

// resultFields returns the columns of the rows that a statement returns.
func resultFields(p plan) []*mysql.Field {
	var r *returning
	switch p := p.(type) {
	case *selectPlan:
		return p.fields
	case *insertPlan:
		r = p.returning
	case *updatePlan:
		r = p.returning
	case *deletePlan:
		r = p.returning
	}
	if r == nil {
		return nil
	}
	return r.fields
}

// returned collects the rows to return. It can be nil.
type returned struct {
	*returning
	x    *execution
	b    *resultBuilder
	into [][]store.Value
}

func (r *returning) start(x *execution, binary bool) *returned {
	if r == nil {
		return nil
	}
	return &returned{returning: r, x: x, b: &resultBuilder{fields: r.fields, binary: binary}}
}

// add returns a row of the only table.
func (r *returned) add(row store.Row) error {
	if r == nil {
		return nil
	}
	rows := make([]store.Row, len(r.sources))
	return r.changed(rows, row)
}

// changed returns what the clause makes of rows, in which now has replaced that
// of the table that changes.
func (r *returned) changed(rows []store.Row, now store.Row) error {
	if r == nil {
		return nil
	}
	e := &env{execution: r.x, rows: slices.Clone(rows), old: rows}
	e.rows[r.src] = now
	vals := make([]store.Value, len(r.out))
	if err := r.outputs(e, vals); err != nil {
		return err
	}
	if r.x.into != nil {
		r.into = append(r.into, vals)
	} else {
		r.b.add(vals)
	}
	return r.x.keep(vals)
}

// result returns the rows, or res if there is no such clause or INTO takes them.
func (r *returned) result(res *mysql.Result) (*mysql.Result, error) {
	switch {
	case r == nil:
		return res, nil
	case r.x.into != nil:
		return res, r.x.into(r.into)
	}
	rows := r.b.result()
	rows.InsertId = res.InsertId
	return rows, nil
}

// parseReturning parses what the parser does not know about the clause: that of
// REPLACE, and that after a SELECT, whose last table seems to have an alias. It
// returns nil if query is something else.
func (s *Session) parseReturning(query string) []ast.StmtNode {
	l := &lexer{text: query, mode: s.modes.parser}
	first := l.next()
	replaces := first.is("REPLACE")
	if !replaces && !first.is("INSERT") {
		return nil
	}
	from, to, depth := -1, -1, 0
	for t := l.next(); t.kind != 0; t = l.next() {
		switch {
		case t.kind == 'c' && t.text == "(":
			depth++
		case t.kind == 'c' && t.text == ")":
			depth--
		case depth == 0 && from < 0 && t.isOne("SELECT", "WITH"):
			from = t.at
		case depth == 0 && t.is("RETURNING"):
			to = t.at
		case depth == 0 && t.is("DUPLICATE"):
			from = -2 // the parser does know that
		}
	}
	if to < 0 {
		return nil
	}
	if from >= 0 {
		query = query[:from] + "(" + query[from:to] + ") " + query[to:]
	}
	if replaces {
		query = query[:first.at] + "INSERT " + query[first.at+len("REPLACE"):]
	}
	nodes, err := s.parseSQL(query)
	if err != nil || len(nodes) != 1 {
		return nil
	}
	x, isInsert := nodes[0].(*ast.InsertStmt)
	if !isInsert || replaces && (x.OnDuplicate != nil || x.IgnoreErr) {
		return nil
	}
	x.IsReplace = replaces
	return nodes
}

// returnsRows reports whether n has a RETURNING clause.
func returnsRows(n ast.StmtNode) bool {
	switch x := n.(type) {
	case *ast.InsertStmt:
		return len(x.Returning) > 0
	case *ast.UpdateStmt:
		return len(x.Returning) > 0
	case *ast.DeleteStmt:
		return len(x.Returning) > 0
	}
	return false
}
