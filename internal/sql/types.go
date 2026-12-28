package sql

import (
	"cmp"
	"math"
	"math/big"
	"strconv"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// typ is the static type of an expression. Kind Null means unknown: a bare
// NULL, or a parameter before its first use.
type typ struct {
	kind    store.Kind
	scale   int              // Decimal, Datetime
	length  int              // String: characters; Decimal: digits
	width   store.ColumnType // integer column the values come from, if any
	notNull bool
}

func columnType(c *store.Column) typ {
	t := typ{kind: store.Int, length: c.Length, scale: c.Scale, notNull: c.NotNull}
	switch {
	case c.Type.IsText():
		t.kind = store.String
	case c.Type == store.DecimalType:
		t.kind = store.Decimal
	case c.Type.IsTime():
		t.kind = store.Datetime
	case c.Unsigned:
		t.kind = store.Uint
	}
	if c.Type.IsInteger() {
		t.width = c.Type
	}
	return t
}

func typeOf(v store.Value) typ {
	t := typ{kind: v.K, scale: int(v.Scale), notNull: !v.IsNull()}
	switch v.K {
	case store.String:
		t.length = len(v.S)
	case store.Decimal:
		t.length = v.Digits()
	}
	return t
}

func (t typ) isInteger() bool { return t.kind == store.Int || t.kind == store.Uint }

// merge returns the type of an expression that yields either a or b, such as
// COALESCE or CASE.
func merge(a, b typ) typ {
	switch {
	case a.kind == store.Null:
		b.notNull = false
		return b
	case b.kind == store.Null:
		a.notNull = false
		return a
	}
	r := typ{kind: a.kind, scale: max(a.scale, b.scale), length: max(a.length, b.length), notNull: a.notNull && b.notNull}
	switch {
	case a.kind == b.kind:
	case a.isInteger() && b.isInteger():
		r.kind = store.Decimal // holds both signed and unsigned values
	case a.kind == store.String || b.kind == store.String || a.kind == store.Datetime || b.kind == store.Datetime:
		r.kind, r.length = store.String, max(a.length, b.length, 32)
	case a.kind == store.Float || b.kind == store.Float:
		r.kind = store.Float
	default:
		r.kind = store.Decimal
	}
	return r
}

// coerce converts a computed value to the static type announced to the client.
// A decimal may have fewer digits than announced: MySQL returns 0, not 0.0, for
// CASE WHEN ... THEN 0 ELSE 1.5 END.
func (t typ) coerce(v store.Value) store.Value {
	if v.K == t.kind && (v.K != store.Decimal || int(v.Scale) <= t.scale) || v.IsNull() {
		return v
	}
	switch t.kind {
	case store.Decimal:
		if d, ok := toNumber(v).ToDecimal(); ok {
			return d.Rescale(min(t.scale, int(d.Scale)))
		}
	case store.Float:
		return store.FloatValue(v.Float())
	case store.String:
		return store.StringValue(v.String())
	case store.Int, store.Uint:
		if d, ok := toNumber(v).ToDecimal(); ok {
			n := d.Rescale(0).Unscaled()
			switch {
			case t.kind == store.Uint && n.IsUint64():
				return store.UintValue(n.Uint64())
			case t.kind == store.Int && n.IsInt64():
				return store.IntValue(n.Int64())
			}
		}
	}
	return v
}

// toNumber turns text into a number, exact if it has no exponent.
func toNumber(v store.Value) store.Value {
	switch v.K {
	case store.String:
		if d, ok := store.ParseDecimal(v.S); ok {
			return d
		}
		return store.FloatValue(v.Float())
	case store.Datetime: // 20261228170500
		t := v.Time()
		return store.IntValue(((((int64(t.Year())*100+int64(t.Month()))*100+int64(t.Day()))*100+
			int64(t.Hour()))*100+int64(t.Minute()))*100 + int64(t.Second()))
	}
	return v
}

// compare orders two values that are not NULL by MySQL's comparison rules.
func compare(a, b store.Value) (int, error) {
	switch {
	case a.IsInteger() && b.IsInteger():
		return store.CompareInt(a, b), nil
	case a.K == store.String && b.K == store.String:
		return store.CompareText(a.S, b.S), nil
	case a.K == store.Datetime || b.K == store.Datetime:
		for _, v := range []*store.Value{&a, &b} {
			if v.K == store.String {
				d, ok := store.ParseDatetime(v.S, 6)
				if !ok {
					return 0, mysql.NewError(mysql.ER_WRONG_VALUE, "Incorrect DATETIME value: '"+printable(v.S)+"'")
				}
				*v = d
			}
		}
		if a.K == b.K {
			return cmp.Compare(a.N, b.N), nil
		}
	}
	a, b = toNumber(a), toNumber(b)
	if a.K != store.Float && b.K != store.Float {
		x, _ := a.ToDecimal()
		y, _ := b.ToDecimal()
		return store.CompareDecimal(x, y), nil
	}
	return cmp.Compare(a.Float(), b.Float()), nil
}

func truth(v store.Value) bool {
	switch v.K {
	case store.Int, store.Uint:
		return v.N != 0
	}
	return toNumber(v).Float() != 0
}

func boolean(b bool) store.Value {
	if b {
		return store.IntValue(1)
	}
	return store.IntValue(0)
}

// arithmeticType is the type of a op b; op is one of + - * / %.
func arithmeticType(op byte, a, b typ) typ {
	null := !a.notNull || !b.notNull || op == '/' || op == '%'
	r := typ{notNull: !null}
	for _, t := range []*typ{&a, &b} {
		switch t.kind {
		case store.Datetime:
			*t = typ{kind: store.Int}
		case store.String:
			t.kind = store.Float
		}
	}
	switch {
	case a.kind == store.Null, b.kind == store.Null, a.kind == store.Float, b.kind == store.Float:
		r.kind = store.Float
	case a.isInteger() && b.isInteger() && op != '/':
		r.kind = store.Int
		if op == '%' {
			r.kind = a.kind
		} else if a.kind == store.Uint || b.kind == store.Uint {
			r.kind = store.Uint
		}
	default:
		r.kind = store.Decimal
		x, y := a.length, b.length
		if a.isInteger() {
			x, a.scale = 20, 0
		}
		if b.isInteger() {
			y, b.scale = 20, 0
		}
		switch op {
		case '*':
			r.scale, r.length = min(a.scale+b.scale, store.MaxDecimalScale), x+y
		case '/':
			r.scale = min(a.scale+4, store.MaxDecimalScale)
			r.length = x + b.scale + 4
		default:
			r.scale = max(a.scale, b.scale)
			r.length = max(x-a.scale, y-b.scale) + r.scale + 1
		}
		r.length = min(r.length, store.MaxDecimalDigits)
	}
	return r
}

// arithmetic computes a op b.
func arithmetic(op byte, a, b store.Value) (store.Value, error) {
	null := store.Value{}
	if a.IsNull() || b.IsNull() {
		return null, nil
	}
	if a.K == store.String {
		a = store.FloatValue(a.Float())
	}
	if b.K == store.String {
		b = store.FloatValue(b.Float())
	}
	a, b = toNumber(a), toNumber(b)
	if a.K == store.Float || b.K == store.Float {
		x, y := a.Float(), b.Float()
		var f float64
		switch op {
		case '+':
			f = x + y
		case '-':
			f = x - y
		case '*':
			f = x * y
		default:
			if y == 0 {
				return null, nil
			}
			if f = x / y; op == '%' {
				f = math.Mod(x, y)
			}
		}
		if math.IsInf(f, 0) {
			return null, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "DOUBLE", "expression")
		}
		return store.FloatValue(f), nil
	}
	if a.IsInteger() && b.IsInteger() && op != '/' {
		return integerArithmetic(op, a, b)
	}
	x, _ := a.ToDecimal()
	y, _ := b.ToDecimal()
	var d store.Value
	switch op {
	case '+', '-':
		d = store.AddDecimal(x, y, op == '-')
	case '*':
		d = store.MulDecimal(x, y)
	default:
		if y.Unscaled().Sign() == 0 {
			return null, nil
		}
		if op == '/' {
			d = store.DivDecimal(x, y)
			break
		}
		s := int(max(x.Scale, y.Scale))
		m := x.Rescale(s).Unscaled()
		d = store.DecimalValue(m.Rem(m, y.Rescale(s).Unscaled()), s)
	}
	if d.S != "" && d.Digits() > store.MaxDecimalDigits {
		return null, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "DECIMAL", "expression")
	}
	return d, nil
}

