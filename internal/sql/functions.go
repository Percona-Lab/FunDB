package sql

import (
	"cmp"
	"crypto/md5"
	"crypto/sha1"
	"crypto/sha256"
	"crypto/sha512"
	"encoding/hex"
	"fmt"
	"hash/crc32"
	"math"
	"math/rand/v2"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"time"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"
	"golang.org/x/text/encoding/charmap"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// function is one that needs only its arguments' values.
type function struct {
	low, high int // number of arguments
	compile   func(args []*expr) *expr
}

type values = []store.Value

// textFunction returns text, or NULL if an argument is NULL.
func textFunction(low, high int, f func(a []store.Value) string) function {
	return growing(low, high, nil, f)
}

// growing is for functions whose result can be much longer than their arguments;
// size tells how long it will be.
func growing(low, high int, size func(a []store.Value) int64, f func(a []store.Value) string) function {
	return function{low, high, func(args []*expr) *expr {
		t := textOf(args)
		t.notNull = true
		for _, a := range args {
			t.length += a.chars()
			t.notNull = t.notNull && a.notNull
		}
		var out *expr
		out = applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
			if size != nil && size(a) > MaxAllowedPacket {
				return e.tooLong(out.called), nil
			}
			return store.StringValue(f(a)), nil
		})
		return out
	}}
}

// caseFunction leaves binary strings as they are.
func caseFunction(change func(string) string) function {
	f := textFunction(1, 1, func(a []store.Value) string { return change(a[0].String()) })
	return function{1, 1, func(args []*expr) *expr {
		if args[0].kind == store.Bytes {
			return textFunction(1, 1, func(a []store.Value) string { return a[0].S }).compile(args)
		}
		return f.compile(args)
	}}
}

// byByte makes a function of characters one of bytes if a text argument is a
// binary string: every byte becomes a character for a while.
func byByte(f function) function {
	return function{f.low, f.high, func(args []*expr) *expr {
		if args = textual(args, 0); !slices.ContainsFunc(args, isBytes) {
			return f.compile(args)
		}
		wide := make([]*expr, len(args))
		for i, a := range args {
			if wide[i] = a; a.isText() {
				t := a.typ
				t.kind = store.String
				wide[i] = apply(t, true, []*expr{a}, func(v []store.Value) (store.Value, error) {
					r := make([]rune, 0, len(v[0].S))
					for _, b := range []byte(v[0].String()) {
						r = append(r, rune(b))
					}
					return store.StringValue(string(r)).Collated(store.Binary), nil
				})
			}
		}
		out := f.compile(wide)
		if out.kind != store.String {
			return out
		}
		t := out.typ
		t.kind = store.Bytes
		return apply(t, true, []*expr{out}, func(v []store.Value) (store.Value, error) {
			var b []byte
			for _, r := range v[0].S {
				b = append(b, byte(r))
			}
			return store.BytesValue(string(b)), nil
		})
	}}
}

func isBytes(e *expr) bool { return e.kind == store.Bytes }

// asciiFunction returns text that does not consist of its arguments' texts.
func asciiFunction(low, high, length int, f func(a []store.Value) string) function {
	return nullable(low, high, typ{kind: store.String, length: length}, func(a []store.Value) store.Value { return store.StringValue(f(a)) })
}

// nullableText is textFunction for functions that can also return NULL.
func nullableText(low, high int, f func(a []store.Value) store.Value) function {
	return function{low, high, func(args []*expr) *expr {
		t := textOf(args)
		t.length = 1 << 16
		return apply(t, true, args, func(a []store.Value) (store.Value, error) { return f(a), nil })
	}}
}

// collating is for functions that compare texts by the collation of their
// arguments.
func collating(low, high int, f func(a []store.Value, c store.Collation) int64) function {
	return searching(low, high, 0, f)
}

// searching is collating for functions that look for other texts in argument
// number main, whose kind and collation count then.
func searching(low, high, main int, f func(a []store.Value, c store.Collation) int64) function {
	return function{low, high, func(args []*expr) *expr {
		args = textual(args, main)
		t := textOf(args)
		if t.kind == store.Bytes {
			t.coll = store.Binary
		}
		return counting(args, func(a []store.Value) (store.Value, error) { return store.IntValue(f(a, t.coll)), nil })
	}}
}

// textual replaces byte strings among args that are constants with texts if
// argument number main is one.
func textual(args []*expr, main int) []*expr {
	if args[main].kind != store.String {
		return args
	}
	args = slices.Clone(args)
	for i, a := range args {
		if a.kind == store.Bytes && a.known != nil && utf8.ValidString(a.known.S) {
			args[i] = constant(store.StringValue(a.known.S).Collated(args[main].coll))
		}
	}
	return args
}

// nullable is for functions with a result of type t that may be NULL.
func nullable(low, high int, t typ, f func(a []store.Value) store.Value) function {
	return function{low, high, func(args []*expr) *expr {
		return apply(t, true, args, func(a []store.Value) (store.Value, error) { return f(a), nil })
	}}
}

func number(low, high int, f func(a []store.Value) int64) function {
	return nullable(low, high, typ{kind: store.Int}, func(a []store.Value) store.Value { return store.IntValue(f(a)) })
}

func float(low, high int, f func(a []store.Value) float64) function {
	return function{low, high, func(args []*expr) *expr {
		return apply(typ{kind: store.Float}, true, args, func(a []store.Value) (store.Value, error) {
			x := f(a)
			if math.IsInf(x, 0) {
				return store.Value{}, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "DOUBLE", "expression")
			}
			if math.IsNaN(x) {
				return store.Value{}, nil
			}
			return store.FloatValue(x), nil
		})
	}}
}

