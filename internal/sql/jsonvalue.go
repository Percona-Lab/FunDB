package sql

import (
	"encoding/hex"
	"math"
	"math/big"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// What only MySQL has: JSON_VALUE with its options, values of SQL types as documents, and how
// documents become other values.

const (
	erInvalidJSONForCast = 3156
	erJSONTooDeep        = 3157
	erNoJSONValue        = 3966
	erManyJSONValues     = 3967
	erSchemaFailed       = 3934
)

// jsonTags are the types that a document which is a single value can have in N besides those that
// its text shows. They are lost when it is stored or becomes a part of another document.
var jsonTags = []string{"", "DECIMAL", "DATE", "TIME", "DATETIME", "TIMESTAMP", "BLOB", "BIT", "UNSIGNED INTEGER"}

// tagged returns doc, which was made of v by e.
func tagged(doc store.Value, e *expr, v store.Value) store.Value {
	name := ""
	switch {
	case e.width == store.BitType:
		name = "BIT"
	case v.K == store.Uint:
		name = "UNSIGNED INTEGER"
	case v.K == store.Decimal:
		name = "DECIMAL"
	case v.K == store.Bytes:
		name = "BLOB"
	case v.K == store.Date:
		name = "DATE"
	case v.K == store.Time:
		name = "TIME"
	case v.K == store.Datetime && e.width == store.TimestampType:
		name = "TIMESTAMP"
	case v.K == store.Datetime:
		name = "DATETIME"
	}
	doc.N = uint64(max(slices.Index(jsonTags, name), 0))
	return doc
}

// binaryType returns the number of the type of binary data in documents.
func binaryType(t typ) int {
	switch {
	case t.width == store.BitType:
		return 16
	case t.width == store.Char:
		return 254
	case t.width != store.Text:
		return 15
	case t.length < 1<<8:
		return 249
	case t.length < 1<<16:
		return 252
	case t.length < 1<<24:
		return 250
	}
	return 251
}

// besideJSON changes a comparison's operand e for a document: TRUE and FALSE are not numbers there.
func besideJSON(e, other *expr) *expr {
	if other.kind != store.JSON || !e.truth || !e.isInteger() {
		return e
	}
	return apply(jsonType, true, []*expr{e}, func(a []store.Value) (store.Value, error) { return jsonValue(a[0].N != 0), nil })
}

// withoutJSON makes documents among v ordinary values, which is how MySQL compares them in CASE,
// BETWEEN, GREATEST and LEAST: as numbers if there is one and numbers is set, or as texts.
func withoutJSON(v []*expr, numbers bool) {
	if !slices.ContainsFunc(v, func(e *expr) bool { return e.kind == store.JSON }) {
		return
	}
	numbers = numbers && slices.ContainsFunc(v, func(e *expr) bool { return e.isInteger() || e.kind == store.Decimal || e.kind == store.Float })
	for i, e := range v {
		if e.kind != store.JSON {
			continue
		}
		if !numbers {
			v[i] = recollated(asText(e), store.BinaryPad)
			continue
		}
		v[i] = applyIn(typ{kind: store.Float}, true, []*expr{e}, func(x *env, a []store.Value) (store.Value, error) {
			return toNumber(a[0]), x.numericOf(a[0], e)
		})
	}
}

// scalarOf returns what a document is for CAST to a number or time. For a time, whatever is no
// text that has one is NULL.
func scalarOf(e *expr, name string, isTime bool) *expr {
	t := typ{kind: store.Float}
	if isTime {
		t = typ{kind: store.String, length: 64}
	}
	return applyIn(t, true, []*expr{e}, func(x *env, a []store.Value) (store.Value, error) {
		doc, err := jsonOf(a[0])
		if err != nil {
			return store.Value{}, err
		}
		s, isString := doc.(string)
		if isTime {
			if !isString || !looksLikeTime(s, name == "TIME") {
				if name == "DATETIME" {
					return store.Value{}, x.noJSONFor("DATETIME/TIMESTAMP", e)
				}
				return store.Value{}, x.noJSONFor(name, e)
			}
			return store.StringValue(s), nil
		}
		switch d := doc.(type) {
		case nil, []any, jsonObject:
			return store.IntValue(0), x.noJSONFor(name, e)
		case bool:
			return boolean(d), nil
		case string:
			if entire(d, name != "INTEGER") {
				return toNumber(store.StringValue(d)), nil
			}
			n := numberIn(store.StringValue(d))
			if name == "INTEGER" {
				n, _ = floorTowardsZero(n)
			}
			return n, x.noJSONFor(name, e)
		}
		return jsonNumeric(doc), nil
	})
}

func (x *execution) noJSONFor(name string, e *expr) error {
	if x == nil || x.session == nil {
		return nil
	}
	from := "cast_as_json"
	if e != nil && e.called != "" {
		from = e.called
	}
	message := "Invalid JSON value for CAST to " + name + " from column " + from + " at row 1"
	if x.changing && x.session.modes.strict {
		return stated(erInvalidJSONForCast, "22018", message)
	}
	x.warn("Warning", erInvalidJSONForCast, message)
	return nil
}

// valueMark begins the text that stands for what follows the path in JSON_VALUE, which it holds
// in hexadecimal digits.
const valueMark = "\x04"

// valueCuts makes the options of JSON_VALUE an argument.
func (t tokens) valueCuts() (cuts []cut) {
	for i := range t.list {
		if !t.at(i, "JSON_VALUE", "(") || t.at(i-1, ".") {
			continue
		}
		end, depth, commas := t.closing(i+1), 0, 0
		if end == len(t.list) {
			continue
		}
		for j := i + 1; j < end; j++ {
			switch {
			case t.at(j, "("):
				depth++
			case t.at(j, ")"):
				depth--
			case depth == 1 && t.at(j, ","):
				commas++
			case depth == 1 && commas == 1 && !t.at(j-1, ",") && t.list[j].isOne("RETURNING", "NULL", "ERROR", "DEFAULT"):
				cuts = append(cuts, cut{t.start(j), t.start(end), ", '" + valueMark + hex.EncodeToString([]byte(t.lowered(j, end))) + "'"})
				j = end
			}
		}
	}
	return cuts
}

// lowered returns the tokens from i to j as MySQL shows such clauses.
func (t tokens) lowered(i, j int) string {
	var b strings.Builder
	for k := i; k < j; k++ {
		x := t.list[k]
		if k > i && !t.at(k, "(") && !t.at(k, ")") && !t.at(k, ",") && !t.at(k-1, "(") && !t.at(k-1, "-") && !numberGoesOn(t.list[k-1], x) {
			b.WriteByte(' ')
		}
		if x.kind == 'w' {
			b.WriteString(strings.ToLower(x.text))
		} else {
			b.WriteString(x.text)
		}
	}
	return b.String()
}

// numberGoesOn tells whether b continues the number that a is a part of, such as 1.5 or 1e-5.
func numberGoesOn(a, b token) bool {
	digits := a.text != "" && a.text[0] >= '0' && a.text[0] <= '9'
	return a.text == "." || b.text == "." || digits && (b.text == "-" || b.text == "+") && strings.ContainsAny(a.text[len(a.text)-1:], "eE")
}

// shownValue returns what the text of such an argument stands for.
func shownValue(quoted string) (string, bool) {
	_, digits, found := strings.Cut(strings.Trim(quoted, "'"), valueMark)
	b, err := hex.DecodeString(digits)
	return string(b), found && err == nil
}

// jsonOption is what JSON_VALUE returns if there is no value or an error.
type jsonOption struct {
	fails bool
	val   store.Value // the default
}

type valueOptions struct {
	cast    *ast.FuncCastExpr // of RETURNING
	name    string            // of its type in errors
	column  *store.Column
	binary  bool
	unbound bool // CHAR without a length
	empty   jsonOption
	wrong   jsonOption
}

// valueOptions understands the options of JSON_VALUE.
func (s *Session) valueOptions(text string) (*valueOptions, error) {
	o := &valueOptions{column: &store.Column{Type: store.Varchar, Length: 512}, name: "STRING"}
	p := newSpParser(s, text)
	err := p.parse(func() {
		if p.accept("RETURNING") {
			from := p.peek().at
			for depth := 0; p.peek().kind != 0 && (depth > 0 || !p.peek().isOne("NULL", "ERROR", "DEFAULT")); {
				if t := p.next(); t.kind == 'c' && t.text == "(" {
					depth++
				} else if t.kind == 'c' && t.text == ")" {
					depth--
				}
			}
			o.returning(p, text[from:p.peek().at])
		}
		for _, on := range []struct {
			word   string
			option *jsonOption
		}{{"EMPTY", &o.empty}, {"ERROR", &o.wrong}} {
			at := p.i
			switch {
			case p.accept("NULL"):
			case p.accept("ERROR"):
				on.option.fails = true
			case p.accept("DEFAULT"):
				start := p.peek().at
				p.accept("-")
				if t := p.next(); t.kind == 0 || t.kind == 'c' || t.kind == 'w' && !strings.ContainsAny(t.text[:1], "_0123456789") && !t.isOne("TRUE", "FALSE", "DATE", "TIME", "TIMESTAMP") {
					p.i--
					p.syntax()
				} else {
					for ; numberGoesOn(t, p.peek()); t = p.next() {
					}
					if t.text == "-" || t.text == "+" {
						p.next() // the exponent
					}
				}
				if p.peek().kind == 's' {
					p.next()
				}
				v, err := s.evaluateText(text[start:p.peek().at])
				if err == nil {
					on.option.val, err = o.otherwise(v)
				}
				if err != nil {
					p.fail(err)
				}
			default:
				continue
			}
			if p.expect("ON"); !p.accept(on.word) {
				if on.word == "ERROR" || !p.peek().is("ERROR") {
					p.syntax()
				}
				p.i, *on.option = at, jsonOption{} // it is the other one
			}
		}
		if p.peek().kind != 0 {
			p.syntax()
		}
	})
	return o, err
}

func (o *valueOptions) returning(p *spParser, text string) {
	n, err := p.s.parser.ParseOneStmt("SELECT CAST(1 AS " + text + ")")
	if err != nil {
		p.fail(parseError(text, err))
	}
	x, isSelect := n.(*ast.SelectStmt)
	if isSelect && len(x.Fields.Fields) == 1 {
		o.cast, _ = x.Fields.Fields[0].Expr.(*ast.FuncCastExpr)
	}
	if o.cast == nil {
		p.fail(syntaxError(text))
	}
	t, c := o.cast.Tp, &store.Column{}
	c.Length, c.Scale = max(t.GetFlen(), 0), max(t.GetDecimal(), 0)
	switch t.GetType() {
	case pmysql.TypeLonglong:
		c.Type, c.Unsigned, o.name = store.BigInt, pmysql.HasUnsignedFlag(t.GetFlag()), "SIGNED"
		if c.Unsigned {
			o.name = "UNSIGNED"
		}
	case pmysql.TypeNewDecimal:
		if c.Type, o.name = store.DecimalType, "DECIMAL"; c.Length == 0 {
			c.Length = 10
		}
	case pmysql.TypeFloat:
		c.Type, o.name, c.Length = store.FloatType, "FLOAT", 0 // rounded only by FLOAT(M,D)
	case pmysql.TypeDouble:
		c.Type, o.name, c.Length = store.DoubleType, "DOUBLE", 0
	case pmysql.TypeDate:
		c.Type, o.name = store.DateType, "DATE"
	case pmysql.TypeDatetime:
		c.Type, o.name = store.DatetimeType, "DATETIME"
	case pmysql.TypeDuration:
		c.Type, o.name = store.TimeType, "TIME"
	case pmysql.TypeYear:
		c.Type, o.name, c.Unsigned = store.YearType, "YEAR", true
	case pmysql.TypeJSON:
		c.Type, o.name = store.JSONType, "JSON"
	case pmysql.TypeVarString, pmysql.TypeString:
		c.Type, o.binary = store.Varchar, strings.EqualFold(t.GetCharset(), "binary")
		if o.unbound = t.GetFlen() < 0; o.unbound {
			c.Length = math.MaxInt32
		}
	default:
		p.fail(syntaxError(text))
	}
	if c.Scale > 6 && (c.Type == store.DatetimeType || c.Type == store.TimeType) {
		p.fail(mysql.NewError(mysql.ER_TOO_BIG_PRECISION, "Too-big precision "+itoa(c.Scale)+" specified for 'JSON_VALUE'. Maximum is 6."))
	}
	o.column = c
}

// otherwise returns the value of a DEFAULT.
func (o *valueOptions) otherwise(v store.Value) (store.Value, error) {
	var doc any = v.String()
	if v.K != store.String {
		var err error
		if doc, err = jsonOf(v); err != nil {
			return v, err
		}
	} else if o.column.Type == store.JSONType {
		x, e := parseJSON(v.S)
		if e != nil {
			return v, mysql.NewError(erInvalidJSONArgument, "Invalid JSON text in argument 1 to function json_value: \""+e.text+"\" at position "+strconv.Itoa(e.at)+".")
		}
		doc = x
	} else if (o.name == "SIGNED" || o.name == "UNSIGNED") && !entire(v.S, false) {
		return v, mysql.NewError(mysql.ER_TRUNCATED_WRONG_VALUE, "Truncated incorrect INTEGER "+o.name+" value: '"+v.S+"'")
	}
	out, ok := o.convert(doc)
	if !ok {
		name := o.name
		if name == "STRING" {
			name = "CHAR"
		} else if isTime := o.column.Type.IsTime() || o.column.Type == store.TimeType; v.K == store.String && (isTime && !looksLikeTime(v.S, name == "TIME") || !isTime && !entire(v.S, true)) {
			return v, mysql.NewError(mysql.ER_TRUNCATED_WRONG_VALUE, "Truncated incorrect "+name+" value: '"+v.S+"'")
		}
		return v, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, name+" DEFAULT", "json_value")
	}
	return out, nil
}

