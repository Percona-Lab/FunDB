package sql

import (
	"cmp"
	"math"
	"math/big"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/geo"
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
	truth   bool            // an Int that is TRUE or FALSE
	short   bool            // a Float with the precision of a FLOAT column
	coll    store.Collation // String
	firm    firmness
	shape   geo.Type // of a geometry, whose width is store.GeometryType
	fill    int      // zeros are shown up to this width (ZEROFILL)
	json    jsonness // of a text, in MariaDB
}

// firmness tells whose collation wins when two texts are compared.
type firmness uint8

const (
	pliable  firmness = iota // literals and what is computed from them
	implicit                 // columns
	explicit                 // COLLATE
)

func columnType(c *store.Column) typ {
	t := typ{kind: store.Int, length: c.Length, scale: c.Scale, notNull: c.NotNull}
	switch {
	case c.Type.IsText():
		t.kind, t.coll, t.firm = store.String, c.Collation, implicit
		if c.Binary {
			t.kind, t.width = store.Bytes, c.Type
		}
	case c.Type == store.EnumType:
		t.kind, t.coll, t.firm = store.Enum, c.Collation, implicit
		for _, m := range c.Members {
			t.length = max(t.length, utf8.RuneCountInString(m))
		}
	case c.Type == store.SetType:
		t.kind, t.coll, t.firm = store.Set, c.Collation, implicit
		t.length = utf8.RuneCountInString(strings.Join(c.Members, ","))
	case c.Type == store.TimeType:
		t.kind = store.Time
	case c.Type == store.JSONType:
		t.kind = store.JSON
	case c.Type == store.GeometryType:
		t = geometryOf(c.Shape)
		t.notNull = c.NotNull
	case c.Type == store.VectorType:
		v := vectorOf(c.Length)
		v.notNull = c.NotNull
		return v
	case c.Type == store.DecimalType:
		t.kind = store.Decimal
	case c.Type == store.DateType:
		t.kind = store.Date
	case c.Type.IsTime():
		if t.kind = store.Datetime; c.Type == store.TimestampType {
			t.width = c.Type
		}
	case c.Type.IsFloat():
		t.kind, t.short = store.Float, c.Type == store.FloatType
	case c.Type.IsAddress():
		kind, _, _ := c.Type.AddressKind()
		return addressType(kind, c.NotNull)
	case c.Unsigned:
		t.kind = store.Uint
	}
	if c.Type.IsInteger() {
		t.width = c.Type
	}
	if c.Type == store.YearType {
		t.fill = 4
	} else if c.ZeroFill {
		t.fill = c.Display
	}
	return t
}

func typeOf(v store.Value) typ {
	t := typ{kind: v.K, scale: int(v.Scale), notNull: !v.IsNull()}
	switch v.K {
	case store.UUID, store.Inet6, store.Inet4:
		return addressType(v.K, true)
	case store.String:
		t.length, t.scale, t.coll = len(v.S), 0, v.Collation()
	case store.Bytes:
		t.length, t.scale = len(v.S), 0
	case store.Decimal:
		t.length = max(v.Digits(), t.scale)
	case store.Int, store.Uint:
		t.length = len(strings.TrimLeft(v.String(), "-"))
		if t.length >= 10 {
			t.width = store.BigInt
		}
	}
	return t
}

// digits returns how many an integer may have.
func (t typ) digits() int {
	if t.length > 0 && t.width != store.BitType {
		return min(t.length, 20)
	}
	switch t.width {
	case store.TinyInt, store.YearType:
		return 3
	case store.SmallInt:
		return 5
	case store.MediumInt:
		return 8
	case store.IntType:
		return 10
	case store.BigInt:
		if t.kind == store.Int {
			return 19
		}
		return 20
	}
	if t.truth {
		return 1
	}
	return 20
}

// chars returns how long the text of a value may be.
func (t typ) chars() int {
	n := t.length
	switch t.kind {
	case store.Int:
		n = t.digits() + 1
		if t.truth {
			n = 1
		}
	case store.Uint:
		n = t.digits()
	case store.Decimal:
		if n++; t.scale > 0 {
			n++
		}
	case store.Float:
		n = 23
	case store.Datetime:
		if n = 19; t.scale > 0 {
			n += 1 + t.scale
		}
	case store.Date:
		n = 10
	case store.Time:
		if n = 10; t.scale > 0 {
			n += 1 + t.scale
		}
	case store.JSON:
		n = math.MaxUint32 / 4
	}
	return n
}