// logarithm is for functions that are not defined for numbers up to zero.
func logarithm(high int, f func(a []store.Value) float64) function {
	return function{1, high, func(args []*expr) *expr {
		return applyIn(typ{kind: store.Float}, true, args, func(e *env, a []store.Value) (store.Value, error) {
			for _, v := range a {
				if v.Float() <= 0 {
					return store.Value{}, e.undefined(errLogarithm)
				}
			}
			x := f(a)
			if math.IsInf(x, 0) || math.IsNaN(x) {
				return store.Value{}, nil
			}
			return store.FloatValue(x), nil
		})
	}}
}

const many = math.MaxInt

var functions map[string]function

// otherFunctions are those that scope.function and special know by name.
var otherFunctions = strings.Fields("version database schema user current_user session_user system_user connection_id last_insert_id found_rows row_count " +
	"now current_timestamp localtime localtimestamp utc_timestamp coalesce ifnull if nullif abs pow power mod round truncate floor ceil ceiling concat " +
	"length octet_length char_length character_length trim rand uuid date_add date_sub adddate subdate timestampadd timestampdiff extract unix_timestamp " +
	"curtime current_time utc_time uuid_short sysdate char_func grouping curdate current_date utc_date cast_as_uuid cast_as_inet6 cast_as_inet4")

// shortID is the last result of UUID_SHORT(): a random number for the server,
// when it started and a counter, as in MySQL.
var shortID atomic.Uint64

func init() {
	shortID.Store(rand.Uint64N(256)<<56 | uint64(time.Now().Unix())&(1<<32-1)<<24)
}

// isFunction reports whether FunDB has a built-in function of that name.
func isFunction(name string) bool {
	_, known := functions[name]
	if _, more := mariaJSON[name]; more {
		known = true
	}
	_, ofVectors := vectorFunctions[name]
	_, ofScripts := scriptFunctions[name]
	return known || ofVectors || ofScripts || isGeoFunction(name) || strings.Contains(name, "literal") || slices.Contains(otherFunctions, name)
}

// onlyInMariaDB tells whether a built-in function does not exist in the MySQL modes, where a
// stored one can have its name.
func onlyInMariaDB(name string) bool {
	_, known := functions[name]
	_, more := mariaJSON[name]
	return more && !known && !slices.Contains(otherFunctions, name)
}

