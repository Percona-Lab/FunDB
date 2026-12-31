package sql

import (
	"math"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
	"github.com/pingcap/tidb/pkg/parser/opcode"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
	"github.com/Percona-Lab/FunDB/internal/vector"
)

// This file is about the type VECTOR and its functions, those of MySQL (with DISTANCE of
// Percona Server and HeatWave) and those of MariaDB. A value is a byte string with 4 bytes
// for each number. Only the static type of an expression tells that it is a vector.

const (
	// vectorRecall is the setting for how many of the nearest rows a search should find.
	vectorRecall = "fundb_vector_recall"
	// defaultDistance is MariaDB's for VECTOR indexes that do not say it.
	defaultDistance = "mhnsw_default_distance"

	maxDimensions = 16383
	erNotVector   = 6136
	erVectorText  = 6138
	erVectorMix   = 4078 // MariaDB
	erVectorArg   = 4079 // MariaDB
	erNoDistance  = 4206 // MariaDB
)

func vectorOf(dimensions int) typ {
	return typ{kind: store.Bytes, width: store.VectorType, length: 4 * dimensions}
}

func (t typ) isVector() bool { return t.width == store.VectorType && t.kind == store.Bytes }

// distance is a call of a function for the distance between a column and something that is
// the same for all rows, which a VECTOR index may help with.
type distance struct {
	src, col int
	query    *expr
	metric   metric
}

type metric uint8

const (
	euclidean metric = iota
	euclideanSquared
	cosine
	dot
	manhattan
)

var metricNames = map[string]metric{"EUCLIDEAN": euclidean, "EUCLIDEAN_SQUARED": euclideanSquared, "COSINE": cosine, "DOT": dot, "MANHATTAN": manhattan}

// of returns the distance between two vectors with the same number of dimensions.
func (m metric) of(a, b string) store.Value {
	switch m {
	case manhattan:
		return store.FloatValue(vector.Manhattan(a, b))
	}
	s := vector.SumsOf(a, b)
	switch m {
	case euclideanSquared:
		return store.FloatValue(s.Square)
	case dot:
		return store.FloatValue(-s.AB)
	case cosine:
		if d, ok := s.Cosine(); ok {
			return store.FloatValue(d)
		}
		return store.Value{}
	}
	return store.FloatValue(math.Sqrt(s.Square))
}

// vectorFriends are the functions of MySQL that take a vector as an argument.
var vectorFriends = strings.Fields("from_vector vector_to_string vector_dim distance vector_distance vec_distance vec_distance_euclidean vec_distance_cosine vec_totext " +
	"length octet_length char_length character_length bit_length lengthb hex to_base64 md5 sha1 sha sha2 crc32 crc32c compress aes_encrypt statement_digest " +
	"if ifnull nvl nvl2 nullif coalesce isnull any_value count group_concat inet_ntoa row values " + setValue)

// refusing tells what n is called in messages if it does not take vectors.
func refusing(n ast.ExprNode) string {
	switch x := n.(type) {
	case *ast.BinaryOperationExpr:
		switch x.Op {
		case opcode.EQ, opcode.NE, opcode.NullEQ, opcode.LogicAnd, opcode.LogicOr, opcode.LogicXor:
			return ""
		}
		var b strings.Builder
		x.Op.Format(&b)
		return b.String()
	case *ast.UnaryOperationExpr:
		if x.Op == opcode.Not || x.Op == opcode.Not2 {
			return "="
		}
		return "-"
	case *ast.BetweenExpr:
		return "between"
	case *ast.PatternLikeOrIlikeExpr:
		return "like"
	case *ast.FuncCallExpr:
		if x.Schema.O == "" && isFunction(x.FnName.L) && !slices.Contains(vectorFriends, x.FnName.L) {
			return x.FnName.L
		}
	case *ast.AggregateFuncExpr:
		if name := strings.ToLower(x.F); !slices.Contains(vectorFriends, name) {
			return name
		}
	case *ast.WindowFuncExpr:
		if collects(x.Args) {
			return ""
		}
		return strings.ToLower(x.Name)
	case *ast.FuncCastExpr:
		if ty := x.Tp.GetType(); x.Tp.GetCharset() == "binary" && (ty == pmysql.TypeVarString || ty == pmysql.TypeString) {
			return ""
		}
		return "cast_as_char"
	}
	return ""
}

