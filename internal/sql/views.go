package sql

import (
	"errors"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/format"
	"github.com/pingcap/tidb/pkg/parser/opcode"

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
	return polished(b.String()), err
}

// polished replaces what the parser's package writes in another way than MySQL.
func polished(text string) string {
	var b strings.Builder
	for i := 0; i < len(text); i++ {
		switch c := text[i]; {
		case c == '\'' || c == '`':
			end := i + 1
			for ; end < len(text) && text[end] != c; end++ {
				if c == '\'' && text[end] == '\\' {
					end++
				}
			}
			b.WriteString(text[i:min(end+1, len(text))])
			i = end
		case strings.HasPrefix(text[i:], " partition(`"):
			b.WriteString(" PARTITION (")
			i += len(" partition(") - 1
		case strings.HasPrefix(text[i:], " != "):
			b.WriteString(" <> ")
			i += 3
		case strings.HasPrefix(text[i:], ", "):
			b.WriteByte(',')
			i++
		case strings.HasPrefix(text[i:], "_UTF8MB4'"):
			b.WriteString("_utf8mb4")
			i += 7
		default:
			b.WriteByte(c)
		}
	}
	return b.String()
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
	p := &planner{session: s, catalog: c.Shared(), access: s.accessIn(c), schema: s.schema, origin: map[*ast.ColumnName]sourceColumn{}, blocks: map[*ast.SelectStmt]*block{}}
	b, err := p.query(x.Select, nil)
	if err != nil {
		var my *mysql.MyError
		if asMySQL(err, &my) && my.Code == mysql.ER_NO_SUCH_TABLE {
			if _, onlyTemporary := (&planner{session: s, catalog: c, access: s.accessIn(c), schema: s.schema}).query(x.Select, nil); onlyTemporary == nil {
				return nil, mysql.NewError(1352, "View's SELECT refers to a temporary table")
			}
		}
		return nil, err
	}
	definer := s.acting.name.String()
	if d := x.Definer; d != nil && !d.CurrentUser {
		definer = d.Username + "@" + d.Hostname
	}
	if err := s.mayDefine(definer); err != nil {
		return nil, err
	}
	def := store.Table{Collation: store.IgnoreCase, View: &store.View{Schema: s.schema, Algorithm: strings.ToUpper(x.Algorithm.String()),
		Security: strings.ToUpper(x.Security.String()), Definer: definer, Collation: s.collation, Listed: len(x.Cols) > 0}}
	if strings.Contains(strings.ToUpper(x.Text()), "CHECK OPTION") {
		def.View.Check = strings.ToUpper(x.CheckOption.String())
	}
	for _, n := range x.Cols {
		def.View.Columns = append(def.View.Columns, n.O)
	}
	src := &source{}
	if err := src.columnsOf(b, def.View.Columns); err != nil {
		if x.Cols == nil { // MySQL makes such names unique
			err = nameApart(b, src, s.unnamed())
			for first := b; err == nil && len(first.sources) == 1 && first.sources[0].parts != nil; { // a UNION
				first = first.sources[0].parts[0].block
				for i, o := range first.out {
					o.name = b.out[i].name
				}
			}
		}
		if err != nil {
			return nil, err
		}
	}
	if def.View.Query, err = spelled(x.Select, p.blocks, p.origin); err != nil {
		return nil, err
	}
	def.View.Columns = nil
	for i, col := range src.cols {
		if len([]rune(col.name)) > 64 {
			col.name = s.unnamed() + itoa(i+1)
			def.View.Listed = true
		}
		d := withDefault(s.modes, columnFor(col.name, col.typ))
		if o := b.out[i]; o.src >= 0 && b.sources[o.src].table != nil {
			plain := *b.sources[o.src].table.Columns[o.col]
			d = &plain
			d.Name, d.AutoInc, d.Generated, d.NotNull = col.name, false, "", col.notNull
		}
		def.View.Columns = append(def.View.Columns, col.name)
		def.Columns = append(def.Columns, d)
	}
	if mergeable := len(b.sources) > 0 && b.sources[0].parts == nil && !b.grouped && !b.distinct && b.limit == nil && b.windows == nil; def.View.Algorithm == "MERGE" && !mergeable {
		def.View.Algorithm = "UNDEFINED"
		s.note("Warning", 1354, "View merge algorithm can't be used here for now (assumed undefined algorithm)")
	}
	if def.View.Check != "" {
		probe := def
		probe.Schema, probe.Name = schema, name
		if !p.updatable(&probe) {
			return nil, mysql.NewError(1368, "CHECK OPTION on non-updatable view '"+schema+"."+name+"'")
		}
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

func nameApart(b *block, src *source, prefix string) error {
	src.cols = nil
	at := func(name string, below int) int {
		return slices.IndexFunc(b.out[:below], func(o *output) bool { return strings.EqualFold(o.name, name) })
	}
	rename := func(o *output) {
		for n, base := 0, o.name; ; n++ {
			name := prefix + base
			if n > 0 {
				name = prefix + itoa(n) + "_" + base
			}
			if at(name, len(b.out)) < 0 {
				o.name = name
				return
			}
		}
	}
	for i, o := range b.out {
		if o.name == "" || !o.generated && (o.name == "" || strings.HasSuffix(o.name, " ")) {
			return mysql.NewDefaultError(mysql.ER_WRONG_COLUMN_NAME, o.name)
		}
		switch before := at(o.name, i); {
		case before < 0:
		case o.generated:
			rename(o)
		case b.out[before].generated:
			rename(b.out[before])
		default:
			return mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, o.name)
		}
	}
	for _, o := range b.out {
		src.cols = append(src.cols, sourceColumn{typ: o.typ, name: o.name})
	}
	return nil
}

// spelling names the results of the queries that rows come from, not those of
// subqueries in expressions.
type spelling struct {
	blocks map[*ast.SelectStmt]*block
	with   *ast.SubqueryExpr
}

func (v *spelling) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.CommonTableExpression:
		v.with = x.Query
	case *ast.SubqueryExpr:
		return n, x != v.with
	case *ast.SelectStmt:
		if b := v.blocks[x]; b != nil && x.Fields != nil && x.Kind == ast.SelectStmtKindSelect {
			nameFields(x, b)
		}
	}
	return n, false
}

