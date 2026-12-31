package sql

import (
	"encoding/hex"
	"errors"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// The parser does not know JSON_TABLE. rewrite makes
//
//	JSON_TABLE(document, 'path' COLUMNS (...)) AS t
//
// a derived table that calls a function:
//
//	LATERAL (SELECT json_table(document, 'the rest in hexadecimal digits')) AS t
const jsonTableName = "json_table"

const (
	erWrongJSONTableValue   = 3666
	erTableFunctionAlias    = 3667
	erMissingJSONTableValue = 3665
	erJSONTableOutOfRange   = 3669
)

// jsonPlan is a path of JSON_TABLE with its columns: the one at the top or a
// NESTED one.
type jsonPlan struct {
	path   []jsonLeg
	text   string // of the path
	cols   []*jsonColumn
	nested []*jsonPlan
	items  []any // cols and nested as written, for SHOW CREATE VIEW
}

type jsonColumn struct {
	*store.Column
	at               int  // in the row
	kind             byte // 'o' FOR ORDINALITY, 'e' EXISTS, 'p' a value
	path             []jsonLeg
	text             string
	onEmpty, onError jsonOtherwise
	document         bool // of type JSON, in MariaDB
}

// jsonOtherwise is what ON EMPTY or ON ERROR asks for.
type jsonOtherwise struct {
	kind byte // 0: not given, 'n' NULL, 'e' ERROR, 'd' DEFAULT
	text string
	val  store.Value
}

// jsonTableCall returns the arguments if n is what rewrite made of JSON_TABLE.
func jsonTableCall(n ast.ResultSetNode) (doc ast.ExprNode, spec string, ok bool) {
	x, isSelect := n.(*ast.SelectStmt)
	if !isSelect || x.Fields == nil || len(x.Fields.Fields) != 1 {
		return nil, "", false
	}
	call, isCall := x.Fields.Fields[0].Expr.(*ast.FuncCallExpr)
	if !isCall || call.FnName.L != jsonTableName || len(call.Args) != 2 {
		return nil, "", false
	}
	text, isText := call.Args[1].(*driver.ValueExpr)
	if !isText {
		return nil, "", false
	}
	b, err := hex.DecodeString(text.GetString())
	return call.Args[0], string(b), err == nil
}

// jsonTable makes src the rows of a JSON_TABLE.
func (s *scope) jsonTable(src *source, n *ast.SelectStmt, doc ast.ExprNode, spec string) error {
	if src.alias == "" {
		return s.session.tableWithoutAlias()
	}
	plan, columns, err := s.session.jsonTablePlan(spec)
	if err != nil {
		return err
	}
	q := *n
	q.Fields = &ast.FieldList{Fields: []*ast.SelectField{{Expr: doc}}}
	clause := s.clause
	s.clause = "a table function argument"
	b, err := s.query(&q, s)
	s.clause = clause
	if err != nil {
		var my *mysql.MyError
		if errors.As(err, &my) && my.Code == mysql.ER_BAD_FIELD_ERROR {
			my.Message = strings.Replace(my.Message, "in 'field list'", "in 'a table function argument'", 1)
		}
		return err
	}
	maria := s.session.maria()
	switch t := b.out[0].typ; {
	case maria:
	case t.kind == store.Bytes:
		return mysql.NewError(erInvalidJSONCharset, "Cannot create a JSON value from a string with CHARACTER SET 'binary'.")
	case t.kind != store.JSON && t.kind != store.Null && !t.isText():
		return wrongJSONTableArgument()
	}
	src.lateral, src.isLateral, src.outside = sourcesOnly(b.outerDeps), b.correlated, b.outerDeps&outerRef != 0
	for _, c := range columns {
		if src.column(c.Name) >= 0 {
			return mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, c.Name)
		}
		src.cols = append(src.cols, sourceColumn{typ: columnType(c.Column), name: c.Name})
	}
	src.function = jsonTableName
	src.compute = func(x *execution, outer *env) ([]store.Row, error) {
		var v store.Value
		err := b.run(x, outer, func(_ *env, vals []store.Value) error { v = vals[0]; return nil })
		if err != nil || v.IsNull() {
			return nil, err
		}
		t := &jsonRows{execution: x, width: len(columns), alias: src.alias}
		if maria {
			doc, fault := parseNode(v.String())
			if fault != nil {
				return nil, mysql.NewError(fault.code, fault.message("JSON_TABLE", 0))
			}
			err = t.addNodes(plan, doc, make(store.Row, len(columns)))
			return t.rows, err
		}
		if v.K != store.JSON && !v.IsText() {
			return nil, wrongJSONTableArgument()
		}
		d, err := (&jsonCall{name: "json_table", vals: []store.Value{v}}).doc(0)
		if err != nil {
			return nil, err
		}
		err = t.add(plan, d, make(store.Row, len(columns)))
		return t.rows, err
	}
	return nil
}