// checkVector complains if a vector is where MySQL does not take one. For MariaDB it is a
// byte string that one just cannot calculate with.
func (s *scope) checkVector(outer ast.ExprNode, e *expr) error {
	name := refusing(outer)
	if name == "" {
		return nil
	}
	if !s.session.maria() {
		return mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, name)
	}
	if slices.Contains([]string{"+", "-", "*", "/", "%", "DIV", "sum", "avg"}, name) {
		if _, binary := outer.(*ast.BinaryOperationExpr); binary {
			return mysql.NewError(erVectorMix, "Illegal parameter data types vector and int for operation '"+name+"'")
		}
		return mysql.NewError(erVectorArg, "Illegal parameter data type vector for operation '"+name+"'")
	}
	return nil
}

func (s *scope) checkVectors(outer ast.ExprNode, list []*expr) error {
	for _, e := range list {
		if e.isVector() {
			return s.checkVector(outer, e)
		}
		if e.isGeometry() {
			return s.checkGeometry(outer, e)
		}
	}
	return nil
}

// checkCompared does that for l = r.
func (s *scope) checkCompared(op opcode.Op, l, r *expr) error {
	if l.isGeometry() != r.isGeometry() && s.session.maria() {
		g, other := l, r
		if r.isGeometry() {
			g, other = r, l
		}
		if (other.isInteger() || other.kind == store.Decimal || other.kind == store.Float) && (op == opcode.EQ || op == opcode.NullEQ || op == opcode.NE) {
			sign := map[opcode.Op]string{opcode.EQ: "=", opcode.NullEQ: "<=>", opcode.NE: "<>"}[op]
			return mysql.NewError(erVectorMix, "Illegal parameter data types "+s.geometryWord(g)+" and "+typeWord(other.typ)+" for operation '"+sign+"'")
		}
	}
	if l.isVector() == r.isVector() || s.session.maria() || l.param || r.param || l.variable || r.variable {
		return nil
	}
	name := map[opcode.Op]string{opcode.EQ: "=", opcode.NullEQ: "<=>"}[op]
	if name == "" {
		return nil
	}
	return mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, name)
}

// finite reports whether s is a vector of ordinary numbers.
func finite(s string) bool {
	for i := 3; i < len(s); i += 4 {
		if s[i]&0x7f == 0x7f && s[i-1]&0x80 != 0 {
			return false
		}
	}
	return true
}

// assignVector converts v for a VECTOR column.
func assignVector(c *store.Column, v store.Value, row int) (store.Value, error) {
	if c.Exact { // by MariaDB's rules
		if v.K != store.Bytes && v.K != store.String {
			return v, mysql.NewError(erVectorMix, "Cannot cast '"+typeWord(typ{kind: v.K})+"' as 'vector' in assignment of `"+c.Name+"`")
		}
		if len(v.S) != 4*c.Length || !finite(v.S) || v.K == store.String && !fromClient(v.S) {
			return v, mysql.NewError(mysql.ER_TRUNCATED_WRONG_VALUE, "Incorrect vector value: '"+printable(v.S)+"' for column `"+c.Name+"` at row "+strconv.Itoa(row))
		}
		return store.BytesValue(v.S), nil
	}
	what := ""
	switch {
	case v.K == store.String && !fromClient(v.S) || v.K != store.Bytes && v.K != store.String && !isNumber(v):
		what = "string, size: " + strconv.Itoa(len(v.String()))
	case isNumber(v):
		what = "numeric, size: 64"
	case len(v.S) == 0 || len(v.S)%4 != 0:
		what = "string, size: " + strconv.Itoa(len(v.S))
	case !finite(v.S):
		what = "NAN or INF, size: " + strconv.Itoa(len(v.S))
	case len(v.S) > 4*c.Length:
		return v, mysql.NewDefaultError(mysql.ER_DATA_TOO_LONG, c.Name, row)
	default:
		return store.BytesValue(v.S), nil
	}
	return v, mysql.NewError(erNotVector, "Value of type '"+what+"' cannot be converted to 'vector' type.")
}