// integerWidth returns the type of a column for an integer.
func (t typ) integerWidth() store.ColumnType {
	if t.width != "" {
		return t.width
	}
	if n := t.digits(); n <= 10 || n == 11 && t.kind == store.Uint {
		return store.IntType
	}
	return store.BigInt
}

func (t typ) isTime() bool { return t.kind == store.Datetime || t.kind == store.Date }

// comparesAsText reports whether values of type t have a collation.
func (t typ) comparesAsText() bool { return t.kind == store.String || t.isList() }

func (t typ) isText() bool { return t.kind == store.String || t.kind == store.Bytes }

// isList reports whether t is an ENUM or SET, which act as text or as numbers.
func (t typ) isList() bool { return t.kind == store.Enum || t.kind == store.Set }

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
	if a.isAddress() || b.isAddress() {
		return mergedAddress(a, b)
	}
	for _, t := range []*typ{&a, &b} {
		if t.isList() {
			t.kind = store.String
		}
	}
	r := typ{kind: a.kind, scale: max(a.scale, b.scale), length: max(a.length, b.length), notNull: a.notNull && b.notNull}
	r.coll, r.firm, _ = mixed(a, b)
	if a.width == b.width {
		r.width = a.width
	} else if a.kind == b.kind && a.isInteger() && (a.width != "" && b.width != "" || a.width == store.BigInt || b.width == store.BigInt) && a.width != store.BitType && b.width != store.BitType {
		order := []store.ColumnType{store.YearType, store.TinyInt, store.SmallInt, store.MediumInt, store.IntType, store.BigInt}
		r.width = order[max(slices.Index(order, a.integerWidth()), slices.Index(order, b.integerWidth()), 0)]
	}
	r.json = min(a.json, b.json)
	if r.short = a.short && b.short; a.shape == b.shape {
		r.shape = a.shape
	}
	if a.kind == store.Float || b.kind == store.Float {
		r.scale = fixedScale(a, b)
	}
	if a.isInteger() && b.isInteger() {
		r.length = max(a.digits(), b.digits())
	}
	switch {
	case a.kind == b.kind:
	case a.kind == store.JSON || b.kind == store.JSON:
		r.kind, r.length = store.String, math.MaxUint16
	case a.isInteger() && b.isInteger():
		r.kind = store.Decimal // holds both signed and unsigned values
	case a.isTime() && b.isTime(), a.isTime() && b.kind == store.Time, a.kind == store.Time && b.isTime():
		r.kind = store.Datetime
	case a.kind == store.Bytes || b.kind == store.Bytes:
		r.kind, r.length = store.Bytes, max(a.chars(), b.chars())
	case a.kind == store.String || b.kind == store.String || a.isTime() || b.isTime() || a.kind == store.Time || b.kind == store.Time:
		r.kind, r.length = store.String, max(a.chars(), b.chars())
	case a.kind == store.Float || b.kind == store.Float:
		r.kind = store.Float
	default:
		r.kind = store.Decimal
	}
	return r
}

// mixed returns the collation for a result of or comparison between a and b. It
// is not ok if they disagree with the same right.
func mixed(a, b typ) (c store.Collation, firm firmness, ok bool) {
	switch {
	case !b.comparesAsText() || a.comparesAsText() && a.firm > b.firm:
		return a.coll, a.firm, true
	case !a.comparesAsText() || b.firm > a.firm:
		return b.coll, b.firm, true
	case a.coll == b.coll || a.coll.ByCode() && !b.coll.ByCode():
		return a.coll, a.firm, true
	case b.coll.ByCode() && !a.coll.ByCode():
		return b.coll, b.firm, true
	case a.firm == pliable:
		return max(a.coll, b.coll), pliable, true
	}
	return a.coll, a.firm, false
}

// aligned gives two texts that are compared the same collation.
func aligned(op string, l, r *expr) (*expr, *expr, error) {
	if !l.comparesAsText() || !r.comparesAsText() || l.coll == r.coll {
		return l, r, nil
	}
	c, _, ok := mixed(l.typ, r.typ)
	if !ok {
		names := [...]string{pliable: "COERCIBLE", implicit: "IMPLICIT", explicit: "EXPLICIT"}
		return nil, nil, mysql.NewDefaultError(mysql.ER_CANT_AGGREGATE_2COLLATIONS, l.coll.String(), names[l.firm], r.coll.String(), names[r.firm], op)
	}
	return recollated(l, c), recollated(r, c), nil
}

// recollated returns e with another collation.
func recollated(e *expr, c store.Collation) *expr {
	if e.coll == c {
		return e
	}
	out := *e
	out.coll, out.src = c, -1 // the index on a column is of no use now
	out.eval = func(env *env) (store.Value, error) {
		v, err := e.eval(env)
		if v.K == store.String {
			v = v.Collated(c)
		}
		return v, err
	}
	return &out
}