func init() { // the table refers to functions that refer to it
	functions = map[string]function{
		"lower": caseFunction(strings.ToLower),
		"upper": caseFunction(strings.ToUpper),
		"ltrim": textFunction(1, 1, func(a values) string { return strings.TrimLeft(a[0].String(), " ") }),
		"rtrim": textFunction(1, 1, func(a values) string { return strings.TrimRight(a[0].String(), " ") }),
		"trim":  textFunction(1, 2, func(a values) string { return trim(a, ast.TrimBoth) }),
		"left":  textFunction(2, 2, func(a values) string { return substring(a[0].String(), 1, whole(a[1])) }),
		"right": textFunction(2, 2, func(a values) string {
			s, n := a[0].String(), whole(a[1])
			if n >= int64(utf8.RuneCountInString(s)) {
				return s
			}
			return substring(s, -n, n)
		}),
		"substring": textFunction(2, 3, func(a values) string {
			n := int64(math.MaxInt64)
			if len(a) == 3 {
				n = whole(a[2])
			}
			return substring(a[0].String(), whole(a[1]), n)
		}),
		"substring_index": textFunction(3, 3, func(a values) string {
			return substringIndex(a[0].String(), a[1].String(), whole(a[2]))
		}),
		"replace": growing(3, 3, func(a values) int64 {
			s, from, to := a[0].String(), a[1].String(), a[2].String()
			if from == "" || len(to) <= len(from) {
				return 0
			}
			return int64(len(s)) + int64(strings.Count(s, from))*int64(len(to)-len(from))
		}, func(a values) string {
			if a[1].String() == "" {
				return a[0].String()
			}
			return strings.ReplaceAll(a[0].String(), a[1].String(), a[2].String())
		}),
		"reverse": textFunction(1, 1, func(a values) string {
			r := []rune(a[0].String())
			slices.Reverse(r)
			return string(r)
		}),
		"repeat": nullableText(2, 2, func(a values) store.Value {
			s, n := a[0].String(), max(whole(a[1]), 0)
			if n > MaxAllowedPacket || int64(len(s))*n > MaxAllowedPacket {
				return store.Value{}
			}
			return store.StringValue(strings.Repeat(s, int(n)))
		}),
		"lpad": nullableText(3, 3, func(a values) store.Value { return pad(a, true) }),
		"rpad": nullableText(3, 3, func(a values) store.Value { return pad(a, false) }),
		"md5": asciiFunction(1, 1, 32, func(a values) string {
			h := md5.Sum([]byte(a[0].String()))
			return hex.EncodeToString(h[:])
		}),
		"sha1": asciiFunction(1, 1, 40, func(a values) string {
			h := sha1.Sum([]byte(a[0].String()))
			return hex.EncodeToString(h[:])
		}),
		"sha2": nullable(2, 2, typ{kind: store.String, length: 128}, sha2),
		"hex": textLike(func(a values) string {
			if k := a[0].K; !a[0].IsInteger() && k != store.Decimal && k != store.Float {
				return strings.ToUpper(hex.EncodeToString([]byte(a[0].String())))
			}
			return strings.ToUpper(strconv.FormatUint(bits(a[0]), 16))
		}),
		"format": {2, 3, func(args []*expr) *expr {
			t := typ{kind: store.String, length: 64}
			return applyIn(t, false, args, func(e *env, a values) (store.Value, error) {
				if a[0].IsNull() || a[1].IsNull() {
					return store.Value{}, nil
				}
				var style numberStyle
				if len(a) > 2 {
					var known bool
					if style, known = styleOf(a[2].String()); (!known || a[2].IsNull()) && e.execution != nil {
						name := a[2].String()
						if a[2].IsNull() {
							name = "NULL"
						}
						e.warn("Warning", 1649, "Unknown locale: '"+name+"'")
					}
				}
				return store.StringValue(style.format(a[0], whole(a[1]))), nil
			})
		}},

		"crc32": number(1, 1, func(a values) int64 { return int64(crc32.ChecksumIEEE([]byte(a[0].String()))) }),
		"ascii": number(1, 1, func(a values) int64 {
			if s := a[0].String(); s != "" {
				return int64(s[0])
			}
			return 0
		}),
		"sign": number(1, 1, func(a values) int64 {
			switch f := toNumber(a[0]).Float(); {
			case f > 0:
				return 1
			case f < 0:
				return -1
			}
			return 0
		}),
		"instr": collating(2, 2, func(a values, c store.Collation) int64 { return locate(a[0].String(), a[1].String(), 1, c) }),
		"locate": searching(2, 3, 1, func(a values, c store.Collation) int64 {
			from := int64(1)
			if len(a) == 3 {
				from = whole(a[2])
			}
			return locate(a[1].String(), a[0].String(), from, c)
		}),
		"find_in_set": collating(2, 2, func(a values, c store.Collation) int64 {
			if a[1].String() == "" {
				return 0
			}
			for i, s := range strings.Split(a[1].String(), ",") {
				if store.CompareText(s, a[0].String(), c) == 0 {
					return int64(i + 1)
				}
			}
			return 0
		}),
		"strcmp": collating(2, 2, func(a values, c store.Collation) int64 {
			return int64(store.CompareText(a[0].String(), a[1].String(), c))
		}),

		"sqrt": float(1, 1, func(a values) float64 { return math.Sqrt(a[0].Float()) }),
		"exp":  float(1, 1, func(a values) float64 { return math.Exp(a[0].Float()) }),
		"ln":   logarithm(1, func(a values) float64 { return ln(a[0].Float()).hi }),
		"log": logarithm(2, func(a values) float64 {
			if len(a) == 2 {
				return ln(a[1].Float()).hi / ln(a[0].Float()).hi
			}
			return ln(a[0].Float()).hi
		}),
		"log2": logarithm(1, func(a values) float64 {
			return ln(a[0].Float()).times(wide{1.4426950408889634, 2.0355273740931033e-17}).hi
		}),
		"log10": logarithm(1, func(a values) float64 {
			return ln(a[0].Float()).times(wide{0.4342944819032518, 1.098319650216765e-17}).hi
		}),
		"radians": float(1, 1, func(a values) float64 { return a[0].Float() * math.Pi / 180 }),
		"degrees": float(1, 1, func(a values) float64 { return a[0].Float() * 180 / math.Pi }),
		"sin":     float(1, 1, func(a values) float64 { return math.Sin(a[0].Float()) }),
		"cos":     float(1, 1, func(a values) float64 { return math.Cos(a[0].Float()) }),
		"acos":    float(1, 1, func(a values) float64 { return math.Acos(a[0].Float()) }),
		"asin":    float(1, 1, func(a values) float64 { return math.Asin(a[0].Float()) }),
		"pi":      nullable(0, 0, typ{kind: store.Float, length: 8, scale: 6, notNull: true}, func(values) store.Value { return store.FloatValue(math.Pi) }),

		"isnull": {1, 1, func(args []*expr) *expr {
			return predicate(args, true, func(a []store.Value) (store.Value, error) { return boolean(a[0].IsNull()), nil })
		}},
		"concat_ws": {2, many, concatWS},
		"field":     {2, many, field},
		"elt":       {2, many, elt},
		"unhex": nullable(1, 1, typ{kind: store.Bytes, length: 64}, func(a values) store.Value {
			s := a[0].String()
			if len(s)%2 != 0 {
				s = "0" + s
			}
			if b, err := hex.DecodeString(s); err == nil {
				return store.BytesValue(string(b))
			}
			return store.Value{}
		}),
		"greatest": {2, many, func(args []*expr) *expr { return extreme(args, opcode.GT) }},
		"least":    {2, many, func(args []*expr) *expr { return extreme(args, opcode.LT) }},
		// The result is utf8mb4 too, but without the characters that the other set lacks.
		"convert": {2, 2, func(args []*expr) *expr { return inCharset(characters(args[0]), args[1]) }},
	}
	defineClockFunctions()
	defineTextFunctions()
	for _, table := range []map[string]function{timeFunctions, clockFunctions, textFunctions, nameLockFunctions, gtidFunctions} {
		for name, f := range table {
			functions[name] = f
		}
	}
	for _, name := range []string{"left", "right", "substring", "reverse", "lpad", "rpad", "instr", "locate"} {
		functions[name] = byByte(functions[name])
	}
	for alias, name := range map[string]string{"lcase": "lower", "ucase": "upper", "substr": "substring", "mid": "substring",
		"sha": "sha1", "position": "locate", "day": "dayofmonth"} {
		functions[alias] = functions[name]
	}
}

