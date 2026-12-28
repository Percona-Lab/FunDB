package sql

import (
	"regexp"
	"strings"
	"sync/atomic"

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
	if !x.IsLike || x.EscapeExplicit && x.Escape == 0 {
		return nil, unsupported("this form of LIKE")
	}
	v, err := s.compileAll([]ast.ExprNode{x.Expr, x.Pattern})
	if err != nil {
		return nil, err
	}
	binary := v[0].kind == store.Bytes || v[1].kind == store.Bytes
	return matching(v[0], v[1], x.Not, func(p string) (matcher, error) {
		return store.LikePattern(p, rune(x.Escape), binary), nil
	}), nil
}

func (s *scope) regexp(x *ast.PatternRegexpExpr) (*expr, error) {
	v, err := s.compileAll([]ast.ExprNode{x.Expr, x.Pattern})
	if err != nil {
		return nil, err
	}
	flags := "(?i)"
	if v[0].kind == store.Bytes || v[1].kind == store.Bytes {
		flags = ""
	}
	return matching(v[0], v[1], x.Not, func(p string) (matcher, error) {
		re, err := regexp.Compile(flags + p)
		if err != nil {
			return nil, unsupported("the regular expression '" + printable(p) + "'")
		}
		return re.MatchString, nil
	}), nil
}

// asBinary returns e as a binary string, which is compared byte by byte.
func asBinary(e *expr) *expr {
	if e.kind == store.Bytes {
		return e
	}
	t := typ{kind: store.Bytes, length: max(e.length, 32), notNull: e.notNull}
	return apply(t, true, []*expr{e}, func(a []store.Value) (store.Value, error) { return t.coerce(a[0]), nil })
}

func (s *scope) collate(x *ast.SetCollationExpr) (*expr, error) {
	e, err := s.compile(x.Expr)
	if err != nil {
		return nil, err
	}
	switch name := strings.ToLower(x.Collate); {
	case accepted(name):
		if e.kind == store.Bytes {
			return asText(e), nil
		}
		return e, nil
	case name == "binary", strings.HasSuffix(name, "_bin") && strings.HasPrefix(name, "utf8"):
		return asBinary(e), nil
	}
	return nil, unsupported("the collation " + x.Collate)
}

// cast compiles CAST, CONVERT and BINARY.
func (s *scope) cast(x *ast.FuncCastExpr) (*expr, error) {
	e, err := s.compile(x.Expr)
	if err != nil {
		return nil, err
	}
	t := x.Tp
	c := &store.Column{Length: max(t.GetFlen(), 0), Scale: max(t.GetDecimal(), 0)}
	switch t.GetType() {
	case pmysql.TypeLonglong:
		c.Type, c.Unsigned = store.BigInt, pmysql.HasUnsignedFlag(t.GetFlag())
	case pmysql.TypeNewDecimal:
		if c.Type = store.DecimalType; c.Length == 0 {
			c.Length = 10
		}
	case pmysql.TypeDate:
		c.Type, c.Scale = store.DateType, 0
	case pmysql.TypeDatetime:
		c.Type = store.DatetimeType
	case pmysql.TypeVarString, pmysql.TypeString:
		out := e
		if n := t.GetFlen(); n >= 0 {
			out = apply(typ{kind: store.String, length: n, notNull: e.notNull}, true, []*expr{e}, func(a []store.Value) (store.Value, error) {
				r := []rune(a[0].String())
				return store.StringValue(string(r[:min(n, len(r))])), nil
			})
		}
		if strings.EqualFold(t.GetCharset(), charset.CharsetBin) {
			return asBinary(out), nil
		}
		if !accepted(t.GetCharset()) {
			return nil, unsupported("the character set " + t.GetCharset())
		}
		return asText(out), nil
	case pmysql.TypeDouble:
		return apply(typ{kind: store.Float, notNull: e.notNull}, true, []*expr{e}, func(a []store.Value) (store.Value, error) {
			return store.FloatValue(toNumber(a[0]).Float()), nil
		}), nil
	default:
		return nil, unsupported("CAST to this type")
	}
	to := columnType(c)
	to.width, to.notNull = "", e.notNull && !c.Type.IsTime()
	return apply(to, true, []*expr{e}, func(a []store.Value) (store.Value, error) {
		v := a[0]
		if c.Type == store.BigInt {
			if v.IsText() { // only the digits at the start count
				v, _ = floorTowardsZero(numberIn(v))
			}
			if c.Unsigned && toNumber(v).Float() < 0 {
				return store.UintValue(bits(v)), nil
			}
		}
		if v.IsText() && c.Type.IsTime() {
			d, ok := store.ParseDatetime(v.S, c.Scale)
			if !ok {
				return store.Value{}, nil
			}
			v = d
		}
		if out, err := assign(c, v, 1); err == nil {
			return out, nil
		}
		if c.Type.IsTime() {
			return store.Value{}, nil
		}
		return nearest(c, v), nil
	}), nil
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

func asText(e *expr) *expr {
	if e.kind == store.String {
		return e
	}
	t := typ{kind: store.String, length: max(e.length, 64), notNull: e.notNull}
	return apply(t, true, []*expr{e}, func(a []store.Value) (store.Value, error) { return t.coerce(a[0]), nil })
}
