package sql

import (
	"errors"
	"fmt"
	"math"
	"math/big"
	"regexp"
	"strconv"
	"strings"
	"sync/atomic"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/charset"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// matcher tests text against a pattern.
type matcher func(string) bool

// matching returns an expression that tells whether x matches a pattern, which
// is compiled again only when it changes.
func matching(x, pattern *expr, negate bool, compile func(string) (matcher, error)) *expr {
	type compiled struct {
		pattern string
		match   matcher
	}
	var last atomic.Pointer[compiled]
	return predicate([]*expr{x, pattern}, false, func(a []store.Value) (store.Value, error) {
		p := a[1].String()
		c := last.Load()
		if c == nil || c.pattern != p {
			m, err := compile(p)
			if err != nil {
				return store.Value{}, err
			}
			c = &compiled{p, m}
			last.Store(c)
		}
		return boolean(c.match(a[0].String()) != negate), nil
	})
}

func (s *scope) like(x *ast.PatternLikeOrIlikeExpr) (*expr, error) {
	if !x.IsLike {
		return nil, unsupported("this form of LIKE")
	}
	v, err := s.compileAll([]ast.ExprNode{x.Expr, x.Pattern})
	if err != nil {
		return nil, err
	}
	v[0], v[1] = addressText(v[0]), addressText(v[1])
	coll, err := matchCollation("like", v)
	if err != nil {
		return nil, err
	}
	escape := rune(x.Escape)
	if !x.EscapeExplicit && s.session.modes.parser.HasNoBackslashEscapesMode() {
		escape = 0
	}
	return matching(v[0], v[1], x.Not, func(p string) (matcher, error) { return store.LikePattern(p, escape, coll), nil }), nil
}

func (s *scope) regexp(x *ast.PatternRegexpExpr) (*expr, error) {
	v, err := s.compileAll([]ast.ExprNode{x.Expr, x.Pattern})
	if err != nil {
		return nil, err
	}
	v[0], v[1] = addressText(v[0]), addressText(v[1])
	coll, err := matchCollation("regexp", v)
	if err != nil {
		return nil, err
	}
	return matching(v[0], v[1], x.Not, func(p string) (matcher, error) {
		re, err := compileRegexp(p, "", coll)
		if err != nil {
			return nil, err
		}
		return re.MatchString, nil
	}), nil
}

// matchCollation returns the collation for matching text with a pattern.
func matchCollation(op string, v []*expr) (store.Collation, error) {
	if _, _, err := aligned(op, v[0], v[1]); err != nil {
		return 0, err
	}
	if v[0].kind == store.Bytes || v[1].kind == store.Bytes {
		return store.Binary, nil
	}
	c, _, _ := mixed(v[0].typ, v[1].typ)
	return c, nil
}

// longestRegexp limits patterns, which take several hundred bytes of memory for each
// byte of text once compiled.
const longestRegexp = 256 << 10

// compileRegexp compiles a pattern with MySQL's match control characters.
func compileRegexp(p, control string, c store.Collation) (*regexp.Regexp, error) {
	if len(p) > longestRegexp {
		return nil, mysql.NewError(3700, "The regular expression pattern exceeds limits on size or complexity.")
	}
	if p == "" {
		return nil, mysql.NewError(3685, "Illegal argument to a regular expression.")
	}
	fold, flags := !c.ByCode() && c != store.CaseSensitive, ""
	for _, f := range control {
		switch f {
		case 'c':
			fold = false
		case 'i':
			fold = true
		case 'm':
			flags += "m"
		case 'n':
			flags += "s"
		case 'u':
		default:
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "regexp_like")
		}
	}
	if fold {
		flags += "i"
	}
	if flags != "" {
		flags = "(?" + flags + ")"
	}
	re, err := regexp.Compile(flags + p)
	if err != nil {
		return nil, unsupported("the regular expression '" + printable(p) + "'")
	}
	return re, nil
}