// convert returns doc, which is not null, as a value of the type of RETURNING.
func (o *valueOptions) convert(doc any) (store.Value, bool) {
	c, none := o.column, store.Value{}
	s, isString := doc.(string)
	switch {
	case c.Type == store.JSONType:
		return jsonValue(doc), true
	case c.Type == store.Varchar:
		text := jsonUnquote(doc)
		if o.binary {
			return store.BytesValue(text), len(text) <= c.Length
		}
		return store.StringValue(text), len([]rune(text)) <= c.Length
	case jsonRank(doc) == 3 || jsonRank(doc) == 4:
		return none, false
	case c.Type == store.TimeType:
		if !isString || !looksLikeTime(s, true) {
			return none, false
		}
		if d, rest, ok := store.ParseLooseDatetime(s, c.Scale, false); ok && strings.TrimSpace(rest) == "" && strings.ContainsAny(s, "- ") && s[0] != '-' {
			return d.TimeOfDay(), true
		}
		v, exact, ok := store.ParseTime(s, c.Scale)
		return v, ok && exact && strings.Contains(s, ":")
	case c.Type.IsTime():
		if !isString {
			return none, false
		}
		v, rest, ok := store.ParseLooseDatetime(s, 6, false)
		if !ok || strings.TrimSpace(rest) != "" || !v.IsRealDate() {
			return none, false
		}
		if c.Type == store.DateType {
			return v.ToDate(), true
		}
		whole := strings.ContainsAny(strings.TrimSpace(s), " T:")
		out, ok := store.ParseDatetime(v.String()[:19+cutDigits(c.Scale)], c.Scale)
		return out, ok && whole
	}
	var n store.Value
	switch d := doc.(type) {
	case bool:
		if n = boolean(d); c.Type == store.YearType {
			return none, false
		}
	case string:
		if !entire(s, !c.Type.IsInteger() && c.Type != store.YearType) || s != strings.TrimRight(s, " ") {
			return none, false
		}
		n = toNumber(store.StringValue(d))
	default:
		n = jsonNumeric(doc)
	}
	switch c.Type {
	case store.YearType:
		if d, ok := n.ToDecimal(); !ok || d.Rescale(0).Float() != 0 && (d.Rescale(0).Float() < 1901 || d.Rescale(0).Float() > 2155) {
			return none, false
		} else if d.Rescale(0).Float() == 0 {
			return store.UintValue(0), true
		}
	case store.FloatType:
		if math.Abs(n.Float()) > math.MaxFloat32 {
			return none, false
		}
	case store.BigInt:
		if n.K == store.Float {
			if f := math.RoundToEven(n.Float()); math.Abs(f) < 1<<63 && !c.Unsigned {
				return store.IntValue(int64(f)), true
			}
		}
		d, ok := n.ToDecimal()
		if !ok {
			return none, false
		}
		whole := d.Rescale(0).Unscaled()
		if c.Unsigned {
			return store.UintValue(new(big.Int).And(whole, new(big.Int).SetUint64(math.MaxUint64)).Uint64()), whole.IsUint64()
		}
		return store.IntValue(whole.Int64()), whole.IsInt64()
	}
	out, err := assign(c, n, 1)
	return out, err == nil
}