// fromClient tells whether a text can be a vector that a client has sent as a parameter: it
// does not say that this is binary. MySQL's rule that a text is no vector is about
// literals, which do not have such characters.
func fromClient(s string) bool {
	return !utf8.ValidString(s) || strings.ContainsFunc(s, func(r rune) bool { return r < ' ' })
}

func isNumber(v store.Value) bool {
	return v.IsInteger() || v.K == store.Decimal || v.K == store.Float
}

// parseFloat32 reads a number as strtof does.
func parseFloat32(s string) (float32, bool) {
	s = strings.TrimSpace(s)
	if s == "" || strings.ContainsAny(s, "_nN") || strings.ContainsAny(s, "iI") {
		return 0, false
	}
	if low := strings.ToLower(s); strings.Contains(low, "0x") && !strings.Contains(low, "p") {
		s += "p0"
	}
	x, err := strconv.ParseFloat(s, 32)
	return float32(x), err == nil
}

// parseVector reads '[1,2,3]' by MySQL's rules.
func parseVector(s string) (string, bool) {
	t := strings.TrimSpace(s)
	if len(t) < 3 || t[0] != '[' || t[len(t)-1] != ']' {
		return "", false
	}
	var out []float32
	for part := range strings.SplitSeq(t[1:len(t)-1], ",") {
		x, ok := parseFloat32(part)
		if a := math.Abs(float64(x)); !ok || a < 0x1p-126 && strings.ContainsAny(mantissa(part), "123456789") {
			return "", false
		}
		if out = append(out, x); len(out) > maxDimensions {
			return "", false
		}
	}
	return string(vector.Append(nil, out)), true
}

func mantissa(s string) string {
	s, _, _ = strings.Cut(strings.ToLower(s), "e")
	return s
}

// parseVectorJSON does it by MariaDB's: an array of numbers. If it is wrong, at is where,
// or 0 if a number is too large.
func parseVectorJSON(s string) (v string, at int, ok bool) {
	i := 0
	space := func() {
		for i < len(s) && strings.IndexByte(" \t\r\n", s[i]) >= 0 {
			i++
		}
	}
	if space(); i == len(s) || s[i] != '[' {
		return "", i + 1, false
	}
	i++
	var out []float32
	if space(); i < len(s) && s[i] == ']' {
		return "", 0, true
	}
	for {
		space()
		from := i
		for i < len(s) && strings.IndexByte("+-.0123456789eE", s[i]) >= 0 {
			i++
		}
		if from == i { // something else, whose end is where the error is
			for i < len(s) && strings.IndexByte(",]", s[i]) < 0 && s[from] != '[' && s[from] != '{' {
				i++
			}
			return "", min(max(i, from+1), len(s)), false
		}
		x, err := strconv.ParseFloat(s[from:i], 32)
		if err != nil {
			if math.IsInf(x, 0) {
				return "", 0, false
			}
			return "", i, false
		}
		out = append(out, float32(x))
		space()
		if i == len(s) || s[i] != ',' && s[i] != ']' {
			return "", min(i+1, len(s)), false
		}
		if i++; s[i-1] == ']' {
			return string(vector.Append(nil, out)), 0, true
		}
	}
}