// textOf returns the type of text made from args.
func textOf(args []*expr) typ {
	t := typ{kind: store.String}
	for _, a := range args {
		if a.kind == store.Bytes {
			return typ{kind: store.Bytes}
		}
		from := a.typ
		if a.kind == store.JSON {
			from = typ{kind: store.String, coll: store.BinaryPad, firm: implicit}
		}
		t.coll, t.firm, _ = mixed(t, from)
	}
	return t
}

// coerce converts a computed value to the static type announced to the client.
// A decimal may have fewer digits than announced: MySQL returns 0, not 0.0, for
// CASE WHEN ... THEN 0 ELSE 1.5 END.
func (t typ) coerce(v store.Value) store.Value {
	if v.K == t.kind && (v.K != store.Decimal || int(v.Scale) <= t.scale) || v.IsNull() {
		switch v.K {
		case store.String:
			v = v.Collated(t.coll)
		case store.Datetime:
			v.Scale = max(v.Scale, uint8(t.scale))
		}
		return v
	}
	switch t.kind {
	case store.Decimal:
		if d, ok := toNumber(v).ToDecimal(); ok {
			return d.Rescale(min(t.scale, int(d.Scale)))
		}
	case store.Float:
		return store.FloatValue(v.Float())
	case store.Datetime:
		if v.K == store.Time {
			return today(v, time.Now().UTC(), t.scale)
		}
		if v.K == store.Date {
			v.K, v.Scale = store.Datetime, uint8(t.scale)
		}
	case store.String:
		return store.StringValue(v.String()).Collated(t.coll)
	case store.Bytes:
		return store.BytesValue(v.String())
	case store.UUID, store.Inet6, store.Inet4:
		v, _ = toAddress(t.kind, v)
		return v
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

// today returns a time of the day of now.
func today(v store.Value, now time.Time, scale int) store.Value {
	y, m, d := now.Date()
	return store.DatetimeValue(time.Date(y, m, d, 0, 0, 0, 0, time.UTC).Add(time.Duration(v.Int())*time.Microsecond), scale)
}

// give is pass for a value that a function picks from its arguments.
func (t typ) give(e *env, v store.Value) store.Value {
	if t.kind == store.Datetime && v.K == store.Time {
		return today(v, e.clock(), t.scale)
	}
	return t.pass(v)
}

// pass is coerce for values that go on into other functions, for which the
// digits that a quotient has beyond its type still count.
func (t typ) pass(v store.Value) store.Value {
	if v.K == store.Decimal && t.kind == store.Decimal {
		return v
	}
	return t.coerce(v)
}

func textNumber(v store.Value) float64 {
	if v.K == store.String && v.N == extractedMark {
		return documentNumber(v.S).Float()
	}
	return v.Float()
}

// toNumber turns text into a number, exact if it has no exponent.
func toNumber(v store.Value) store.Value {
	switch v.K {
	case store.UUID, store.Inet6, store.Inet4:
		return store.IntValue(0)
	case store.Enum, store.Set:
		return store.UintValue(v.N)
	case store.Time:
		if n := v.ClockNumber(); n.Scale > 0 {
			return n
		} else {
			return store.IntValue(n.Int())
		}
	case store.JSON:
		if n, ok := jsonNumber(v); ok {
			return n
		}
		return store.FloatValue(0)
	case store.String, store.Bytes:
		if v.K == store.Bytes && v.Scale == 1 {
			return store.UintValue(v.Number())
		}
		if v.K == store.String && v.N == extractedMark {
			return documentNumber(v.S)
		}
		if d, ok := store.ParseDecimal(v.S); ok {
			return d
		}
		return store.FloatValue(v.Float())
	case store.Date, store.Datetime: // 20261228 or 20261228170500
		n, f := int64(0), v.Fields()
		for _, x := range f[:6] {
			n = n*100 + int64(x)
		}
		if v.K == store.Datetime && v.Scale > 0 {
			d := new(big.Int).Mul(big.NewInt(n), big.NewInt(1e6))
			return store.DecimalValue(d.Add(d, big.NewInt(int64(f[6]))), 6).Rescale(int(v.Scale))
		}
		if v.K == store.Date {
			n /= 1000000
		}
		return store.IntValue(n)
	}
	return v
}

// compare orders two values that are not NULL by MySQL's comparison rules.
func compare(a, b store.Value) (int, error) {
	if a.K >= store.Time || b.K >= store.Time {
		if c, done, err := compareSpecial(&a, &b); done {
			return c, err
		}
	}
	switch {
	case a.IsInteger() && b.IsInteger():
		return store.CompareInt(a, b), nil
	case a.K == store.String && b.K == store.String:
		return store.CompareText(a.S, b.S, max(a.Collation(), b.Collation())), nil
	case a.IsText() && b.IsText():
		return cmp.Compare(a.S, b.S), nil
	case a.IsTime() || b.IsTime():
		for _, v := range []*store.Value{&a, &b} {
			if v.IsText() {
				d, ok := store.ParseDatetime(v.S, 6)
				if !ok {
					return 0, mysql.NewError(mysql.ER_WRONG_VALUE, "Incorrect DATETIME value: '"+printable(v.S)+"'")
				}
				*v = d
			}
		}
		if a.IsTime() && b.IsTime() {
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

// compareSpecial compares values of which one is a TIME, ENUM, SET or JSON. If
// it is not done, a and b have become ordinary values to compare.
func compareSpecial(a, b *store.Value) (c int, done bool, err error) {
	if a.IsAddress() || b.IsAddress() {
		if a.K == b.K {
			return cmp.Compare(a.S, b.S), true, nil
		}
		for _, v := range []*store.Value{a, b} { // the types were not known before
			if v.IsAddress() {
				*v = store.StringValue(v.String())
			}
		}
	}
	if a.K == store.JSON || b.K == store.JSON {
		x, err := jsonOf(*a)
		if err != nil {
			return 0, true, err
		}
		y, err := jsonOf(*b)
		if err != nil {
			return 0, true, err
		}
		return compareJSON(x, y), true, nil
	}
	for _, v := range [][2]*store.Value{{a, b}, {b, a}} {
		if v[0].K == store.Enum || v[0].K == store.Set {
			if other := v[1].K; other == store.String || other == store.Bytes || other == store.Enum || other == store.Set {
				coll := store.IgnoreCase
				if other == store.String {
					coll = v[1].Collation()
				}
				*v[0] = store.StringValue(v[0].S).Collated(coll)
			} else {
				*v[0] = store.UintValue(v[0].N)
			}
		}
	}
	if a.K != store.Time && b.K != store.Time {
		return 0, false, nil
	}
	for _, v := range []*store.Value{a, b} {
		if v.IsText() {
			if t, _, ok := store.ParseTime(v.S, 6); ok {
				*v = t
			}
		} else if v.K == store.Datetime && a.K == store.Time != (b.K == store.Time) {
			*v = v.TimeOfDay()
		}
	}
	if a.K == store.Time && b.K == store.Time {
		return cmp.Compare(a.Int(), b.Int()), true, nil
	}
	return 0, false, nil
}

func truth(v store.Value) bool {
	switch v.K {
	case store.JSON: // whatever is not the number 0
		doc, err := jsonOf(v)
		return err != nil || compareJSON(doc, int64(0)) != 0
	case store.Int, store.Uint:
		return v.N != 0
	case store.UUID, store.Inet6, store.Inet4:
		return strings.Trim(v.S, "\x00") != ""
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
	scales := [2]int{a.scale, b.scale}
	for i, t := range []*typ{&a, &b} {
		switch t.kind {
		case store.Datetime, store.Date:
			if *t = (typ{kind: store.Int, notNull: t.notNull}); scales[i] > 0 {
				*t = typ{kind: store.Decimal, scale: scales[i], length: 14 + scales[i], notNull: t.notNull}
			}
		case store.Time:
			if *t = (typ{kind: store.Int, notNull: t.notNull}); scales[i] > 0 {
				*t = typ{kind: store.Decimal, scale: scales[i], length: 7 + scales[i], notNull: t.notNull}
			}
		case store.String, store.Bytes, store.Enum, store.Set, store.JSON, store.UUID, store.Inet6, store.Inet4:
			t.kind = store.Float
		}
	}
	switch {
	case a.kind == store.Null, b.kind == store.Null, a.kind == store.Float, b.kind == store.Float:
		r.kind = store.Float
		if r.scale = fixedScale(a, b); op == '/' && r.scale > 0 {
			r.scale = min(r.scale+4, store.MaxDecimalScale)
		}
	case a.isInteger() && b.isInteger() && op != '/':
		r.kind = store.Int
		if op == '%' {
			r.kind = a.kind
		} else if a.kind == store.Uint || b.kind == store.Uint {
			r.kind = store.Uint
		}
		switch x, y := a.digits(), b.digits(); op {
		case '*':
			r.length = min(x+y, 20)
		case '%':
			r.length = max(x, y)
		default:
			r.length = min(max(x, y)+1, 20)
		}
	default:
		r.kind = store.Decimal
		x, y := a.length, b.length
		if a.isInteger() {
			x, a.scale = a.digits(), 0
		}
		if b.isInteger() {
			y, b.scale = b.digits(), 0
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

// maxComputedDigits is how many digits a DECIMAL may have before it is stored.
const maxComputedDigits = 81

// arithmetic computes a op b.
func arithmetic(op byte, a, b store.Value) (store.Value, error) {
	null := store.Value{}
	if a.IsNull() || b.IsNull() {
		return null, nil
	}
	if a.IsText() {
		a = store.FloatValue(textNumber(a))
	}
	if b.IsText() {
		b = store.FloatValue(textNumber(b))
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
	if d.S != "" && d.Digits() > maxComputedDigits {
		// Digits beyond those that count do not matter.
		if d.Scale > store.MaxDecimalScale {
			d = d.Rescale(store.MaxDecimalScale)
		}
	}
	if d.S != "" && d.Digits() > maxComputedDigits {
		return null, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "DECIMAL", "expression")
	}
	return d, nil
}

// integerDivision computes a DIV b.
func integerDivision(a, b store.Value) (store.Value, error) {
	x, ok1 := toNumber(a).ToDecimal()
	y, ok2 := toNumber(b).ToDecimal()
	if !ok1 || !ok2 || y.Unscaled().Sign() == 0 {
		return store.Value{}, nil
	}
	s := int(max(x.Scale, y.Scale))
	q := new(big.Int).Quo(x.Rescale(s).Unscaled(), y.Rescale(s).Unscaled())
	switch {
	case (a.K == store.Uint || b.K == store.Uint) && q.IsUint64():
		return store.UintValue(q.Uint64()), nil
	case a.K != store.Uint && b.K != store.Uint && q.IsInt64():
		return store.IntValue(q.Int64()), nil
	}
	return store.Value{}, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "BIGINT", "expression")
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
	case store.JSON:
		b = appendJSONWeight(append(b, 1), v)
	case store.String:
		b = append(b, 1)
		if c := v.Collation(); c.ByCode() {
			if c == store.BinaryPad {
				v.S = strings.TrimRight(v.S, " ")
			}
			b = appendByteWeight(b, v.S)
			break
		}
		text := len(b)
		b = store.AppendWeight(b, v.S, v.Collation())
		// Weights are 16 bits and never zero, so a zero weight ends the text.
		if (len(b)-text)%2 != 0 {
			panic("odd collation weight")
		}
		b = append(b, 0, 0)
	case store.Bytes:
		b = appendByteWeight(append(b, 1), v.S)
	case store.UUID, store.Inet6, store.Inet4: // which all have the same length
		b = append(append(b, 1), v.S...)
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
		if (v.K == store.Int || v.K == store.Time) && v.Int() < 0 {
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

func appendByteWeight(b []byte, s string) []byte {
	for i := range len(s) {
		if b = append(b, s[i]); s[i] == 0 {
			b = append(b, 0xff)
		}
	}
	return append(b, 0, 0)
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

// roundDecimal cuts d to the given digits after the point, or before it if
// places is negative, and rounds the last one if round is set.
func roundDecimal(d store.Value, places int, round bool) store.Value {
	drop := int(d.Scale) - places
	if drop <= 0 {
		return d
	}
	unit := new(big.Int).Exp(big.NewInt(10), big.NewInt(int64(drop)), nil)
	q, r := new(big.Int).QuoRem(d.Unscaled(), unit, new(big.Int))
	if round && r.Lsh(r, 1).CmpAbs(unit) >= 0 {
		q.Add(q, big.NewInt(int64(r.Sign())))
	}
	if places < 0 {
		q.Mul(q, new(big.Int).Exp(big.NewInt(10), big.NewInt(int64(-places)), nil))
	}
	return store.DecimalValue(q, max(places, 0))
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

// whole returns the integer n as a value of the numeric type t.
func (t typ) whole(n int64) store.Value {
	v := store.IntValue(n)
	if t.kind == store.Decimal {
		d, _ := v.ToDecimal()
		return d.Rescale(t.scale)
	}
	return v
}

// fixedScale returns how many decimals a FLOAT or DOUBLE computed from a and b
// always has. That is only the case for columns with a fixed number of decimals,
// like FLOAT(7,2), and what is computed from them.
func fixedScale(a, b typ) int {
	for _, t := range []typ{a, b} {
		if !t.isInteger() && t.kind != store.Decimal && (t.kind != store.Float || t.scale == 0) {
			return 0
		}
	}
	return max(a.scale, b.scale)
}