// inCharset replaces what a character set does not have by question marks, as CONVERT(e USING
// set) does. The result still is utf8mb4.
func inCharset(e, set *expr) *expr {
	if set.known != nil && strings.EqualFold(set.known.String(), "binary") {
		return asBinary(e)
	}
	if e = asText(e); set.known == nil {
		return e
	}
	var has func(rune) bool
	switch name := strings.ToLower(set.known.String()); name {
	case "ascii":
		has = func(r rune) bool { return r < utf8.RuneSelf }
	case "utf8", "utf8mb3", "ucs2":
		has = func(r rune) bool { return r <= 0xffff }
	default:
		to := encodings[name]
		if to == nil || strings.HasPrefix(name, "utf16") || name == "gb18030" {
			return e // which has all characters
		}
		if table, single := to.(*charmap.Charmap); single {
			has = func(r rune) bool {
				_, ok := table.EncodeRune(r)
				return ok || name == "latin1" && r < 0xa0
			}
			break
		}
		has = func(r rune) bool {
			if r < utf8.RuneSelf {
				return true
			}
			_, err := to.NewEncoder().String(string(r))
			return err == nil
		}
	}
	return apply(e.typ, true, []*expr{e}, func(a []store.Value) (store.Value, error) {
		s := a[0].String()
		if !strings.ContainsFunc(s, func(r rune) bool { return !has(r) }) {
			return a[0], nil
		}
		return e.coerce(store.StringValue(strings.Map(func(r rune) rune {
			if has(r) {
				return r
			}
			return '?'
		}, s))), nil
	})
}

// textLike is for functions that show text or a number in another way.
func textLike(f func(a []store.Value) string) function {
	return function{1, 1, func(args []*expr) *expr {
		return apply(typ{kind: store.String, length: max(args[0].length*8, 16), notNull: args[0].notNull}, true, args,
			func(a []store.Value) (store.Value, error) { return store.StringValue(f(a)), nil })
	}}
}

// elt returns the argument that the first one tells.
func elt(args []*expr) *expr {
	t := textOf(args[1:])
	for _, a := range args[1:] {
		t.length = max(t.length, a.length, 20)
	}
	return apply(t, false, args, func(a []store.Value) (store.Value, error) {
		if a[0].IsNull() {
			return a[0], nil
		}
		n := whole(a[0])
		if n < 1 || n >= int64(len(a)) || a[n].IsNull() {
			return store.Value{}, nil
		}
		return store.StringValue(a[n].String()), nil
	})
}

// bits returns v rounded to a 64-bit integer, negative ones in two's complement.
func bits(v store.Value) uint64 {
	if v.IsInteger() {
		return v.N
	}
	d, ok := toNumber(v).ToDecimal()
	if f := toNumber(v).Float(); !ok && f > 0 {
		return math.MaxUint64
	} else if !ok && f < 0 {
		return 1 << 63
	} else if !ok {
		return 0
	}
	n := d.Rescale(0).Unscaled()
	switch {
	case n.IsInt64():
		return uint64(n.Int64())
	case n.IsUint64():
		return n.Uint64()
	case n.Sign() < 0:
		return 1 << 63
	}
	return math.MaxUint64
}

// whole returns v as a signed integer.
func whole(v store.Value) int64 {
	n := bits(v)
	if n > math.MaxInt64 && (v.K == store.Uint || v.K != store.Int && toNumber(v).Float() > 0) {
		return math.MaxInt64
	}
	return int64(n)
}

// isBinary tells if bit operations on e work on its bytes. Literals like x'41'
// are numbers for them.
func isBinary(e *expr) bool {
	return e.kind == store.Bytes && !(e.known != nil && e.known.Scale == 1)
}

// bitsOfBytes is bitOperation for binary strings.
func bitsOfBytes(op opcode.Op, v []*expr) *expr {
	t := v[0].typ
	t.length, t.notNull = max(v[0].length, v[1].length), v[0].notNull && v[1].notNull
	if op == opcode.LeftShift || op == opcode.RightShift {
		t.length = v[0].length
		return apply(t, true, v, func(a []store.Value) (store.Value, error) {
			in, by := []byte(a[0].S), bits(a[1])
			out := make([]byte, len(in))
			if by >= uint64(len(in))*8 {
				return store.BytesValue(string(out)), nil
			}
			whole, rest := int(by/8), by%8
			for i := range out {
				if from := i + whole; op == opcode.LeftShift && from < len(in) {
					out[i] = in[from] << rest
					if from+1 < len(in) {
						out[i] |= byte(uint16(in[from+1]) >> (8 - rest))
					}
				} else if from := i - whole; op == opcode.RightShift && from >= 0 {
					out[i] = in[from] >> rest
					if from > 0 {
						out[i] |= byte(uint16(in[from-1]) << (8 - rest))
					}
				}
			}
			return store.BytesValue(string(out)), nil
		})
	}
	return apply(t, true, v, func(a []store.Value) (store.Value, error) {
		if len(a[0].S) != len(a[1].S) {
			return store.Value{}, mysql.NewError(3513, "Binary operands of bitwise operators must be of equal length")
		}
		out := []byte(a[0].S)
		for i, y := range []byte(a[1].S) {
			switch op {
			case opcode.And:
				out[i] &= y
			case opcode.Or:
				out[i] |= y
			default:
				out[i] ^= y
			}
		}
		return store.BytesValue(string(out)), nil
	})
}

func (s *scope) bitOperation(op opcode.Op, v []*expr) *expr {
	isBytes := func(e *expr) bool { return e.kind == store.Bytes || e.known != nil && e.known.IsNull() }
	if shift := op == opcode.LeftShift || op == opcode.RightShift; s.session.maria() { // where they work on numbers
	} else if shift && isBinary(v[0]) || !shift && isBytes(v[0]) && isBytes(v[1]) && (isBinary(v[0]) || isBinary(v[1])) {
		return bitsOfBytes(op, v)
	}
	t := typ{kind: store.Uint, notNull: v[0].notNull && v[1].notNull}
	return apply(t, true, v, func(a []store.Value) (store.Value, error) {
		x, y := bits(a[0]), bits(a[1])
		switch op {
		case opcode.And:
			x &= y
		case opcode.Or:
			x |= y
		case opcode.Xor:
			x ^= y
		case opcode.LeftShift:
			x <<= y
		default:
			x >>= y
		}
		return store.UintValue(x), nil
	})
}