func wrongVector(v string) error {
	shown := ""
	if utf8.ValidString(v) && len(v)%4 == 0 {
		shown = v
	}
	return mysql.NewError(erVectorText, "Data cannot be converted to a valid vector: '"+shown+"'")
}

// asVector returns the bytes of an argument that has to be a vector.
func asVector(v store.Value) (string, error) {
	if len(v.S) == 0 || len(v.S)%4 != 0 {
		return "", wrongVector("")
	}
	return v.S, nil
}

// mayBeVector tells if an argument can hold one.
func mayBeVector(e *expr) bool {
	return e.kind == store.Bytes || e.kind == store.Null || e.param || e.variable
}

func vectorText(v string, element func(float32) string) string {
	b := make([]byte, 0, len(v)*4)
	b = append(b, '[')
	for i, x := range vector.Decode(v) {
		if i > 0 {
			b = append(b, ',')
		}
		b = append(b, element(x)...)
	}
	return string(append(b, ']'))
}

func scientific(x float32) string {
	switch {
	case math.IsNaN(float64(x)):
		return "nan"
	case math.IsInf(float64(x), 1):
		return "inf"
	case math.IsInf(float64(x), -1):
		return "-inf"
	}
	return strconv.FormatFloat(float64(x), 'e', 5, 32)
}

func shortest(x float32) string {
	switch {
	case math.IsNaN(float64(x)):
		return "NaN"
	case math.IsInf(float64(x), 1):
		return "Inf"
	case math.IsInf(float64(x), -1):
		return "-Inf"
	case x == 0:
		return "0"
	}
	return store.Value{K: store.Float, N: math.Float64bits(float64(x)), Scale: 1}.String()
}

var vectorFunctions = map[string]int{"to_vector": 1, "string_to_vector": 1, "from_vector": 1, "vector_to_string": 1, "vector_dim": 1, "distance": 3, "vector_distance": 3,
	"vec_fromtext": 1, "vec_totext": 1, "vec_distance": 2, "vec_distance_euclidean": 2, "vec_distance_cosine": 2}

// mariaVectorNames are how MariaDB writes them in messages.
var mariaVectorNames = map[string]string{"vec_totext": "VEC_ToText", "vec_distance": "VEC_DISTANCE", "vec_distance_euclidean": "VEC_DISTANCE_EUCLIDEAN", "vec_distance_cosine": "VEC_DISTANCE_COSINE"}