// cutDigits is how many characters a fraction with so many digits has.
func cutDigits(scale int) int {
	if scale == 0 {
		return 0
	}
	return scale + 1
}

// jsonValueCall compiles JSON_VALUE of MySQL. The third argument has the options, if any.
func (s *scope) jsonValueCall(args []*expr, text string) (*expr, error) {
	o, err := s.session.valueOptions(text)
	if err != nil {
		return nil, err
	}
	t := columnType(o.column)
	t.notNull = false
	if o.column.Type != store.YearType {
		t.width = ""
	}
	if t.kind == store.String {
		if t.firm = pliable; o.binary {
			t = typ{kind: store.Bytes, length: t.length}
		}
	}
	out := applyIn(t, true, args[:2], func(e *env, a []store.Value) (store.Value, error) {
		c := &jsonCall{"json_value", args[:2], a, e}
		give := func(on jsonOption, err error) (store.Value, error) {
			if on.fails {
				return store.Value{}, err
			}
			return on.val, nil
		}
		legs, err := c.path(1, true)
		if err != nil {
			return store.Value{}, err
		}
		doc, err := c.doc(0)
		if err != nil {
			if my, isMine := err.(*mysql.MyError); isMine && my.Code == erInvalidJSONArgument {
				if !o.wrong.fails && e.execution != nil && e.session != nil {
					e.warn("Warning", my.Code, my.Message)
				}
				return give(o.wrong, err)
			}
			return store.Value{}, err
		}
		var found any
		n := 0
		jsonFind(doc, legs, func(v any) { found, n = v, n+1 })
		switch {
		case n == 0:
			return give(o.empty, stated(erNoJSONValue, "22035", "No value was found by 'json_value' on the specified path."))
		case n > 1:
			return give(o.wrong, stated(erManyJSONValues, "22034", "More than one value was found by 'json_value' on the specified path."))
		case found == nil:
			return store.Value{}, nil
		}
		v, ok := o.convert(found)
		if !ok {
			return give(o.wrong, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, o.name, "json_value"))
		}
		return v, nil
	})
	out.called = "json_value"
	if t.kind == store.String {
		return recollated(out, store.Binary), nil
	}
	return out, nil
}