func integerArithmetic(op byte, a, b store.Value) (store.Value, error) {
	null := store.Value{}
	if a.K == store.Int && b.K == store.Int {
		x, y := a.Int(), b.Int()
		const small = 1 << 31
		if x < small && x > -small && y < small && y > -small {
			switch op {
			case '+':
				return store.IntValue(x + y), nil
			case '-':
				return store.IntValue(x - y), nil
			case '*':
				return store.IntValue(x * y), nil
			}
		}
	}
	// MySQL arithmetic is unsigned as soon as one operand is; the sign of a
	// remainder is that of the dividend.
	unsigned := a.K == store.Uint || b.K == store.Uint && op != '%'
	x, y := a.Unscaled(), b.Unscaled()
	switch op {
	case '+':
		x.Add(x, y)
	case '-':
		x.Sub(x, y)
	case '*':
		x.Mul(x, y)
	default:
		if y.Sign() == 0 {
			return null, nil
		}
		x.Rem(x, y)
	}
	switch {
	case unsigned && x.IsUint64():
		return store.UintValue(x.Uint64()), nil
	case unsigned:
		return null, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "BIGINT UNSIGNED", "expression")
	case !x.IsInt64():
		return null, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "BIGINT", "expression")
	}
	return store.IntValue(x.Int64()), nil
}