func trim(a []store.Value, where ast.TrimDirectionType) string {
	s, cut := a[0].String(), " "
	if len(a) > 1 {
		cut = a[1].String()
	}
	if cut == "" {
		return s
	}
	for where != ast.TrimTrailing && strings.HasPrefix(s, cut) {
		s = s[len(cut):]
	}
	for where != ast.TrimLeading && strings.HasSuffix(s, cut) {
		s = s[:len(s)-len(cut)]
	}
	return s
}

// substring returns up to n characters from position pos, which counts from 1,
// or from the end if it is negative.
func substring(s string, pos, n int64) string {
	r := []rune(s)
	size := int64(len(r))
	if pos < 0 {
		pos += size + 1
	}
	if pos < 1 || pos > size || n < 1 {
		return ""
	}
	return string(r[pos-1 : pos-1+min(n, size-pos+1)])
}

func substringIndex(s, delim string, n int64) string {
	if delim == "" || n == 0 {
		return ""
	}
	parts := strings.Split(s, delim)
	switch size := int64(len(parts)); {
	case n > 0 && n < size:
		parts = parts[:n]
	case n < 0 && -n < size:
		parts = parts[size+n:]
	}
	return strings.Join(parts, delim)
}

func pad(a []store.Value, left bool) store.Value {
	s, n, fill := []rune(a[0].String()), whole(a[1]), []rune(a[2].String())
	if n < 0 || n > MaxAllowedPacket || len(fill) == 0 && n > int64(len(s)) {
		return store.Value{}
	}
	if n <= int64(len(s)) {
		return store.StringValue(string(s[:n]))
	}
	var more []rune
	for i := range int(n) - len(s) {
		more = append(more, fill[i%len(fill)])
	}
	if left {
		return store.StringValue(string(more) + string(s))
	}
	return store.StringValue(string(s) + string(more))
}

func sha2(a []store.Value) store.Value {
	text := []byte(a[0].String())
	var sum []byte
	switch whole(a[1]) {
	case 224:
		h := sha256.Sum224(text)
		sum = h[:]
	case 0, 256:
		h := sha256.Sum256(text)
		sum = h[:]
	case 384:
		h := sha512.Sum384(text)
		sum = h[:]
	case 512:
		h := sha512.Sum512(text)
		sum = h[:]
	default:
		return store.Value{}
	}
	return store.StringValue(hex.EncodeToString(sum))
}

// numberStyle is how a locale writes numbers. The zero value is that of en_US.
type numberStyle struct {
	point, group string
	pairs        bool // of digits, but for the last three
	plain        bool // no groups
}

// numberStyles has the locales of MySQL that differ from en_US.
var numberStyles = map[numberStyle]string{
	{point: ",", group: "."}:    "be_by da_dk de_be de_de de_lu es_ar es_bo es_cl es_co es_ec es_es es_py es_uy es_ve fo_fo hu_hu id_id is_is lt_lt mn_mn nb_no no_no ro_ro ru_ua sq_al tr_tr uk_ua vi_vn",
	{point: ",", plain: true}:   "ca_es de_at el_gr eu_es fr_be fr_ca fr_ch fr_fr fr_lu gl_es hr_hr it_it nl_be nl_nl pl_pl pt_br pt_pt sl_si",
	{point: ",", group: " "}:    "cs_cz es_cr et_ee fi_fi lv_lv mk_mk ru_ru sk_sk sv_fi sv_se",
	{point: ",", group: "'"}:    "it_ch rm_ch",
	{point: ",", group: "\x00"}: "bg_bg",
	{group: "'"}:                "de_ch",
	{plain: true}:               "ar_sa sr_rs",
	{pairs: true}:               "en_in ta_in te_in",
	{}: "ar_ae ar_bh ar_dz ar_eg ar_in ar_iq ar_jo ar_kw ar_lb ar_ly ar_ma ar_om ar_qa ar_sd ar_sy ar_tn ar_ye en_au en_ca en_gb en_nz en_ph en_us en_za en_zw " +
		"es_do es_gt es_hn es_mx es_ni es_pa es_pe es_pr es_sv es_us gu_in he_il hi_in ja_jp ko_kr ms_my th_th ur_pk zh_cn zh_hk zh_tw",
}

func styleOf(locale string) (numberStyle, bool) {
	for style, names := range numberStyles {
		if slices.Contains(strings.Fields(names), strings.ToLower(locale)) {
			return style, true
		}
	}
	return numberStyle{}, false
}

func (s numberStyle) format(v store.Value, places int64) string {
	places = min(max(places, 0), store.MaxDecimalScale)
	d, ok := toNumber(v).ToDecimal()
	if !ok {
		return v.String()
	}
	text := d.Rescale(int(places)).String()
	sign := ""
	if strings.HasPrefix(text, "-") {
		sign, text = "-", text[1:]
	}
	digits, fraction, _ := strings.Cut(text, ".")
	step := 3
	if s.pairs {
		step = 2
	}
	for at := len(digits) - 3; at > 0 && !s.plain; at -= step {
		digits = digits[:at] + cmp.Or(s.group, ",") + digits[at:]
	}
	if fraction != "" {
		digits += cmp.Or(s.point, ".") + fraction
	}
	return sign + digits
}

// locate returns the position of the first sub in s from position from on, or 0.
func locate(s, sub string, from int64, c store.Collation) int64 {
	r, want := []rune(s), []rune(sub)
	if from < 1 || from > int64(len(r))+1 {
		return 0
	}
	for i := int(from) - 1; i+len(want) <= len(r); i++ {
		if len(want) == 0 || store.CompareText(string(r[i:i+len(want)]), sub, c) == 0 {
			return int64(i) + 1
		}
	}
	return 0
}