// valueCast is JSON_VALUE with RETURNING in MariaDB, where it is the same as CAST.
func (s *scope) valueCast(x *ast.FuncCallExpr, text string) (*expr, error) {
	o, err := s.session.valueOptions(text)
	if err != nil {
		return nil, err
	}
	if o.cast == nil || strings.Contains(text, " on ") {
		return nil, syntaxError(text)
	}
	call := *x
	call.Args = x.Args[:2]
	c := *o.cast
	c.Expr = &call
	return s.cast(&c)
}

// jsonPaths is jsonFind for values together with their paths. wrap tells whether a value that is
// no array counts as the only element of one.
func jsonPaths(v any, legs []jsonLeg, at string, wrap bool, emit func(v any, at string)) {
	if len(legs) == 0 {
		emit(v, at)
		return
	}
	l, rest := legs[0], legs[1:]
	o, _ := v.(jsonObject)
	a, isArray := v.([]any)
	cell := func(i int) string { return at + "[" + strconv.Itoa(i) + "]" }
	switch l.kind {
	case '.':
		for _, m := range o {
			if l.all || m.key == l.key {
				jsonPaths(m.val, rest, at+"."+jsonPathKey(m.key), wrap, emit)
			}
		}
	case '[':
		if !isArray {
			if wrap && !l.all && jsonIndex(l.from, 1) <= 0 && jsonIndex(l.to, 1) >= 0 {
				jsonPaths(v, rest, at, wrap, emit)
			}
			return
		}
		for i, e := range a {
			if l.all || i >= jsonIndex(l.from, len(a)) && i <= jsonIndex(l.to, len(a)) {
				jsonPaths(e, rest, cell(i), wrap, emit)
			}
		}
	case '*':
		jsonPaths(v, rest, at, wrap, emit)
		for i, e := range a {
			jsonPaths(e, legs, cell(i), wrap, emit)
		}
		for _, m := range o {
			jsonPaths(m.val, legs, at+"."+jsonPathKey(m.key), wrap, emit)
		}
	}
}