// Leave replaces positions in ORDER BY of a UNION by names.
func (v *spelling) Leave(n ast.Node) (ast.Node, bool) {
	x, isUnion := n.(*ast.SetOprStmt)
	if !isUnion || x.OrderBy == nil {
		return n, true
	}
	first, isSelect := x.SelectList.Selects[0].(*ast.SelectStmt)
	for _, item := range x.OrderBy.Items {
		at, isPosition := item.Expr.(*ast.PositionExpr)
		if isPosition && isSelect && first.Fields != nil && at.N > 0 && at.N <= len(first.Fields.Fields) {
			if name := first.Fields.Fields[at.N-1].AsName; name.O != "" {
				item.Expr = &ast.ColumnNameExpr{Name: &ast.ColumnName{Name: name}}
			}
		}
	}
	return n, true
}

func nameFields(x *ast.SelectStmt, b *block) {
	var fields []*ast.SelectField
	at := 0
	for _, f := range x.Fields.Fields {
		if f.WildCard == nil {
			if at < len(b.out) && !b.out[at].star {
				f.AsName = ast.NewCIStr(b.out[at].name)
			}
			at++
			fields = append(fields, f)
			continue
		}
		for ; at < len(b.out) && b.out[at].star; at++ {
			o := b.out[at]
			if o.src < 0 || b.sources[o.src].joined {
				fields = append(fields, f)
				for ; at < len(b.out) && b.out[at].star; at++ {
				}
				break
			}
			src := b.sources[o.src]
			fields = append(fields, &ast.SelectField{AsName: ast.NewCIStr(o.name),
				Expr: &ast.ColumnNameExpr{Name: &ast.ColumnName{Table: ast.NewCIStr(src.alias), Name: ast.NewCIStr(src.cols[o.col].name)}}})
		}
	}
	x.Fields.Fields = fields
}