// asBinary returns e as a binary string, which is compared byte by byte.
func asBinary(e *expr) *expr {
	if e.kind == store.Bytes {
		return e
	}
	e = addressBytes(e)
	t := typ{kind: store.Bytes, length: e.chars(), notNull: e.notNull}
	if e.kind == store.String && e.known == nil { // characters have up to four bytes
		t.length = min(4*t.length, math.MaxUint32)
	}
	return apply(t, true, []*expr{e}, func(a []store.Value) (store.Value, error) { return t.coerce(a[0]), nil })
}

func (s *scope) collate(x *ast.SetCollationExpr) (*expr, error) {
	e, err := s.compile(x.Expr)
	if err != nil {
		return nil, err
	}
	e = addressText(e)
	name := strings.ToLower(x.Collate)
	c, known := s.session.collationFor(name)
	switch {
	case name == "binary" && e.kind == store.Bytes:
		return e, nil
	case name == "binary":
		return nil, mysql.NewDefaultError(mysql.ER_COLLATION_CHARSET_MISMATCH, x.Collate, charsetName)
	case !known:
		return nil, unsupported("the collation " + x.Collate)
	case e.kind == store.Bytes:
		return nil, mysql.NewDefaultError(mysql.ER_COLLATION_CHARSET_MISMATCH, x.Collate, "binary")
	}
	out := *recollated(asText(e), c)
	if out.firm = explicit; e.coll == c && e.kind == store.String {
		out.src = e.src
	}
	return &out, nil
}

