package sql

import (
	"errors"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/format"

	"github.com/Percona-Lab/FunDB/internal/store"
)

func itoa(n int) string { return strconv.Itoa(n) }

func cmpOr(a, b string) string {
	if a != "" {
		return a
	}
	return b
}

func asMySQL(err error, my **mysql.MyError) bool { return errors.As(err, my) }

func newParser() *parser.Parser { return parser.New() }

// restored returns a statement as text, with all names quoted.
func restored(n ast.Node) (string, error) {
	var b strings.Builder
	flags := format.RestoreStringSingleQuotes | format.RestoreStringEscapeBackslash | format.RestoreKeyWordLowercase |
		format.RestoreNameBackQuotes | format.RestoreSpacesAroundBinaryOperation | format.RestoreStringWithoutDefaultCharset
	err := n.Restore(format.NewRestoreCtx(flags, &b))
	return b.String(), err
}

func (s *Session) createView(x *ast.CreateViewStmt) (*mysql.Result, error) {
	schema, name, err := s.tableName(x.ViewName)
	if err != nil {
		return nil, err
	}
	if params, _ := inspect(x.Select); params > 0 {
		return nil, mysql.NewError(1351, "View's SELECT contains a variable or parameter")
	}
	v := &variableFinder{}
	x.Select.Accept(v)
	if v.found {
		return nil, mysql.NewError(1351, "View's SELECT contains a variable or parameter")
	}
	c, err := s.catalog()
	if err != nil {
		return nil, err
	}
	if c.Schemas[schema] == nil {
		return nil, mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, schema)
	}
	p := &planner{session: s, catalog: c.Shared(), schema: s.schema}
	b, err := p.query(x.Select, nil)
	if err != nil {
		var my *mysql.MyError
		if asMySQL(err, &my) && my.Code == mysql.ER_NO_SUCH_TABLE {
			if _, onlyTemporary := (&planner{session: s, catalog: c, schema: s.schema}).query(x.Select, nil); onlyTemporary == nil {
				return nil, mysql.NewError(1352, "View's SELECT refers to a temporary table")
			}
		}
		return nil, err
	}
	def := store.Table{Collation: store.IgnoreCase, View: &store.View{Schema: s.schema, Algorithm: strings.ToUpper(x.Algorithm.String()),
		Security: strings.ToUpper(x.Security.String()), Definer: s.conn.GetUser() + "@%", Collation: s.collation, Listed: len(x.Cols) > 0}}
	if strings.Contains(strings.ToUpper(x.Text()), "CHECK OPTION") {
		def.View.Check = strings.ToUpper(x.CheckOption.String())
	}
	if def.View.Query, err = restored(x.Select); err != nil {
		return nil, err
	}
	for _, n := range x.Cols {
		def.View.Columns = append(def.View.Columns, n.O)
	}
	src := &source{}
	if err := src.columnsOf(b, def.View.Columns); err != nil {
		if x.Cols == nil { // MySQL makes such names unique
			err = nameApart(b, src)
		}
		if err != nil {
			return nil, err
		}
	}
	def.View.Columns = nil
	for i, col := range src.cols {
		if len([]rune(col.name)) > 64 {
			col.name = "Name_exp_" + itoa(i+1)
			def.View.Listed = true
		}
		d := columnFor(col.name, col.typ)
		if o := b.out[i]; o.src >= 0 && b.sources[o.src].table != nil {
			plain := *b.sources[o.src].table.Columns[o.col]
			d = &plain
			d.Name, d.AutoInc, d.Generated, d.NotNull = col.name, false, "", col.notNull
		}
		def.View.Columns = append(def.View.Columns, col.name)
		def.Columns = append(def.Columns, d)
	}
	err = s.db.PutView(schema, name, def, x.OrReplace)
	if errors.Is(err, store.ErrNotView) {
		return nil, mysql.NewError(mysql.ER_WRONG_OBJECT, "'"+schema+"."+name+"' is not VIEW")
	}
	if err != nil {
		return nil, ddlError(err, schema, name)
	}
	return ok(0, 0), nil
}