// spelled makes the query of a view as explicit as MySQL stores it: with the
// table of every column, a name for each result and all parentheses. The plans in
// blocks tell what the names stand for.
func spelled(n ast.Node, blocks map[*ast.SelectStmt]*block, origin map[*ast.ColumnName]sourceColumn) (string, error) {
	for col, is := range origin {
		if is.alias != "" {
			col.Table, col.Schema, col.Name = ast.NewCIStr(is.alias), ast.CIStr{}, ast.NewCIStr(is.name)
		}
	}
	n.Accept(&spelling{blocks: blocks})
	var joins []*ast.Join
	n.Accept(parentheses{&joins})
	return restoredView(n, joins)
}

// parentheses puts them around all operators, and marks the names that AS
// gives with a character that restoredView replaces.
type parentheses struct{ joins *[]*ast.Join }

const asMark, joinMark = "\x01", "\x02"

func (p parentheses) Enter(n ast.Node) (ast.Node, bool) { return n, false }

func (p parentheses) Leave(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.BinaryOperationExpr, *ast.BetweenExpr, *ast.PatternLikeOrIlikeExpr, *ast.PatternRegexpExpr, *ast.IsNullExpr, *ast.IsTruthExpr, *ast.CaseExpr:
		return &ast.ParenthesesExpr{Expr: x.(ast.ExprNode)}, true
	case *ast.PatternInExpr:
		if x.Sel == nil {
			return &ast.ParenthesesExpr{Expr: x}, true
		}
	case *ast.UnaryOperationExpr:
		if _, isColumn := x.V.(*ast.ColumnNameExpr); isColumn && x.Op == opcode.Minus {
			x.V = &ast.ParenthesesExpr{Expr: x.V}
		}
		if x.Op == opcode.Not || x.Op == opcode.Not2 {
			inner := x.V
			if p, isParentheses := inner.(*ast.ParenthesesExpr); isParentheses {
				inner = p.Expr
			}
			switch inner.(type) {
			case *ast.ColumnNameExpr:
				return &ast.ParenthesesExpr{Expr: &ast.BinaryOperationExpr{Op: opcode.EQ, L: ast.NewValueExpr(0, "", ""), R: inner}}, true
			}
			return &ast.ParenthesesExpr{Expr: x}, true
		}
	case *ast.AggregateFuncExpr:
		if v, isValue := x.Args[0].(ast.ValueExpr); isValue && strings.EqualFold(x.F, "count") && len(x.Args) == 1 && v.GetValue() != nil {
			x.Args[0] = ast.NewValueExpr(0, "", "")
		}
	case *ast.WindowFuncExpr:
		if len(x.Args) == 1 && strings.EqualFold(x.Name, "count") {
			if v, isValue := x.Args[0].(ast.ValueExpr); isValue && v.GetValue() != nil {
				x.Args[0] = ast.NewValueExpr(0, "", "")
			}
		}
	case *ast.ParenthesesExpr:
		switch x.Expr.(type) { // which need none, or have their own
		case *ast.ParenthesesExpr, *ast.FuncCallExpr, *ast.FuncCastExpr, *ast.ColumnNameExpr, ast.ValueExpr:
			return x.Expr, true
		}
	case *ast.SelectField:
		if x.AsName.O != "" {
			x.AsName = ast.NewCIStr(asMark + x.AsName.O)
		}
	case *ast.TableSource:
		if x.AsName.O != "" {
			x.AsName = ast.NewCIStr(joinMark + x.AsName.O)
		}
	case *ast.TableRefsClause:
		if j := x.TableRefs; j != nil && j.Right != nil && plainJoin(j) {
			*p.joins = append(*p.joins, j)
			x.TableRefs = &ast.Join{Left: &ast.TableSource{Source: &ast.TableName{Name: ast.NewCIStr(joinMark + itoa(len(*p.joins)-1))}}}
		}
	}
	return n, true
}