func concatWS(args []*expr) *expr {
	t := textOf(args)
	t.notNull = args[0].notNull
	for _, a := range args {
		t.length += a.chars() + args[0].length
	}
	return apply(t, false, args, func(a []store.Value) (store.Value, error) {
		if a[0].IsNull() {
			return a[0], nil
		}
		var parts []string
		for _, v := range a[1:] {
			if !v.IsNull() {
				parts = append(parts, v.String())
			}
		}
		return store.StringValue(strings.Join(parts, a[0].String())), nil
	})
}

// field returns the position of its first argument among the others.
func field(args []*expr) *expr {
	args = textual(args, 0)
	text := !slices.ContainsFunc(args, func(e *expr) bool { return !e.isText() && !e.isList() })
	return apply(intType, false, args, func(a []store.Value) (store.Value, error) {
		for i, v := range a[1:] {
			if a[0].IsNull() || v.IsNull() {
				continue
			}
			x, y := a[0], v
			if !text {
				x, y = toNumber(x), toNumber(y)
			}
			if c, err := compare(x, y); err != nil || c == 0 {
				return store.IntValue(int64(i + 1)), err
			}
		}
		return store.IntValue(0), nil
	})
}

func extreme(args []*expr, op opcode.Op) *expr {
	args = slices.Clone(args)
	withoutJSON(args, false)
	t := args[0].typ
	for _, a := range args[1:] {
		t = merge(t, a.typ)
	}
	is := func(f func(typ) bool) bool { return slices.ContainsFunc(args, func(a *expr) bool { return f(a.typ) }) }
	if is(typ.isTime) && !t.isTime() && !is(func(t typ) bool { return t.kind == store.Time || t.kind == store.JSON || t.width == store.YearType }) {
		return extremeDate(t, args, op, is(func(t typ) bool { return t.kind == store.Datetime }))
	}
	return applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
		best := t.give(e, a[0])
		for _, v := range a[1:] {
			v = t.give(e, v)
			if c, err := compare(v, best); err != nil {
				return v, err
			} else if holds(op, c) {
				best = v
			}
		}
		if best.K == t.kind && (t.kind == store.Time || t.kind == store.Datetime) {
			best.Scale = uint8(t.scale)
		}
		return best, nil
	})
}

// extremeDate compares dates with texts and numbers, as dates. The result is a
// text that looks like the dates.
func extremeDate(t typ, args []*expr, op opcode.Op, withTime bool) *expr {
	kind, scale := store.Date, 0
	for _, a := range args {
		if a.isTime() {
			scale = max(scale, a.scale)
		}
	}
	if withTime {
		kind = store.Datetime
	}
	date := func(a []store.Value) (store.Value, error) {
		var best store.Value
		for _, v := range a {
			switch {
			case v.K == store.Date || v.K == store.Datetime:
			case v.IsText():
				v, _, _ = store.ParseLooseDatetime(v.S, 6, false)
			default:
				v, _ = store.ParseExactDatetime(dateDigits(v), 6)
			}
			if v.K != store.Date && v.K != store.Datetime {
				continue
			}
			if best.IsNull() {
				best = v
			} else if c, err := compare(v, best); err != nil {
				return v, err
			} else if holds(op, c) {
				best = v
			}
		}
		if best.IsNull() {
			return best, nil
		}
		if kind == store.Date {
			best = best.ToDate()
		} else {
			best.K, best.Scale = kind, uint8(scale)
		}
		return best, nil
	}
	e := apply(t, true, args, func(a []store.Value) (store.Value, error) {
		best, err := date(a)
		if err != nil || best.IsNull() {
			return best, err
		}
		return t.pass(store.StringValue(best.String())), nil
	})
	e.number = apply(typ{kind: kind, scale: scale}, true, args, date)
	return e
}

// numeric returns what calculates with the number for e.
func numeric(e *expr) *expr {
	if e.number != nil {
		return e.number
	}
	return e
}