func nameApart(b *block, src *source) error {
	seen := map[string]bool{}
	src.cols = nil
	for _, o := range b.out {
		if seen[strings.ToLower(o.name)] {
			return mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, o.name)
		}
		seen[strings.ToLower(o.name)] = true
		src.cols = append(src.cols, sourceColumn{typ: o.typ, name: o.name})
	}
	return nil
}

type variableFinder struct{ found bool }

func (f *variableFinder) Enter(n ast.Node) (ast.Node, bool) {
	if _, isVariable := n.(*ast.VariableExpr); isVariable {
		f.found = true
	}
	return n, f.found
}

func (f *variableFinder) Leave(n ast.Node) (ast.Node, bool) { return n, true }

func (s *Session) dropViews(x *ast.DropTableStmt) (*mysql.Result, error) {
	var names [][2]string
	for _, t := range x.Tables {
		schema, name, err := s.tableName(t)
		if err != nil {
			return nil, err
		}
		names = append(names, [2]string{schema, name})
	}
	missing, err := s.db.DropViews(names, x.IfExists)
	switch {
	case errors.Is(err, store.ErrNotView):
		return nil, mysql.NewError(mysql.ER_WRONG_OBJECT, "'"+missing[0][0]+"."+missing[0][1]+"' is not VIEW")
	case errors.Is(err, store.ErrNoTable):
		return nil, unknownTables(missing)
	case err != nil:
		return nil, toMySQL(err)
	}
	for _, n := range missing {
		s.note("Note", mysql.ER_BAD_TABLE_ERROR, "Unknown table '"+n[0]+"."+n[1]+"'")
	}
	return ok(0, 0), nil
}

func unknownTables(names [][2]string) error {
	var q []string
	for _, m := range names {
		q = append(q, m[0]+"."+m[1])
	}
	return mysql.NewDefaultError(mysql.ER_BAD_TABLE_ERROR, strings.Join(q, ","))
}

// viewText is the statement that creates a view.
func viewText(t *store.Table) string {
	v := t.View
	name, host, _ := strings.Cut(v.Definer, "@")
	text := "CREATE ALGORITHM=" + v.Algorithm + " DEFINER=" + quoteName(name) + "@" + quoteName(host) + " SQL SECURITY " + v.Security + " VIEW " + quoteName(t.Name)
	if v.Listed {
		var names []string
		for _, n := range v.Columns {
			names = append(names, quoteName(n))
		}
		text += " (" + strings.Join(names, ",") + ")"
	}
	text += " AS " + v.Query
	if v.Check != "" {
		text += " WITH " + v.Check + " CHECK OPTION"
	}
	return text
}

// columnsOfView gives src the columns that the view had when it was created,
// although * may stand for more of them now.
func (src *source) columnsOfView(d *block, v *store.View) error {
	if v.Listed {
		return src.columnsOf(d, v.Columns)
	}
	out := make([]*output, 0, len(v.Columns))
	for i, name := range v.Columns {
		if i < len(d.out) && strings.EqualFold(d.out[i].name, name) {
			out = append(out, d.out[i])
			continue
		}
		at := slices.IndexFunc(d.out, func(o *output) bool { return strings.EqualFold(o.name, name) })
		if at < 0 {
			return errInvalidView
		}
		out = append(out, d.out[at])
	}
	d.out = out
	return src.columnsOf(d, nil)
}

var errInvalidView = errors.New("the view lacks a column")