// cast compiles CAST, CONVERT and BINARY.
func (s *scope) cast(x *ast.FuncCastExpr) (*expr, error) {
	e, err := s.compile(x.Expr)
	if err != nil {
		return nil, err
	}
	t := x.Tp
	if out, err := s.geometryCast(e, t); out != nil || err != nil {
		return out, err
	}
	if err := castRefused(e, t.GetType(), pmysql.HasUnsignedFlag(t.GetFlag())); err != nil {
		return nil, err
	}
	if ty := t.GetType(); ty == pmysql.TypeLonglong || ty == pmysql.TypeNewDecimal || ty == pmysql.TypeDouble {
		e = numeric(e)
		if e.json == extractedDoc && ty != pmysql.TypeLonglong {
			e = apply(typ{kind: store.String, length: e.length, coll: e.coll}, true, []*expr{e}, func(a []store.Value) (store.Value, error) {
				return store.StringValue(documentNumber(a[0].S).String()), nil
			})
		}
	}
	if e.kind == store.JSON {
		switch ty := t.GetType(); {
		case ty == pmysql.TypeLonglong:
			e = scalarOf(e, "INTEGER", false)
		case ty == pmysql.TypeNewDecimal:
			e = scalarOf(e, "DECIMAL", false)
		case ty == pmysql.TypeDate:
			e = scalarOf(e, "DATE", true)
		case ty == pmysql.TypeDatetime:
			e = scalarOf(e, "DATETIME", true)
		case ty == pmysql.TypeDuration:
			e = scalarOf(e, "TIME", true)
		}
	}
	c := &store.Column{Length: max(t.GetFlen(), 0), Scale: max(t.GetDecimal(), 0)}
	switch t.GetType() {
	case pmysql.TypeLonglong:
		c.Type, c.Unsigned = store.BigInt, pmysql.HasUnsignedFlag(t.GetFlag())
	case pmysql.TypeNewDecimal:
		if c.Type = store.DecimalType; c.Length == 0 {
			c.Length = 10
		}
		switch {
		case c.Scale > store.MaxDecimalScale:
			return nil, mysql.NewDefaultError(mysql.ER_TOO_BIG_SCALE, c.Scale, normalized(x.Expr), store.MaxDecimalScale)
		case c.Length > store.MaxDecimalDigits:
			return nil, mysql.NewDefaultError(mysql.ER_TOO_BIG_PRECISION, c.Length, normalized(x.Expr), store.MaxDecimalDigits)
		case c.Scale > c.Length:
			return nil, mysql.NewDefaultError(mysql.ER_M_BIGGER_THAN_D, "")
		}
	case pmysql.TypeDate:
		c.Type, c.Scale = store.DateType, 0
	case pmysql.TypeDatetime:
		if c.Type = store.DatetimeType; c.Scale > 6 {
			return nil, mysql.NewError(mysql.ER_TOO_BIG_PRECISION, "Too-big precision "+itoa(c.Scale)+" specified for 'CAST'. Maximum is 6.")
		}
	case pmysql.TypeVarString, pmysql.TypeString:
		short := false // nobody is told that bytes are cut off
		if !strings.EqualFold(t.GetCharset(), charset.CharsetBin) {
			e = characters(e)
		} else if e.isAddress() {
			e, short = addressBytes(e), true
		}
		out := e
		// CHAR(n) BINARY is text with a binary collation, unlike BINARY(n). The
		// parser cannot tell CHAR BINARY from BINARY, which is far more common.
		byCode := t.GetType() == pmysql.TypeVarString && pmysql.HasBinaryFlag(t.GetFlag()) && t.GetFlen() >= 0
		binary := strings.EqualFold(t.GetCharset(), charset.CharsetBin) && !byCode
		if n := t.GetFlen(); n >= 0 {
			if n > math.MaxInt32*2+1 {
				return nil, mysql.NewError(mysql.ER_TOO_BIG_DISPLAYWIDTH, "Display width out of range for column '"+normalized(x.Expr)+"' (max = 4294967295)")
			}
			out = applyIn(typ{kind: store.String, length: n, notNull: e.notNull && n <= MaxAllowedPacket}, true, []*expr{e}, func(e *env, a []store.Value) (store.Value, error) {
				if s := a[0].String(); binary {
					if len(s) > n && short {
						return store.StringValue(s[:n]), nil
					}
					if len(s) > n {
						return store.StringValue(s[:n]), e.truncated("BINARY("+itoa(n)+")", a[0])
					}
					if n > MaxAllowedPacket {
						return e.tooLong("cast_as_binary"), nil
					}
					return store.StringValue(s[:min(n, len(s))] + strings.Repeat("\x00", max(n-len(s), 0))), nil
				}
				r := []rune(a[0].String())
				if len(r) > n {
					return store.StringValue(string(r[:n])), e.truncated("CHAR("+itoa(n)+")", store.StringValue(string(r)))
				}
				return a[0], nil
			})
		}
		if binary {
			return asBinary(out), nil
		}
		if byCode {
			return recollated(asText(out), store.BinaryPad), nil
		}
		if set := strings.ToLower(t.GetCharset()); set != "ascii" && set != "latin1" && !accepted(set) {
			return nil, unsupported("the character set " + t.GetCharset())
		}
		return recollated(inCharset(out, constant(store.StringValue(t.GetCharset()))), s.session.text), nil
	case pmysql.TypeDuration:
		if c.Type = store.TimeType; c.Scale > 6 {
			return nil, mysql.NewError(mysql.ER_TOO_BIG_PRECISION, "Too-big precision "+itoa(c.Scale)+" specified for 'CAST'. Maximum is 6.")
		}
	case pmysql.TypeYear:
		c.Type, c.Unsigned = store.YearType, true
	case pmysql.TypeJSON:
		if s.session.maria() {
			return castNode.compile([]*expr{e}), nil
		}
		c.Type = store.JSONType
	case pmysql.TypeFloat:
		return applyIn(typ{kind: store.Float, notNull: e.notNull, short: true}, true, []*expr{e}, func(e *env, a []store.Value) (store.Value, error) {
			return (&store.Column{Type: store.FloatType}).FloatValue(toNumber(a[0]).Float()), e.numeric(a[0])
		}), nil
	case pmysql.TypeDouble:
		return applyIn(typ{kind: store.Float, notNull: e.notNull}, true, []*expr{e}, func(e *env, a []store.Value) (store.Value, error) {
			return store.FloatValue(toNumber(a[0]).Float()), e.numeric(a[0])
		}), nil
	default:
		return nil, unsupported("CAST to this type")
	}
	to := columnType(c)
	if to.notNull = e.notNull && !c.Type.IsTime() && c.Type != store.TimeType && c.Type != store.YearType; c.Type != store.YearType {
		to.width = ""
	}
	return applyIn(to, true, []*expr{e}, func(e2 *env, a []store.Value) (store.Value, error) {
		v := a[0]
		x := e2.execution
		if v.K == store.Time && c.Type.IsTime() {
			v = today(v, e2.clock(), 6)
		}
		if c.Type == store.TimeType || c.Type == store.DatetimeType {
			v = e2.cutSeconds(v, c.Scale)
		}
		switch c.Type {
		case store.JSONType:
			if e.truth {
				return jsonValue(v.N != 0), nil
			}
			return e2.session.castJSON(e, v)
		case store.TimeType:
			if v.IsText() {
				t, exact, ok := store.ParseTime(v.S, c.Scale)
				if !ok {
					return store.Value{}, x.truncated("time", v)
				}
				if !exact {
					return t, x.truncated("time", v)
				}
				return t, nil
			}
		case store.YearType:
			whole := v
			if v.IsText() {
				s := strings.TrimSpace(v.S)
				if s = s[:len(s)-len(strings.TrimLeft(s, "0123456789"))]; s == "" {
					return store.Value{}, x.truncated("YEAR", whole)
				}
				if v = store.StringValue(s); len(s) != len(strings.TrimSpace(whole.S)) {
					if err := x.truncated("YEAR", whole); err != nil {
						return v, err
					}
				}
			} else if v.IsTime() {
				v = store.IntValue(int64(v.Fields()[0]))
				if v.N > 0 && v.N < 1901 {
					return store.Value{}, x.truncated("YEAR", whole)
				}
			}
			if out, err := assign(c, v, 1); err == nil {
				return out, nil
			}
			return store.Value{}, x.truncated("YEAR", whole)
		}
		if c.Type == store.BigInt {
			if v.K == store.Bytes && v.Scale == 1 { // a hexadecimal number
				v = store.UintValue(v.Number())
			}
			if v.K == store.Uint && !c.Unsigned {
				return store.IntValue(int64(v.N)), nil
			}
			if v.IsText() && digitsOnly.MatchString(v.S) {
				d, _ := store.ParseDecimal(strings.TrimSpace(v.S))
				n, exact := d.Unscaled(), true
				switch {
				case n.Sign() >= 0 && !n.IsUint64():
					n, exact = new(big.Int).SetUint64(math.MaxUint64), false
				case n.Sign() < 0 && !n.IsInt64():
					n, exact = big.NewInt(math.MinInt64), false
				}
				if !exact {
					if err := x.truncated("INTEGER", v); err != nil {
						return v, err
					}
				}
				if n.Sign() < 0 {
					v = store.IntValue(n.Int64())
				} else {
					v = store.UintValue(n.Uint64())
				}
				if c.Unsigned {
					return store.UintValue(v.N), nil
				}
				return store.IntValue(int64(v.N)), nil
			}
			if v.IsText() { // only the digits at the start count
				text := v
				v, _ = floorTowardsZero(numberIn(v))
				if !entire(text.S, false) {
					if err := x.truncated("INTEGER", text); err != nil {
						return v, err
					}
				}
			}
			if c.Unsigned && toNumber(v).Float() < 0 {
				return store.UintValue(bits(v)), nil
			}
		}
		if v.IsText() && c.Type.IsTime() {
			m := &modes{}
			if x != nil && x.session != nil {
				m = x.session.modes
			}
			d, rest, ok := store.ParseLooseDatetime(v.S, c.Scale, m.invalid)
			if !ok || m.noZeroDate && d.IsZeroDate() || m.noZeroIn && !d.IsZeroDate() && !m.invalid && !d.IsRealDate() {
				return store.Value{}, x.conversion("Incorrect datetime value: '" + printable(v.S) + "'")
			}
			if strings.TrimSpace(rest) != "" {
				if err := x.truncated(strings.ToLower(kindName(to.kind)), v); err != nil {
					return v, err
				}
			}
			if c.Type == store.DateType {
				d = d.ToDate()
			}
			return d, nil
		}
		if v.IsText() && c.Type == store.DecimalType && !entire(v.S, true) {
			if err := x.truncated("DECIMAL", v); err != nil {
				return v, err
			}
		}
		if out, err := assign(c, v, 1); err == nil {
			return out, nil
		}
		if c.Type.IsTime() || c.Type == store.TimeType {
			return store.Value{}, nil
		}
		return nearest(c, v), nil
	}), nil
}