// special compiles functions whose arguments are not all expressions, or that
// have state.
func (s *scope) special(name string, x *ast.FuncCallExpr) (e *expr, known bool, err error) {
	wrong := mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, x.FnName.O)
	if _, own := mariaJSON[name]; fromMariaDB[name] && !(own && s.session.maria()) {
		return s.another(name, x)
	}
	if kind, isCast := castAddress[name]; isCast {
		if len(x.Args) != 1 {
			return nil, true, wrong
		}
		e, err := s.toAddress(kind, x.Args[0])
		return e, true, err
	}
	if _, known := vectorFunctions[name]; known {
		e, err := s.vectorFunction(name, x)
		return e, true, err
	}
	if f, known := s.session.geoFunctionOf(name); known {
		e, err := s.geoFunction(name, f, x)
		return e, true, err
	}
	switch name {
	case "aes_encrypt", "aes_decrypt":
		e, err := s.aesFunction(name, x)
		return e, true, err
	case "trim":
		if len(x.Args) != 3 {
			return nil, false, nil
		}
		where := x.Args[2].(*ast.TrimDirectionExpr).Direction
		args, err := s.compileAll(x.Args[:2])
		if err == nil {
			args, err = addressArguments(name, args)
		}
		if err != nil {
			return nil, true, err
		}
		return textFunction(2, 2, func(a values) string { return trim(a, where) }).compile(args), true, nil
	case "datetimeliteral", "dateliteral", "timeliteral", "timestampliteral", "'tidb`.(dateliteral", "'tidb`.(timeliteral", "'tidb`.(timestampliteral":
		e, err := s.timeLiteral(name, x)
		return e, true, err
	case "rand":
		if len(x.Args) > 1 {
			return nil, true, wrong
		}
		e = &expr{typ: typ{kind: store.Float, notNull: true}, src: -1}
		if s.clause == "where clause" || s.clause == "on clause" {
			e.deps = perRow // not the same for all rows
		}
		if len(x.Args) == 0 {
			e.eval = func(*env) (store.Value, error) { return store.FloatValue(rand.Float64()), nil }
			return e, true, nil
		}
		seed, err := s.compile(x.Args[0])
		if err == nil && seed.isAddress() {
			err = illegalType(name, seed.typ)
		}
		if err != nil {
			return nil, true, err
		}
		start := func(env *env) (*[2]uint64, error) {
			v, err := seed.eval(env)
			n := uint32(bits(v)) // as in MySQL, so that results are the same
			return &[2]uint64{uint64(n*0x10001+55555555) % randRange, uint64(n*0x10000001) % randRange}, err
		}
		if seed.deps != 0 {
			e.deps |= seed.deps
			e.eval = func(env *env) (store.Value, error) {
				state, err := start(env)
				return store.FloatValue(float64((state[0]*3+state[1])%randRange) / randRange), err
			}
			return e, true, nil
		}
		s.calls = s.calls || e.deps != 0 // rows have to come one after the other
		e.eval = func(env *env) (store.Value, error) {
			state := env.random[e]
			if state == nil {
				var err error
				if state, err = start(env); err != nil {
					return store.Value{}, err
				}
				if env.random == nil {
					env.random = map[*expr]*[2]uint64{}
				}
				env.random[e] = state
			}
			state[0] = (state[0]*3 + state[1]) % randRange
			state[1] = (state[0] + state[1] + 33) % randRange
			return store.FloatValue(float64(state[0]) / randRange), nil
		}
		return e, true, nil
	case "uuid_short":
		if len(x.Args) > 0 {
			return nil, true, wrong
		}
		t := typ{kind: store.Uint, notNull: true}
		return &expr{typ: t, src: -1, deps: perRow, eval: func(*env) (store.Value, error) {
			return store.UintValue(shortID.Add(1)), nil
		}}, true, nil
	case "uuid":
		if len(x.Args) > 0 {
			return nil, true, wrong
		}
		e = &expr{typ: typ{kind: store.String, length: 36, notNull: true}, src: -1, eval: func(*env) (store.Value, error) {
			a, b := rand.Uint64(), rand.Uint64()
			a, b = a&^0xf000|0x4000, b&^(3<<62)|1<<63 // version 4: random
			return store.StringValue(fmt.Sprintf("%08x-%04x-%04x-%04x-%012x", a>>32, a>>16&0xffff, a&0xffff, b>>48, b&(1<<48-1))), nil
		}}
		if s.clause == "where clause" || s.clause == "on clause" {
			e.deps = perRow
		}
		return s.asUUID(e), true, nil
	case "date_add", "date_sub", "adddate", "subdate", "timestampadd", "timestampdiff", "extract":
		if e, err = s.interval(name, x); err == nil && e == nil {
			err = wrong
		}
		return e, true, err
	case "any_value":
		if len(x.Args) != 1 {
			return nil, true, wrong
		}
		before := s.loose
		e, err := s.compile(x.Args[0])
		if s.loose = before; err != nil {
			return nil, true, err
		}
		out := *e
		out.src = -1
		return &out, true, nil
	case "unix_timestamp":
		if len(x.Args) > 0 {
			return nil, false, nil
		}
		return &expr{typ: intType, src: -1, eval: func(e *env) (store.Value, error) { return store.IntValue(e.now.Unix()), nil }}, true, nil
	case "curtime", "current_time", "utc_time", "sysdate":
		scale := 0
		if len(x.Args) > 0 {
			v, isValue := x.Args[0].(*driver.ValueExpr)
			if scale = 9; isValue && v.Kind() == driver.KindInt64 {
				scale = int(v.GetInt64())
			}
		}
		if len(x.Args) > 1 || scale < 0 || scale > 6 {
			return nil, true, mysql.NewError(mysql.ER_TOO_BIG_PRECISION, "Too-big precision "+itoa(scale)+" specified for '"+name+"'. Maximum is 6.")
		}
		if name == "utc_time" {
			return &expr{typ: typ{kind: store.Time, scale: scale, notNull: true}, src: -1, eval: func(e *env) (store.Value, error) {
				return store.DatetimeValue(e.now.UTC(), scale).TimeOfDay(), nil
			}}, true, nil
		}
		if name != "sysdate" {
			return nowPart(store.Time, scale), true, nil
		}
		return &expr{typ: typ{kind: store.Datetime, scale: scale, notNull: true}, src: -1, eval: func(*env) (store.Value, error) {
			return store.DatetimeValue(time.Now().UTC(), scale), nil
		}}, true, nil
	case "char_func":
		list := x.Args[:len(x.Args)-1]
		args, err := s.compileAll(list)
		if err != nil {
			return nil, true, err
		}
		t := typ{kind: store.Bytes, length: 4 * len(list)}
		if v, isValue := x.Args[len(list)].(*driver.ValueExpr); isValue && v.Kind() != driver.KindNull && v.GetString() != "binary" {
			if !accepted(strings.ToLower(v.GetString())) {
				return nil, true, unsupported("the character set " + v.GetString())
			}
			t.kind, t.coll = store.String, s.session.text
		}
		return apply(t, false, args, func(a []store.Value) (store.Value, error) {
			var b []byte
			for _, v := range a {
				if v.IsNull() {
					continue
				}
				n := uint32(bits(v))
				for shift := 24; shift >= 0; shift -= 8 {
					if c := byte(n >> shift); n>>shift != 0 || shift == 0 {
						b = append(b, c)
					}
				}
			}
			if t.kind == store.String && !utf8.Valid(b) {
				return store.Value{}, nil
			}
			return store.StringValue(string(b)), nil
		}), true, nil
	case "grouping":
		e, err := s.grouping(x)
		return e, true, err
	case "curdate", "current_date", "utc_date":
		if len(x.Args) > 0 {
			return nil, true, wrong
		}
		return &expr{typ: typ{kind: store.Date, notNull: true}, src: -1, eval: func(e *env) (store.Value, error) {
			if name == "utc_date" {
				return store.DatetimeValue(e.now.UTC(), 0).ToDate(), nil
			}
			return store.DatetimeValue(e.clock(), 0).ToDate(), nil
		}}, true, nil
	}
	return nil, false, nil
}