// base makes src the table under a view that can be changed, with the names of
// the view's columns. It returns the view's own conditions.
func (s *scope) base(src *source, view *store.Table, depth int) (conds []*cond, err error) {
	fixed := func() error {
		return mysql.NewDefaultError(mysql.ER_NON_UPDATABLE_TABLE, src.alias, s.changing)
	}
	n, err := parseQuery(view.View.Query)
	if err != nil {
		return nil, err
	}
	x, isSelect := n.(*ast.SelectStmt)
	if !isSelect || x.With != nil || x.Distinct || x.GroupBy != nil || x.Having != nil || x.Limit != nil || x.From == nil || x.Kind != ast.SelectStmtKindSelect ||
		view.View.Algorithm == "TEMPTABLE" || depth > 32 || tables(x.From.TableRefs) != 1 {
		return nil, fixed()
	}
	from, isTable := x.From.TableRefs.Left.(*ast.TableSource)
	if !isTable {
		return nil, fixed()
	}
	name, isName := from.Source.(*ast.TableName)
	if !isName {
		return nil, fixed()
	}
	p := *s.planner
	p.schema, p.ctes, p.names = view.View.Schema, nil, nil
	t, err := p.resolve(name)
	if err != nil {
		return nil, mysql.NewDefaultError(mysql.ER_VIEW_INVALID, view.Schema, view.Name)
	}
	s.uses = append(s.uses, t)
	inner := &source{alias: cmpOr(from.AsName.O, name.Name.O), schema: t.Schema}
	at := len(s.block.sources)
	if t.View != nil {
		if conds, err = s.base(inner, t, depth+1); err != nil {
			return nil, err
		}
	} else {
		inner.table = t
		inner.cols = tableColumns(t)
		inner.used = make([]bool, len(t.Columns))
	}
	in := &scope{planner: &p, block: &block{}, clause: "where clause", low: at}
	in.block.sources = append(slices.Clone(s.block.sources), inner)
	if x.Where != nil {
		more, err := in.conjuncts(nil, x.Where)
		if err != nil {
			return nil, err
		}
		conds = append(conds, more...)
		if view.View.Check != "" {
			for _, c := range more {
				src.checks = append(src.checks, c.expr)
			}
		}
	}
	if view.View.Check == "CASCADED" {
		src.checks = nil
		for _, c := range conds {
			src.checks = append(src.checks, c.expr)
		}
	} else {
		src.checks = append(src.checks, inner.checks...)
	}
	src.table, src.used, src.schema = inner.table, inner.used, view.Schema
	src.cols = slices.Clone(inner.cols)
	for i := range src.cols {
		src.cols[i].hidden = true
	}
	number := 0
	show := func(col int) {
		if number < len(view.View.Columns) && src.cols[col].hidden {
			src.cols[col].hidden, src.cols[col].name = false, view.View.Columns[number]
			src.columns = append(src.columns, col)
		}
		number++
	}
	for _, f := range x.Fields.Fields {
		if f.WildCard != nil {
			for i, c := range inner.cols {
				if !c.hidden && !c.invisible {
					show(i)
				}
			}
			continue
		}
		c, isColumn := f.Expr.(*ast.ColumnNameExpr)
		if !isColumn {
			if hasAggregate(f.Expr) {
				return nil, fixed()
			}
			number++ // cannot be changed or, for now, read here
			continue
		}
		_, col, err := in.find(c.Name)
		if err != nil || col < 0 {
			return nil, cmpError(err, fixed())
		}
		show(col)
	}
	return conds, nil
}

func cmpError(a, b error) error {
	if a != nil {
		return a
	}
	return b
}

func tableColumns(t *store.Table) (cols []sourceColumn) {
	for _, c := range t.Columns {
		cols = append(cols, sourceColumn{typ: columnType(c), name: c.Name, hidden: c.Hidden, invisible: c.Invisible})
	}
	return cols
}

type aggregateFinder struct{ found bool }

func (f *aggregateFinder) Enter(n ast.Node) (ast.Node, bool) {
	switch n.(type) {
	case *ast.AggregateFuncExpr, *ast.WindowFuncExpr:
		f.found = true
	}
	return n, f.found
}

func (f *aggregateFinder) Leave(n ast.Node) (ast.Node, bool) { return n, true }

func hasAggregate(n ast.Node) bool {
	f := &aggregateFinder{}
	n.Accept(f)
	return f.found
}