func plainJoin(j *ast.Join) bool {
	if j.NaturalJoin || len(j.Using) > 0 {
		return false
	}
	for _, side := range []ast.ResultSetNode{j.Left, j.Right} {
		if in, isJoin := side.(*ast.Join); isJoin && !plainJoin(in) {
			return false
		}
	}
	return true
}

var (
	nextCTE       = regexp.MustCompile("\\),(`[^`]*`) as \\(")
	windowClauses = regexp.MustCompile("partition by|order by|rows|range|unbounded|preceding|following|between|\\band\\b|current row|interval")
)

// windowsAsMySQL writes OVER (..) with the capitals and spaces of MySQL.
func windowsAsMySQL(text string) string {
	const over = " over ("
	if !strings.Contains(text, over) {
		return text
	}
	var b strings.Builder
	depth, clauses := 0, "" // within a window, whose keywords clauses collects
	for len(text) > 0 {
		if c := text[0]; c == '\'' || c == '"' || c == '`' {
			end := strings.IndexByte(text[1:], c) + 2
			if end < 2 {
				end = len(text)
			}
			b.WriteString(text[:end])
			text = text[end:]
			continue
		}
		if depth == 0 && strings.HasPrefix(text, over) {
			b.WriteString(" OVER (")
			text, depth, clauses = text[len(over):], 1, ""
			continue
		}
		end := strings.IndexAny(text[1:], "'\"`() ") + 1
		if end < 1 {
			end = len(text)
		}
		if depth == 1 && text[0] != '(' && text[0] != ')' {
			if end = strings.IndexAny(text[1:], "'\"`()") + 1; end < 1 {
				end = len(text)
			}
			words := windowClauses.ReplaceAllStringFunc(text[:end], strings.ToUpper)
			b.WriteString(words)
			clauses += words
			text = text[end:]
			continue
		}
		if depth > 0 && text[0] == '(' {
			depth++
		} else if depth > 0 && text[0] == ')' {
			if depth--; depth == 0 {
				if clauses != "" && !strings.Contains(clauses, "ROWS") && !strings.Contains(clauses, "RANGE") {
					b.WriteByte(' ')
				}
				b.WriteString(") ")
				text = text[1:]
				continue
			}
		}
		b.WriteString(text[:end])
		text = text[end:]
	}
	return b.String()
}

// restoredView returns the query of a view as MySQL writes it.
func restoredView(n ast.Node, joins []*ast.Join) (string, error) {
	text, err := restored(n)
	if err != nil {
		return "", err
	}
	for i := len(joins) - 1; i >= 0; i-- {
		j, err := joinText(joins[i])
		if err != nil {
			return "", err
		}
		text = strings.Replace(text, "`"+joinMark+itoa(i)+"`", j, 1)
	}
	text = nextCTE.ReplaceAllString(windowsAsMySQL(text), "), $1 as (")
	return strings.NewReplacer("exists (select", "exists(select", " as `"+asMark, " AS `", " as `"+joinMark, " `").Replace(text), nil
}