func (s *scope) vectorFunction(name string, x *ast.FuncCallExpr) (*expr, error) {
	if len(x.Args) != vectorFunctions[name] {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, x.FnName.O)
	}
	args, err := s.compileAll(x.Args[:min(len(x.Args), 2)])
	if err != nil {
		return nil, err
	}
	wrong := mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, name)
	illegal := func(e *expr) error {
		return mysql.NewError(erVectorArg, "Illegal parameter data type "+typeWord(e.typ)+" for operation '"+mariaVectorNames[name]+"'")
	}
	switch name {
	case "to_vector", "string_to_vector":
		if a := args[0]; !a.isText() && !mayBeVector(a) || a.isVector() {
			return nil, wrong
		}
		out := apply(vectorOf(maxDimensions), true, args, remembered(func(text string) (store.Value, error) {
			v, ok := parseVector(text)
			if !ok {
				return store.Value{}, mysql.NewError(erVectorText, "Data cannot be converted to a valid vector: '"+text+"'")
			}
			return store.BytesValue(v), nil
		}))
		out.called = name
		return out, nil
	case "vec_fromtext":
		parse := remembered(func(text string) (store.Value, error) {
			if v, _, ok := parseVectorJSON(text); ok {
				return store.BytesValue(v), nil
			}
			return store.Value{}, nil
		})
		out := applyIn(vectorOf(maxDimensions), true, args, func(e *env, a []store.Value) (store.Value, error) {
			v, _ := parse(a)
			if v.IsNull() && e.execution != nil {
				text := a[0].String()
				if _, at, _ := parseVectorJSON(text); at == 0 {
					e.warn("Warning", mysql.ER_TRUNCATED_WRONG_VALUE, "Truncated incorrect vector value: '"+text+"'")
				} else {
					e.warn("Warning", 4204, "Invalid vector format at offset: "+strconv.Itoa(at)+" for '"+text+"'. Must be a valid JSON array of numbers.")
				}
			}
			return v, nil
		})
		if k := args[0].known; k != nil && !k.IsNull() {
			if v, _, ok := parseVectorJSON(k.String()); ok {
				out.typ = vectorOf(len(v) / 4)
			}
		}
		out.called = name
		return out, nil
	case "from_vector", "vector_to_string", "vector_dim":
		if !mayBeVector(args[0]) {
			return nil, wrong
		}
		t := typ{kind: store.String, length: 16 * maxDimensions}
		if name == "vector_dim" {
			t = typ{kind: store.Int, length: 10}
		}
		return s.connected(apply(t, true, args, func(a []store.Value) (store.Value, error) {
			v, err := asVector(a[0])
			if err != nil {
				return store.Value{}, err
			}
			if name == "vector_dim" {
				return store.IntValue(int64(len(v) / 4)), nil
			}
			return store.StringValue(vectorText(v, scientific)), nil
		}), args), nil
	case "vec_totext":
		if !mayBeVector(args[0]) {
			return nil, illegal(args[0])
		}
		return s.connected(applyIn(typ{kind: store.String, length: 16 * maxDimensions}, true, args, func(e *env, a []store.Value) (store.Value, error) {
			if len(a[0].S)%4 != 0 {
				if e.execution != nil {
					e.warn("Warning", 4203, "Invalid binary vector format. Must use IEEE standard float representation in little-endian format. Use VEC_FromText() to generate it.")
				}
				return store.Value{}, nil
			}
			return store.StringValue(vectorText(a[0].S, shortest)), nil
		}), args), nil
	}
	// The distances
	ofMaria := strings.HasPrefix(name, "vec_")
	m := euclidean
	switch name {
	case "vec_distance_cosine":
		m = cosine
	case "vec_distance":
		if m, err = s.indexMetric(args); err != nil {
			return nil, err
		}
	case "distance", "vector_distance":
		v, isValue := x.Args[2].(*driver.ValueExpr)
		if !isValue || v.Kind() != driver.KindString {
			return nil, mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to "+name+": the metric has to be a constant string")
		}
		known := false
		if m, known = metricNames[strings.ToUpper(v.GetString())]; !known {
			return nil, mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to "+name+": the metric '"+v.GetString()+"' is not one of EUCLIDEAN, EUCLIDEAN_SQUARED, COSINE, DOT and MANHATTAN")
		}
	}
	for _, a := range args {
		if !mayBeVector(a) {
			if ofMaria {
				return nil, illegal(a)
			}
			return nil, wrong
		}
	}
	out := apply(typ{kind: store.Float}, true, args, func(a []store.Value) (store.Value, error) {
		if ofMaria {
			if len(a[0].S) != len(a[1].S) || len(a[0].S)%4 != 0 {
				return store.Value{}, nil
			}
			d := m.of(a[0].S, a[1].S)
			if d.IsNull() { // as in MariaDB
				d = store.FloatValue(0)
			}
			return d, nil
		}
		l, err := asVector(a[0])
		if err != nil {
			return store.Value{}, err
		}
		r, err := asVector(a[1])
		if err != nil {
			return store.Value{}, err
		}
		if len(l) != len(r) {
			return store.Value{}, mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to "+name+": the vectors have "+strconv.Itoa(len(l)/4)+" and "+strconv.Itoa(len(r)/4)+" dimensions")
		}
		return m.of(l, r), nil
	})
	for i, a := range args {
		if o := args[1-i]; a.src >= 0 && a.isVector() && sourcesOnly(o.deps) == 0 {
			out.distance = &distance{src: a.src, col: a.col, query: o, metric: m}
			break
		}
	}
	out.called = name
	return out, nil
}