const randRange = 0x3FFFFFFF

// grouping compiles GROUPING(), which tells which group columns are NULL
// because the row has a total.
func (s *scope) grouping(x *ast.FuncCallExpr) (*expr, error) {
	wrong := mysql.NewError(1210, "Incorrect arguments to GROUPING function")
	texts := make([]string, len(x.Args))
	cols := make([]*expr, len(x.Args))
	for i, a := range x.Args {
		texts[i] = s.canonical(a)
		if e, err := s.compile(a); err != nil {
			return nil, err
		} else if cols[i] = e; e.src < 0 && texts[i] == "" {
			return nil, wrong
		}
	}
	b := s.block
	s.groupings = append(s.groupings, func() error {
		if !b.rollup {
			return mysql.NewError(1111, "Invalid use of group function")
		}
		for i := range texts {
			if b.groupItem(texts[i], cols[i]) < 0 {
				return mysql.NewError(3625, "Argument #"+itoa(i)+" of GROUPING function is not in GROUP BY")
			}
		}
		return nil
	})
	return &expr{typ: intType, src: -1, deps: depsOf(cols), eval: func(e *env) (store.Value, error) {
		n := int64(0)
		for i := range texts {
			n <<= 1
			if e.level > 0 && b.groupItem(texts[i], cols[i]) >= e.level-1 {
				n++
			}
		}
		return store.IntValue(n), nil
	}}, nil
}

// groupItem returns the position in GROUP BY of an expression, or -1.
func (b *block) groupItem(text string, e *expr) int {
	for i, g := range b.group {
		if g == e || g.src >= 0 && g.src == e.src && g.col == e.col || text != "" && b.texts[i] == text {
			return i
		}
	}
	return -1
}

// native reports whether MySQL has a function that FunDB does not.
func native(name string) bool {
	for _, prefix := range []string{"wait_for_", "ps_", "validate_password", "asymmetric_", "group_replication_", "gtid_", "statement_digest"} {
		if strings.HasPrefix(name, prefix) {
			return true
		}
	}
	return slices.Contains(strings.Fields("aes_encrypt aes_decrypt benchmark compress uncompress uncompressed_length "+
		"load_file master_pos_wait source_pos_wait sleep random_bytes convert_tz get_format name_const roles_graphml icu_version extractvalue updatexml weight_string"), name)
}

// intFunctions return numbers that fit into an INT, which CREATE TABLE ... SELECT
// makes of them.
var intFunctions = strings.Fields("length octet_length char_length character_length bit_length ascii ord month dayofyear dayofmonth day dayofweek week " +
	"weekofyear yearweek hour minute second time_to_sec to_days datediff quarter weekday locate instr position strcmp field interval " +
	"find_in_set uncompressed_length extract")

// narrowed gives the result of a function the type that MySQL declares for it,
// which the size of the arguments and constants among them determine.
func narrowed(name string, args []*expr, e *expr) *expr {
	t := e.typ
	if args == nil && !t.isInteger() {
		return e
	}
	// number returns the value of a constant argument.
	number := func(i int) (int, bool) {
		if i >= len(args) || args[i].known == nil || !args[i].isInteger() {
			return 0, false
		}
		return int(min(max(whole(*args[i].known), 0), math.MaxInt32)), true
	}
	switch name {
	case "year":
		if t.isInteger() {
			t.width = store.YearType
		}
	case "left", "right":
		t.length = args[0].chars()
		if n, ok := number(1); ok {
			t.length = min(t.length, n)
		}
	case "substring", "substr", "mid":
		t.length = args[0].chars()
		if n, ok := number(1); ok && n > 0 {
			t.length = max(t.length-n+1, 0)
		}
		if n, ok := number(2); ok {
			t.length = min(t.length, n)
		}
	case "repeat":
		if n, ok := number(1); ok {
			t.length = min(args[0].chars()*n, math.MaxInt32)
		}
	case "lpad", "rpad", "space":
		if n, ok := number(len(args) / 2); ok {
			t.length = n
		}
	case "insert_func":
		t.length = args[0].chars() + args[3].chars()
	case "substring_index", "trim", "ltrim", "rtrim":
		t.length = args[0].chars()
	case "conv", "bin", "oct":
		t.length = 65
	case "elt":
		t.length = 0
		for _, a := range args[1:] {
			t.length = max(t.length, a.chars())
		}
	case "quote":
		t.notNull = false
	case "concat_ws":
		t.notNull = false
		t.length = args[0].chars() * max(len(args)-2, 0)
		for _, a := range args[1:] {
			t.length += a.chars()
		}
	default:
		if t.isInteger() && t.width == "" && slices.Contains(intFunctions, name) {
			t.length = 10
		}
	}
	if t == e.typ {
		return e
	}
	out := *e
	out.typ = t
	return &out
}