func joinText(n ast.ResultSetNode) (string, error) {
	j, isJoin := n.(*ast.Join)
	if !isJoin {
		return restored(n)
	}
	left, err := joinText(j.Left)
	if err != nil || j.Right == nil {
		return left, err
	}
	right, err := joinText(j.Right)
	if err != nil {
		return "", err
	}
	word := " join "
	switch {
	case j.Tp == ast.LeftJoin:
		word = " left join "
	case j.Tp == ast.RightJoin:
		left, right, word = right, left, " left join "
	case j.StraightJoin:
		word = " straight_join "
	}
	text := left + word + right
	if j.On != nil {
		on, err := restored(j.On.Expr)
		if err != nil {
			return "", err
		}
		text += " on(" + on + ")"
	}
	return "(" + text + ")", nil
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

// viewQuery is the query of a view as its author wrote it.
func (s *Session) viewQuery(v *store.View) string {
	return systemTimeText(s.expression(s.jsonTables(namedColumns(v.Query))))
}

// viewText is the statement that creates a view.
// namedColumns shows what rewrite made of (SELECT ...) AS t (a, b) that way
// again.
func namedColumns(query string) string {
	const begin = "(with `columns named` ("
	for {
		i := strings.LastIndex(query, begin) // the innermost
		if i < 0 {
			return query
		}
		var toks []token
		l := &lexer{text: query, at: i}
		for t := l.next(); t.kind != 0; t = l.next() {
			toks = append(toks, t)
		}
		closing := func(at int) int {
			for depth := 0; at < len(toks); at++ {
				if toks[at].text == "(" {
					depth++
				} else if toks[at].text == ")" {
					if depth--; depth == 0 {
						return at
					}
				}
			}
			return -1
		}
		names := closing(3)
		if names < 0 {
			return query
		}
		inner, end := closing(names+2), closing(0)
		if inner < 0 || end < 0 || end+1 >= len(toks) {
			return query
		}
		alias := toks[end+1]
		after := alias.at + len(alias.text)
		query = query[:i] + query[toks[names+2].at:toks[inner].at+1] + " " + alias.text + " " + query[toks[3].at:toks[names].at+1] + query[after:]
	}
}

func (s *Session) viewText(t *store.Table) string {
	v := t.View
	text := "CREATE ALGORITHM=" + v.Algorithm + " " + definerText(v.Definer) + " SQL SECURITY " + v.Security + " VIEW " + quoteName(t.Name)
	if s.modes.oracle && !s.logging {
		text = "CREATE VIEW " + quoteName(t.Name)
	}
	if v.Listed {
		var names []string
		for _, n := range v.Columns {
			names = append(names, quoteName(n))
		}
		text += " (" + strings.Join(names, ",") + ")"
	}
	text += " AS " + s.oracleNames(s.viewQuery(v))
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
	p.schema, p.ctes, p.names, p.origin = view.View.Schema, nil, nil, nil
	p.catalog = p.catalog.Shared()
	t, err := p.resolve(name)
	if err != nil {
		return nil, mysql.NewDefaultError(mysql.ER_VIEW_INVALID, view.Schema, view.Name)
	}
	own := s.access.guard(view.Schema, view.Name, nil)
	if p.access, err = s.accessWithin(view); err != nil {
		return nil, err
	}
	s.uses = append(s.uses, t)
	inner := &source{alias: cmpOr(from.AsName.O, name.Name.O), schema: t.Schema}
	at := len(s.block.sources)
	if t.View != nil {
		if conds, err = (&scope{planner: &p, block: s.block, clause: s.clause, changing: s.changing}).base(inner, t, depth+1); err != nil {
			return nil, err
		}
		s.uses = p.uses
	} else {
		inner.table = t
		if inner.selected, err = partsNamed(t, name.PartitionNames); err != nil {
			return nil, mysql.NewDefaultError(mysql.ER_VIEW_INVALID, view.Schema, view.Name)
		}
		inner.cols = tableColumns(t)
		inner.used = make([]bool, len(t.Columns))
		if g := p.access.guard(t.Schema, t.Name, t); g != nil {
			g.within = view
			inner.protect(g)
		}
	}
	in := &scope{planner: &p, block: &block{}, clause: "where clause", low: at}
	in.block.sources = append(slices.Clone(s.block.sources), inner)
	if slices.ContainsFunc(x.Fields.Fields, func(f *ast.SelectField) bool { return f.Expr != nil && hasSubquery(f.Expr) }) {
		src.twice = true
	}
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
	src.table, src.selected, src.used, src.schema = inner.table, inner.selected, inner.used, view.Schema
	src.cols = slices.Clone(inner.cols)
	for i := range src.cols {
		src.cols[i].hidden = true
	}
	number := 0
	show := func(col int) {
		if number < len(view.View.Columns) && src.cols[col].hidden {
			src.cols[col].hidden, src.cols[col].name = false, view.View.Columns[number]
			src.columns = append(src.columns, col)
		} else {
			src.twice = true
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
			e, err := in.compile(f.Expr)
			if err != nil {
				return nil, err
			}
			if number < len(view.View.Columns) {
				src.columns = append(src.columns, len(src.cols))
				src.cols = append(src.cols, sourceColumn{typ: e.typ, name: view.View.Columns[number], computed: e})
			}
			number++
			continue
		}
		_, col, err := in.find(c.Name)
		if err != nil || col < 0 {
			return nil, cmpError(err, fixed())
		}
		show(col)
	}
	src.guards = inner.guards
	src.protect(own)
	return conds, nil
}

// joinsTables reports whether view reads more than one table, maybe through
// another view.
func (p *planner) joinsTables(view *store.Table, depth int) bool {
	if view.View == nil || depth > 32 {
		return false
	}
	n, err := parseQuery(view.View.Query)
	if err != nil {
		return false
	}
	x, isSelect := n.(*ast.SelectStmt)
	if !isSelect || x.From == nil {
		return false
	}
	if tables(x.From.TableRefs) > 1 {
		return true
	}
	from, isTable := x.From.TableRefs.Left.(*ast.TableSource)
	if !isTable {
		return false
	}
	name, isName := from.Source.(*ast.TableName)
	if !isName {
		return false
	}
	own := *p
	own.schema = view.View.Schema
	t, err := own.resolve(name)
	return err == nil && own.joinsTables(t, depth+1)
}

// joinView adds the tables of a view that joins them, so that they can be
// changed: they get the view's name and only the columns that it shows. It
// returns nil if the view does not allow that.
func (s *scope) joinView(alias string, view *store.Table) (*operand, error) {
	n, err := parseQuery(view.View.Query)
	if err != nil {
		return nil, err
	}
	x, isSelect := n.(*ast.SelectStmt)
	if !isSelect || x.With != nil || x.Distinct || x.GroupBy != nil || x.Having != nil || x.Limit != nil || view.View.Algorithm == "TEMPTABLE" ||
		x.Kind != ast.SelectStmtKindSelect || slices.ContainsFunc(x.Fields.Fields, func(f *ast.SelectField) bool { return f.WildCard == nil && hasAggregate(f.Expr) }) {
		return nil, nil
	}
	b := s.block
	at := len(b.sources)
	before := *b
	p := *s.planner
	p.schema, p.ctes, p.names, p.origin = view.View.Schema, nil, nil, nil
	p.catalog = p.catalog.Shared()
	own := s.access.guard(view.Schema, view.Name, nil)
	if p.access, err = s.accessWithin(view); err != nil {
		return nil, err
	}
	in := &scope{planner: &p, block: b, changing: s.changing, low: at, bottom: at, clause: "field list"}
	op, err := in.operand(x.From.TableRefs)
	if err != nil {
		return nil, err
	}
	if slices.ContainsFunc(b.sources[at:], func(src *source) bool { return src.view != nil }) { // one that cannot be changed
		*b = before
		return nil, nil
	}
	in.visible, in.low = op.cols, at
	checks := slices.Clone(op.conds) // of ON
	if view.View.Check == "CASCADED" {
		checks = append(checks, in.viewConds...)
	}
	op.conds = append(op.conds, in.viewConds...)
	if x.Where != nil {
		in.clause = "where clause"
		conds, err := in.conjuncts(nil, x.Where)
		if err != nil {
			return nil, err
		}
		op.conds, checks = append(op.conds, conds...), append(checks, conds...)
	}
	for i, src := range b.sources[at:] {
		if src.number = at + i; view.View.Check == "" {
			continue
		}
		for _, c := range checks {
			if c.deps&(1<<src.number) != 0 {
				src.checks = append(src.checks, c.expr)
			}
		}
	}
	s.uses, s.volatile, s.calls = p.uses, s.volatile || p.volatile, s.calls || p.calls
	var shown []sourceColumn // computed ones as they are, others in places
	places := map[int]place{}
	show := func(at place) {
		places[len(shown)] = at
		shown = append(shown, sourceColumn{})
	}
	in.clause = "field list"
	for _, f := range x.Fields.Fields {
		switch c, isColumn := f.Expr.(*ast.ColumnNameExpr); {
		case f.WildCard != nil:
			for _, at := range op.cols {
				src := b.sources[at.src]
				if col := src.cols[at.col]; !col.hidden && !col.invisible && (f.WildCard.Table.O == "" || src.names(col, f.WildCard.Table.O, f.WildCard.Schema.O)) {
					show(at)
				}
			}
		case isColumn:
			src, col, err := in.find(c.Name)
			if err != nil {
				return nil, err
			}
			if src < 0 {
				return nil, in.unknown(c.Name.OrigColName())
			}
			show(place{src, col})
		default:
			e, err := in.compile(f.Expr)
			if err != nil {
				return nil, err
			}
			shown = append(shown, sourceColumn{typ: e.typ, computed: e})
		}
	}
	seen := map[place]bool{}
	for i := range shown {
		if at, plain := places[i]; plain && seen[at] {
			e := in.use(at)
			shown[i] = sourceColumn{typ: e.typ, computed: e}
			delete(places, i)
		} else if plain {
			seen[at] = true
		}
	}
	for _, src := range b.sources[at:] {
		src.alias, src.schema, src.joinView = alias, view.Schema, view
		for i := range src.cols {
			src.cols[i].hidden = true
			if src.joined {
				src.cols[i].alias, src.cols[i].schema = alias, view.Schema
			}
		}
	}
	op.cols = nil
	for i, col := range shown {
		if i >= len(view.View.Columns) {
			break
		}
		at, plain := places[i]
		if !plain {
			src := b.sources[op.low]
			at = place{op.low, len(src.cols)}
			if col.name = view.View.Columns[i]; src.joined {
				col.alias, col.schema = alias, view.Schema
			}
			src.cols = append(src.cols, col)
		} else {
			c := &b.sources[at.src].cols[at.col]
			c.hidden, c.name = false, view.View.Columns[i]
		}
		op.cols = append(op.cols, at)
	}
	for _, src := range b.sources[at:] {
		for _, g := range src.guards {
			g.within = view
		}
		if own != nil {
			g := *own
			src.protect(&g)
		}
	}
	return op, nil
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
	for _, k := range t.Checks { // which is how MariaDB marks columns with documents
		if name, ok := strings.CutPrefix(k.Expr, "json_valid(`"); ok {
			for i, c := range t.Columns {
				if name == c.Name+"`)" && c.Type.IsText() {
					cols[i].json = asDocument
				}
			}
		}
	}
	return cols
}

// updatable reports whether the rows that a view shows can be changed.
func (p *planner) updatable(view *store.Table) bool {
	own := *p
	s := &scope{planner: &own, block: &block{}, changing: "UPDATE"}
	if s.joinsTables(view, 0) {
		op, err := s.joinView(view.Name, view)
		return op != nil && err == nil && !slices.ContainsFunc(s.block.sources, func(src *source) bool { return src.left })
	}
	src := &source{alias: view.Name}
	if _, err := s.base(src, view, 0); err != nil {
		return false
	}
	return slices.ContainsFunc(src.cols, func(c sourceColumn) bool { return !c.hidden && c.computed == nil })
}

type subqueryFinder struct{ found bool }

func (f *subqueryFinder) Enter(n ast.Node) (ast.Node, bool) {
	if _, is := n.(*ast.SubqueryExpr); is {
		f.found = true
	}
	return n, f.found
}

func (f *subqueryFinder) Leave(n ast.Node) (ast.Node, bool) { return n, true }

func hasSubquery(n ast.Node) bool {
	f := &subqueryFinder{}
	n.Accept(f)
	return f.found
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