// indexMetric finds the distance that VEC_DISTANCE is about.
func (s *scope) indexMetric(args []*expr) (metric, error) {
	for _, a := range args {
		if a.src < 0 || s.block.sources[a.src].table == nil {
			continue
		}
		for _, ix := range s.block.sources[a.src].table.FullText {
			if ix.Vector != nil && ix.Columns[0] == a.col {
				if ix.Vector.Cosine {
					return cosine, nil
				}
				return euclidean, nil
			}
		}
	}
	return 0, mysql.NewError(erNoDistance, "Cannot determine distance type for VEC_DISTANCE, index is not found")
}

// remembered makes a function of a text that keeps its last result. Usually it is the same
// for all rows, and a long text.
func remembered(f func(string) (store.Value, error)) func([]store.Value) (store.Value, error) {
	type result struct {
		text string
		v    store.Value
	}
	var last atomic.Pointer[result]
	return func(a []store.Value) (store.Value, error) {
		text := a[0].String()
		if r := last.Load(); r != nil && r.text == text {
			return r.v, nil
		}
		v, err := f(text)
		if err == nil {
			last.Store(&result{text, v})
		}
		return v, err
	}
}

// typeWord is what MariaDB calls a type in messages.
func typeWord(t typ) string {
	switch {
	case t.isAddress():
		return string(t.kind.AddressType())
	case t.isInteger() && t.truth:
		return "boolean"
	case t.isInteger():
		name := string(t.integerWidth())
		if t.kind == store.Uint && t.width != store.YearType && t.width != store.BitType {
			name += " unsigned"
		}
		return name
	case t.width == store.TimestampType:
		return "timestamp"
	case t.kind == store.Float && t.short:
		return "float"
	}
	switch t.kind {
	case store.Decimal:
		return "decimal"
	case store.Float:
		return "double"
	case store.Datetime:
		return "datetime"
	case store.Date:
		return "date"
	case store.Time:
		return "time"
	}
	if t.isVector() {
		return "vector"
	}
	return "varchar"
}

// vectorMark begins the name of a parser for a FULLTEXT key that stands for a VECTOR key,
// and the distance follows.
const vectorMark = "\x03"

// vectorIndex finds statements that may define one. The parser takes some of them, but
// with the syntax of TiDB.
var vectorIndex = regexp.MustCompile(`(?is)^\s*(CREATE|ALTER)\b.*\bVECTOR\s+(INDEX|KEY)\b`)