// appendWeight appends an encoding of v whose bytes sort as MySQL sorts values
// of one type: NULL first, numbers and times by value, text by collation. Equal
// values have equal encodings, and none is a prefix of another.
func appendWeight(b []byte, v store.Value, desc bool) []byte {
	from := len(b)
	switch v.K {
	case store.Null:
		b = append(b, 0)
	case store.String:
		b = append(b, 1)
		text := len(b)
		b = store.AppendWeight(b, v.S)
		// Weights are 16 bits and never zero, so a zero weight ends the text.
		if (len(b)-text)%2 != 0 {
			panic("odd collation weight")
		}
		b = append(b, 0, 0)
	case store.Decimal:
		b = appendDecimalWeight(b, v)
	case store.Float:
		n := v.N
		if f := v.Float(); f == 0 {
			n = 1 << 63
		} else if f < 0 {
			n = ^n
		} else {
			n |= 1 << 63
		}
		b = appendUint64(append(b, 1), n)
	default:
		sign := byte(2)
		if v.K == store.Int && v.Int() < 0 {
			sign = 1
		}
		b = appendUint64(append(b, sign), v.N)
	}
	if desc {
		for i := from; i < len(b); i++ {
			b[i] = ^b[i]
		}
	}
	return b
}

func appendUint64(b []byte, n uint64) []byte {
	for shift := 56; shift >= 0; shift -= 8 {
		b = append(b, byte(n>>shift))
	}
	return b
}

// appendDecimalWeight writes the sign, the exponent and the digits without
// trailing zeros, so that 1.5 and 1.50 have the same weight.
func appendDecimalWeight(b []byte, v store.Value) []byte {
	if v.S == "" && v.N == 0 {
		return append(b, 2)
	}
	text := v.S
	if text == "" {
		text = strconv.FormatInt(v.Int(), 10)
	}
	sign := byte(3)
	if text[0] == '-' {
		sign, text = 1, text[1:]
	}
	b = append(b, sign)
	from := len(b)
	b = append(b, byte(128+len(text)-int(v.Scale)))
	end := len(text)
	for text[end-1] == '0' {
		end--
	}
	b = append(append(b, text[:end]...), 0)
	if sign == 1 {
		for i := from; i < len(b); i++ {
			b[i] = ^b[i]
		}
	}
	return b
}

// floorDecimal returns the largest multiple of
// 10^-scale that is not above d, and whether it equals d.
func floorDecimal(d store.Value, scale int) (store.Value, bool) {
	if int(d.Scale) <= scale {
		return d.Rescale(scale), true
	}
	unit := new(big.Int).Exp(big.NewInt(10), big.NewInt(int64(int(d.Scale)-scale)), nil)
	q, m := new(big.Int).DivMod(d.Unscaled(), unit, new(big.Int))
	return store.DecimalValue(q, scale), m.Sign() == 0
}