func (s *Session) tableWithoutAlias() error {
	if s.maria() {
		return mysql.NewError(erNodeAlias, "Every table function must have an alias.")
	}
	return mysql.NewError(erTableFunctionAlias, "Every table function must have an alias")
}

func wrongJSONTableArgument() error {
	return mysql.NewError(erWrongJSONType, "Invalid data type for JSON data in argument 1 to function json_table; a JSON string or JSON type is required.")
}

// jsonRows collects the rows of one document.
type jsonRows struct {
	*execution
	rows  []store.Row
	width int
	alias string
}

// add adds the rows for what plan's path leads to in v. row has the values of
// the paths around it.
func (t *jsonRows) add(plan *jsonPlan, v any, row store.Row) (err error) {
	number := int64(0)
	jsonFind(v, plan.path, func(item any) {
		if err != nil {
			return
		}
		number++
		row := slices.Clone(row)
		for _, c := range plan.cols {
			if row[c.at], err = t.value(c, item, number); err != nil {
				return
			}
		}
		before := len(t.rows)
		for _, n := range plan.nested { // one after the other, without the columns of the others
			if err = t.add(n, item, row); err != nil {
				return
			}
		}
		if len(t.rows) == before {
			t.rows = append(t.rows, row)
			if err = t.session.interrupted(); err == nil {
				err = t.keep(row)
			}
		}
	})
	return err
}

func (t *jsonRows) value(c *jsonColumn, item any, number int64) (store.Value, error) {
	if c.kind == 'o' {
		return store.IntValue(number), nil
	}
	var found []any
	jsonFind(item, c.path, func(v any) { found = append(found, v) })
	if c.kind == 'e' {
		n := int64(0)
		if len(found) > 0 {
			n = 1
		}
		return assign(c.Column, store.IntValue(n), 1)
	}
	var out store.Value
	var err error
	switch {
	case len(found) == 0:
		if c.onEmpty.kind == 'e' {
			return out, mysql.NewError(erMissingJSONTableValue, "Missing value for JSON_TABLE column '"+c.Name+"'")
		}
		return c.onEmpty.val, nil
	case len(found) == 1:
		out, err = c.convert(found[0])
	case c.Type == store.JSONType:
		out = jsonValue(found)
	default:
		err = c.notScalar()
	}
	if err != nil && c.onError.kind != 'e' {
		return c.onError.val, nil
	}
	return out, err
}

func (c *jsonColumn) notScalar() error {
	return mysql.NewError(erWrongJSONTableValue, "Can't store an array or an object in the scalar JSON_TABLE column '"+c.Name+"'")
}