var digitsOnly = regexp.MustCompile(`^\s*[-+]?[0-9]+\s*$`)

// entire reports whether all of a text is a number, or an integer.
func entire(s string, fraction bool) bool {
	s = strings.TrimSpace(s)
	if fraction {
		_, err := strconv.ParseFloat(s, 64)
		return err == nil || errors.Is(err, strconv.ErrRange)
	}
	if s != "" && (s[0] == '-' || s[0] == '+') {
		s = s[1:]
	}
	return s != "" && strings.Trim(s, "0123456789") == ""
}

func floorTowardsZero(v store.Value) (store.Value, bool) {
	d, ok := v.ToDecimal()
	if !ok {
		return v, false
	}
	whole, exact := floorDecimal(d, 0)
	if !exact && d.Float() < 0 {
		whole = store.AddDecimal(whole, store.Value{K: store.Decimal, N: 1}, false)
	}
	return whole, true
}

// characters makes text of bytes, which may be none.
func characters(e *expr) *expr {
	if e.kind != store.Bytes {
		return e
	}
	return applyIn(e.typ, true, []*expr{e}, func(x *env, a []store.Value) (store.Value, error) {
		s := a[0].S
		if a[0].K != store.Bytes || utf8.ValidString(s) {
			return a[0], nil
		}
		bad := s
		for bad != "" {
			r, n := utf8.DecodeRuneInString(bad)
			if r == utf8.RuneError && n == 1 {
				break
			}
			bad = bad[n:]
		}
		if x == nil || x.execution == nil || x.session == nil {
			return store.Value{}, nil
		}
		if !x.session.maria() {
			x.warn("Warning", 1300, fmt.Sprintf("Invalid utf8mb4 character string: '%X'", bad[:min(len(bad), 3)]))
			return store.Value{}, nil
		}
		x.warn("Warning", 1300, "Invalid utf8mb4 character string: '"+inWarning(store.BytesValue(bad))+"'")
		var b strings.Builder
		for _, r := range s {
			if r == utf8.RuneError {
				r = '?'
			}
			b.WriteRune(r)
		}
		return store.BytesValue(b.String()), nil
	})
}

func asText(e *expr) *expr {
	if e.kind == store.String {
		return e
	}
	t := typ{kind: store.String, length: e.chars(), notNull: e.notNull}
	return apply(t, true, []*expr{e}, func(a []store.Value) (store.Value, error) { return t.coerce(a[0]), nil })
}

// castJSON is CAST(e AS JSON) for its value v, for which text has to be a document.
func (s *Session) castJSON(e *expr, v store.Value) (store.Value, error) {
	switch v.K {
	case store.JSON:
		return v, nil
	case store.String, store.Enum, store.Set:
		if e.isList() {
			return jsonValue(v.S), nil
		}
		x, err := (&jsonCall{name: "cast_as_json", vals: []store.Value{v}}).doc(0)
		if err != nil {
			return v, err
		}
		return jsonValue(x), nil
	}
	x, err := s.jsonMember(e, v)
	if err != nil || e.isGeometry() {
		return jsonValue(x), err
	}
	return tagged(jsonValue(x), e, v), nil
}