// vectorKeys finds VECTOR keys, with the options of MariaDB or of Percona Server:
//
//	VECTOR {KEY|INDEX} name (column) M=6 DISTANCE=cosine
//	VECTOR {KEY|INDEX} name (column) TYPE hnsw (M=16, ef_construction=200, metric=cosine)
func vectorKeys(t tokens) (cuts []cut, err error) {
	for i := 1; i < len(t.list); i++ {
		if !t.at(i, "VECTOR") {
			continue
		}
		created := t.at(0, "CREATE") && (i == 1 || t.at(1, "OR", "REPLACE") && i == 3)
		item := t.at(i-1, "(") || t.at(i-1, ",") || t.at(i-1, "ADD")
		if !created && !item {
			continue
		}
		if !t.list[min(i+1, len(t.list)-1)].isOne("KEY", "INDEX") { // or VECTOR name (column), but a column may have that name
			open := i + 1
			if !t.at(open, "(") {
				open++
			}
			if !item || !t.at(open, "(") || !t.at(open+2, ")") || t.list[open+1].kind != 'w' && t.list[open+1].kind != 'q' {
				continue
			}
		}
		columns := i + 1
		for columns < len(t.list) && !t.at(columns, "(") {
			if t.list[columns].isOne("USING", "TYPE") && columns+1 < len(t.list) && t.list[columns+1].is("HNSW") {
				cuts = append(cuts, cut{t.start(columns), t.after(columns + 1), " "})
			}
			columns++
		}
		last := t.closing(columns)
		if last >= len(t.list) {
			continue
		}
		distance := ""
		inside := false
		j := last + 1
		for j < len(t.list) {
			word := strings.ToUpper(strings.Trim(t.list[j].text, "`"))
			if inside && (t.at(j, ",") || t.at(j, ")")) {
				inside = !t.at(j, ")")
				cuts = append(cuts, cut{t.start(j), t.after(j), " "})
				j++
				continue
			}
			if !inside && t.list[j].isOne("USING", "TYPE") && j+1 < len(t.list) && t.list[j+1].is("HNSW") {
				cuts = append(cuts, cut{t.start(j), t.after(j + 1), " "})
				if j += 2; t.at(j, "(") {
					cuts = append(cuts, cut{t.start(j), t.after(j), " "})
					inside = true
					j++
				}
				continue
			}
			if !inside && t.at(j, "COMMENT") && j+1 < len(t.list) {
				if j++; t.at(j, "=") {
					j++
				}
				j++
				continue
			}
			if !slices.Contains([]string{"M", "DISTANCE", "METRIC", "EF_CONSTRUCTION"}, word) || j+1 >= len(t.list) {
				break
			}
			v := j + 1
			if t.at(v, "=") {
				v++
			}
			if v >= len(t.list) {
				break
			}
			value := strings.ToLower(strings.Trim(t.list[v].text, "'\"`"))
			n, e := strconv.Atoi(value)
			switch {
			case word == "DISTANCE" || word == "METRIC":
				if distance = value; value != "euclidean" && value != "cosine" {
					err = mysql.NewError(1912, "Incorrect value '"+value+"' for option '"+strings.ToLower(word)+"'")
				}
			case e != nil, word == "M" && (n < 2 || n > 200):
				err = mysql.NewError(1912, "Incorrect value '"+value+"' for option '"+strings.ToLower(word)+"'")
			}
			if err != nil {
				return nil, err
			}
			cuts = append(cuts, cut{t.start(j), t.after(v), " "})
			j = v + 1
		}
		cuts = append(cuts, cut{t.start(i), t.after(i), "FULLTEXT"}, cut{t.after(last), t.after(last), " WITH PARSER `" + vectorMark + distance + "`"})
		i = last
	}
	return cuts, nil
}

// completeKey adds what a key that a statement defines takes from variables.
func (s *Session) completeKey(k *keyDef) {
	k.allWords = !s.isOn("innodb_ft_enable_stopword")
	if k.vector && k.parser == "" && s.maria() {
		v, err := s.systemVar(defaultDistance, false)
		k.cosine = err == nil && strings.EqualFold(v.String(), "cosine")
	}
}

func (s *Session) vectorKeyText(ix *store.Index, c *store.Column) string {
	l := "  VECTOR KEY " + quoteName(ix.Name) + " (" + quoteName(c.Name) + ")"
	if ix.State != store.IndexPublic {
		l += " /* being built */"
	}
	if ix.Comment != "" {
		l += " COMMENT " + quoteText(ix.Comment)
	}
	if ix.Vector.Cosine && s.maria() {
		l += " `distance`='cosine'"
	} else if ix.Vector.Cosine {
		l += " DISTANCE=cosine"
	}
	if ix.Invisible && s.maria() {
		l += " IGNORED"
	} else if ix.Invisible {
		l += " /*!80000 INVISIBLE */"
	}
	return l
}

func wrongDimensions(c *store.Column, n int) error {
	return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Column '"+c.Name+"' has a VECTOR index, so its vectors need "+strconv.Itoa(c.Length)+" dimensions, not "+strconv.Itoa(n))
}