// convert returns v as a value of the column.
func (c *jsonColumn) convert(v any) (store.Value, error) {
	if c.Type == store.JSONType && v != nil {
		return jsonValue(v), nil
	}
	in := store.StringValue(jsonUnquote(v))
	number := c.Type.IsInteger() || c.Type.IsFloat() || c.Type == store.DecimalType
	switch x := v.(type) {
	case nil:
		return store.Value{}, nil
	case []any, jsonObject:
		return store.Value{}, c.notScalar()
	case bool:
		if number {
			in = store.IntValue(0)
			if x {
				in = store.IntValue(1)
			}
		}
	case int64:
		in = store.IntValue(x)
	case uint64:
		in = store.UintValue(x)
	case float64:
		if number {
			in = store.FloatValue(x)
		}
	case store.Value:
		in = x
	}
	if text, isText := v.(string); isText && (c.Type.IsInteger() || c.Type == store.YearType) && !entire(text, false) {
		return store.Value{}, mysql.NewError(3156, "Invalid JSON value for CAST to INTEGER from column "+c.Name+" at row 1")
	}
	out, err := assign(c.Column, in, 1)
	var my *mysql.MyError
	if errors.As(err, &my) {
		switch my.Code {
		case mysql.ER_WARN_DATA_OUT_OF_RANGE, mysql.ER_DATA_TOO_LONG:
			return out, mysql.NewError(erJSONTableOutOfRange, "Value is out of range for JSON_TABLE's column '"+c.Name+"'")
		}
		if number {
			kind := "INTEGER"
			if c.Type.IsFloat() {
				kind = "DOUBLE"
			} else if c.Type == store.DecimalType {
				kind = "DECIMAL"
			}
			return out, mysql.NewError(3156, "Invalid JSON value for CAST to "+kind+" from column "+c.Name+" at row 1")
		}
	}
	return out, err
}

// jsonTablePlan understands what follows the document in JSON_TABLE.
func (s *Session) jsonTablePlan(spec string) (plan *jsonPlan, columns []*jsonColumn, err error) {
	p := newSpParser(s, spec)
	err = p.parse(func() {
		plan = p.jsonPlan(&columns)
		if p.peek().kind != 0 {
			p.syntax()
		}
	})
	return plan, columns, err
}

func (p *spParser) jsonText() string {
	p.accept("_utf8mb4")
	return p.quoted()
}

func (p *spParser) jsonPath() ([]jsonLeg, string) {
	text := p.jsonText()
	if p.s.maria() {
		path, fault := parseNodePath(text)
		if fault != nil {
			p.fail(mysql.NewError(fault.code, fault.message("JSON_TABLE", 1)))
		}
		return path, text
	}
	path, err := parseJSONPath(text)
	if err != nil {
		p.fail(err)
	}
	return path, text
}

func (p *spParser) jsonPlan(columns *[]*jsonColumn) *jsonPlan {
	plan := &jsonPlan{}
	plan.path, plan.text = p.jsonPath()
	p.expect("COLUMNS")
	p.expect("(")
	for {
		if p.accept("NESTED", "PATH") {
			n := p.jsonPlan(columns)
			plan.nested = append(plan.nested, n)
			plan.items = append(plan.items, n)
		} else {
			c := p.jsonColumn()
			c.at = len(*columns)
			*columns = append(*columns, c)
			plan.cols = append(plan.cols, c)
			plan.items = append(plan.items, c)
		}
		if !p.accept(",") {
			break
		}
	}
	p.expect(")")
	return plan
}

func (p *spParser) jsonColumn() *jsonColumn {
	name := p.name()
	if p.accept("FOR") {
		p.expect("ORDINALITY")
		c := &store.Column{Name: name, Type: store.BigInt}
		if p.s.maria() {
			c.Type = store.IntType
		}
		return &jsonColumn{Column: c, kind: 'o'}
	}
	document := p.peek().is("JSON") && p.s.maria()
	def := p.scalar(p.typeText()).column
	def.Name = name
	c := &jsonColumn{Column: def, kind: 'p', document: document}
	if p.accept("EXISTS") {
		c.kind = 'e'
	}
	p.expect("PATH")
	if c.path, c.text = p.jsonPath(); c.kind == 'e' {
		if _, err := assign(def, store.IntValue(0), 1); err != nil {
			p.fail(err)
		}
		return c
	}
	for {
		var o jsonOtherwise
		switch {
		case p.accept("NULL"):
			o.kind = 'n'
		case p.accept("ERROR"):
			o.kind = 'e'
		case p.accept("DEFAULT"):
			if o.kind = 'd'; p.s.maria() && p.peek().kind != 's' && !p.peek().is("_utf8mb4") {
				o.text = p.next().text
			} else {
				o.text = p.jsonText()
			}
		default:
			return c
		}
		p.expect("ON")
		if o.kind == 'd' && !p.s.maria() {
			o.val = p.jsonDefault(c, o.text)
		}
		switch {
		case p.peek().is("EMPTY") && c.onEmpty.kind == 0:
			if c.onEmpty = o; c.onError.kind != 0 && !p.s.maria() {
				p.s.note("Warning", 1287, "Specifying an ON EMPTY clause after the ON ERROR clause in a JSON_TABLE column definition is deprecated syntax and will be removed in a future release. Specify ON EMPTY before ON ERROR instead.")
			}
		case p.peek().is("ERROR") && c.onError.kind == 0:
			c.onError = o
		default:
			p.syntax()
		}
		p.i++
	}
}

func (p *spParser) jsonDefault(c *jsonColumn, text string) store.Value {
	v, err := (&jsonCall{name: "JSON_TABLE", vals: []store.Value{store.StringValue(text)}}).doc(0)
	if err != nil {
		p.fail(err)
	}
	out, err := c.convert(v)
	var my *mysql.MyError
	if errors.As(err, &my) && my.Code == erWrongJSONTableValue {
		err = mysql.NewDefaultError(mysql.ER_INVALID_DEFAULT, c.Name)
	}
	if err != nil {
		p.fail(err)
	}
	return out
}

// String returns the path and columns the way MySQL shows them.
func (n *jsonPlan) String() string {
	var items []string
	for _, item := range n.items {
		c, isColumn := item.(*jsonColumn)
		if !isColumn {
			items = append(items, "nested path "+item.(*jsonPlan).String())
			continue
		}
		text := quoteName(c.Name)
		switch c.kind {
		case 'o':
			items = append(items, text+" for ordinality")
			continue
		case 'e':
			text += " " + jsonTypeText(c.Column, c.document) + " exists path " + quoteText(c.text)
		default:
			text += " " + jsonTypeText(c.Column, c.document) + " path " + quoteText(c.text) + c.onEmpty.String("empty") + c.onError.String("error")
		}
		items = append(items, text)
	}
	return quoteText(n.text) + " columns (" + strings.Join(items, ", ") + ")"
}

func (o jsonOtherwise) String(on string) string {
	switch o.kind {
	case 'n':
		return " null on " + on
	case 'e':
		return " error on " + on
	case 'd':
		return " default " + quoteText(o.text) + " on " + on
	}
	return ""
}

func jsonTypeText(c *store.Column, document bool) string {
	text := columnTypeName(c)
	if document {
		return "json"
	}
	if (c.Type.IsText() || c.Type.IsList()) && !c.Binary {
		text += " character set utf8mb4"
		if c.Collation != store.IgnoreCase {
			text += " collate " + c.Collation.String()
		}
	}
	return text
}

// jsonTables shows what rewrite made of JSON_TABLE that way again.
func (s *Session) jsonTables(query string) string {
	const begin = "lateral (select " + jsonTableName + "("
	for {
		i := strings.LastIndex(strings.ToLower(query), begin) // the innermost
		if i < 0 {
			return query
		}
		l := &lexer{text: query, at: i + len(begin)}
		depth := 1
		var before, t token
		for depth > 0 {
			before = t
			if t = l.next(); t.kind == 0 {
				return query
			}
			if t.kind == 'c' && t.text == "(" {
				depth++
			} else if t.kind == 'c' && t.text == ")" {
				depth--
			}
		}
		comma := strings.LastIndex(query[:t.at], ",")
		if before.kind != 's' || comma < 0 {
			return query
		}
		b, err := hex.DecodeString(strings.Trim(before.text, "'"))
		if err != nil {
			return query
		}
		spec := string(b)
		if plan, _, err := s.jsonTablePlan(spec); err == nil {
			spec = plan.String()
		}
		end := l.next() // of the derived table
		for end.kind != 0 && end.text != ")" {
			end = l.next()
		}
		if end.kind == 0 {
			return query
		}
		query = query[:i] + "json_table(" + query[i+len(begin):comma] + ", " + spec + ")" + query[end.at+1:]
	}
}
