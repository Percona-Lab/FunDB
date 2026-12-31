package sql

import (
	"bytes"
	"compress/zlib"
	"crypto/rand"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"fmt"
	"io"
	"math"
	"math/big"
	mathbits "math/bits"
	"net/netip"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

func bytesFunction(low, high int, f func(a []store.Value) (string, bool)) function {
	return nullable(low, high, typ{kind: store.Bytes, length: 1 << 16}, func(a values) store.Value {
		if s, ok := f(a); ok {
			return store.BytesValue(s)
		}
		return store.Value{}
	})
}

// failing is for functions that can fail.
func failing(low, high int, t typ, f func(a []store.Value) (store.Value, error)) function {
	return function{low, high, func(args []*expr) *expr { return apply(t, true, args, f) }}
}

func truthFunction(f func(a []store.Value) bool) function {
	return function{1, 1, func(args []*expr) *expr {
		return predicate(args, false, func(a []store.Value) (store.Value, error) { return boolean(f(a)), nil })
	}}
}

// inBase implements CONV.
func inBase(s string, from, to int64) (string, bool) {
	size := func(n int64) int64 { return max(n, -n) }
	if size(from) < 2 || size(from) > 36 || size(to) < 2 || size(to) > 36 {
		return "", false
	}
	s = strings.ToLower(strings.TrimSpace(s))
	digits, neg := strings.TrimPrefix(s, "-"), strings.HasPrefix(s, "-")
	digits = strings.TrimPrefix(digits, "+")
	end := 0
	for end < len(digits) {
		d := int64(99)
		switch c := digits[end]; {
		case c >= '0' && c <= '9':
			d = int64(c - '0')
		case c >= 'a' && c <= 'z':
			d = int64(c-'a') + 10
		}
		if d >= size(from) {
			break
		}
		end++
	}
	n := new(big.Int)
	if end > 0 {
		n.SetString(digits[:end], int(size(from)))
	}
	u := uint64(math.MaxUint64)
	if n.IsUint64() {
		u = n.Uint64()
	}
	if neg {
		u = -u
	}
	if to < 0 {
		return strings.ToUpper(strconv.FormatInt(int64(u), int(-to))), true
	}
	return strings.ToUpper(strconv.FormatUint(u, int(to))), true
}

func soundex(s string) string {
	const codes = "01230120022455012623010202"
	var out []byte
	last := byte('0')
	for _, r := range strings.ToUpper(s) {
		if r < 'A' || r > 'Z' {
			continue
		}
		c := codes[r-'A']
		if len(out) == 0 {
			out = append(out, byte(r))
		} else if c != '0' && c != last {
			out = append(out, c)
		}
		if c != '0' {
			last = c
		}
	}
	if len(out) == 0 {
		return ""
	}
	for len(out) < 4 {
		out = append(out, '0')
	}
	return string(out)
}

// aesKey folds a key of any length to 128 bits, as MySQL does.
func quoted(s string) string {
	return "'" + strings.NewReplacer(`\`, `\\`, `'`, `\'`, "\x00", `\0`, "\x1a", `\Z`).Replace(s) + "'"
}

var uuidText = regexp.MustCompile(`^(?i:[0-9a-f]{8}-?[0-9a-f]{4}-?[0-9a-f]{4}-?[0-9a-f]{4}-?[0-9a-f]{12}|\{[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\})$`)

func isUUID(s string) bool {
	n := strings.Count(s, "-")
	return uuidText.MatchString(s) && (n == 0 || n == 4)
}

// swapped exchanges the parts of a UUID that UUID_TO_BIN(u, 1) does.
func swapped(b []byte, back bool) []byte {
	out := slices.Clone(b)
	if back {
		copy(out[0:4], b[4:8])
		copy(out[4:6], b[2:4])
		copy(out[6:8], b[0:2])
	} else {
		copy(out[0:2], b[6:8])
		copy(out[2:4], b[4:6])
		copy(out[4:8], b[0:4])
	}
	return out
}

// regexpArgs are the arguments common to the REGEXP_ functions.
type regexpArgs struct {
	re         *regexp.Regexp
	text       string
	from       int // offset of the first character to look at
	occurrence int64
}

// regexpFunction compiles REGEXP_ functions; pos is the argument with the
// position to start at, control the one with the match control characters.
func regexpFunction(low, high, pos, control int, t typ, f func(r regexpArgs, a []store.Value) store.Value) function {
	return function{low, high, func(args []*expr) *expr {
		coll := store.Binary
		if c, err := matchCollation("regexp", args[:2]); err == nil {
			coll = c
		}
		return apply(t, true, args, func(a []store.Value) (store.Value, error) {
			flags := ""
			if len(a) > control {
				flags = a[control].String()
			}
			r := regexpArgs{text: a[0].String(), occurrence: 1}
			var err error
			if r.re, err = compileRegexp(a[1].String(), flags, coll); err != nil {
				return store.Value{}, err
			}
			if len(a) > pos && pos > 0 {
				n := whole(a[pos])
				if n < 1 || n > int64(utf8.RuneCountInString(r.text))+1 {
					return store.Value{}, mysql.NewError(3686, "Index out of bounds in regular expression search.")
				}
				r.from = len(string([]rune(r.text)[:n-1]))
				if len(a) > pos+1 {
					r.occurrence = whole(a[pos+1])
				}
			}
			return f(r, a), nil
		})
	}}
}

// find returns the place of the wanted occurrence, or nil.
func (r regexpArgs) find() []int {
	all := r.re.FindAllStringIndex(r.text[r.from:], int(max(r.occurrence, 1)))
	if n := max(r.occurrence, 1); int64(len(all)) >= n {
		m := all[n-1]
		return []int{m[0] + r.from, m[1] + r.from}
	}
	return nil
}

var groupReference = regexp.MustCompile(`\\(.)|\$(\d)`)

var textFunctions map[string]function

func defineTextFunctions() {
	text := func(n int) typ { return typ{kind: store.String, length: n} }
	textFunctions = map[string]function{
		"conv": nullable(3, 3, text(64), func(a values) store.Value {
			s := a[0].String()
			if a[0].K == store.Bytes && a[0].Scale == 1 {
				s = strconv.FormatUint(a[0].Number(), 10)
			}
			if out, ok := inBase(s, whole(a[1]), whole(a[2])); ok {
				return store.StringValue(out)
			}
			return store.Value{}
		}),
		"bin": asciiFunction(1, 1, 64, func(a values) string { return strconv.FormatUint(bits(truncated(a[0])), 2) }),
		"oct": asciiFunction(1, 1, 64, func(a values) string { return strconv.FormatUint(bits(truncated(a[0])), 8) }),
		"bit_count": number(1, 1, func(a values) int64 {
			if a[0].K == store.Bytes && a[0].Scale == 0 {
				n := 0
				for _, c := range []byte(a[0].S) {
					n += mathbits.OnesCount8(c)
				}
				return int64(n)
			}
			return int64(mathbits.OnesCount64(bits(a[0])))
		}),
		"bit_length": number(1, 1, func(a values) int64 { return int64(len(a[0].String())) * 8 }),
		"ord": number(1, 1, func(a values) int64 {
			s := a[0].String()
			if s == "" {
				return 0
			}
			if a[0].K == store.Bytes {
				return int64(s[0])
			}
			_, size := utf8.DecodeRuneInString(s)
			return int64(store.BytesValue(s[:size]).Number())
		}),
		"tan":   float(1, 1, func(a values) float64 { return math.Tan(a[0].Float()) }),
		"cot":   float(1, 1, func(a values) float64 { return 1 / math.Tan(a[0].Float()) }),
		"atan2": float(2, 2, func(a values) float64 { return math.Atan2(a[0].Float(), a[1].Float()) }),
		"atan": float(1, 2, func(a values) float64 {
			if len(a) == 2 {
				return math.Atan2(a[0].Float(), a[1].Float())
			}
			return math.Atan(a[0].Float())
		}),
		"space": nullable(1, 1, text(1<<16), func(a values) store.Value {
			n := max(whole(a[0]), 0)
			if n > MaxAllowedPacket {
				return store.Value{}
			}
			return store.StringValue(strings.Repeat(" ", int(n)))
		}),
		"insert_func": nullableText(4, 4, func(a values) store.Value {
			s, by := []rune(a[0].String()), a[3].String()
			at, n := whole(a[1]), whole(a[2])
			if a[0].K == store.Bytes {
				if b := a[0].S; at >= 1 && at <= int64(len(b)) {
					if n < 0 || at-1+n > int64(len(b)) || n > int64(len(b)) {
						n = int64(len(b)) - at + 1
					}
					return store.StringValue(b[:at-1] + by + b[at-1+n:])
				}
				return a[0]
			}
			if at < 1 || at > int64(len(s)) {
				return a[0]
			}
			if n < 0 || n > int64(len(s)) || at-1+n > int64(len(s)) {
				n = int64(len(s)) - at + 1
			}
			return store.StringValue(string(s[:at-1]) + by + string(s[at-1+n:]))
		}),
		"quote": {1, 1, func(args []*expr) *expr {
			t := textOf(args)
			t.length, t.notNull = args[0].length*2+2, true
			return apply(t, false, args, func(a []store.Value) (store.Value, error) {
				if a[0].IsNull() {
					return store.StringValue("NULL"), nil
				}
				return store.StringValue(quoted(a[0].String())), nil
			})
		}},
		"soundex": textFunction(1, 1, func(a values) string { return soundex(a[0].String()) }),
		"format_bytes": nullable(1, 1, typ{kind: store.String, length: 11}, func(a values) store.Value {
			return store.StringValue(withUnit(toNumber(a[0]).Float(), "%4d bytes", []unitName{{1 << 60, "EiB"}, {1 << 50, "PiB"}, {1 << 40, "TiB"}, {1 << 30, "GiB"}, {1 << 20, "MiB"}, {1 << 10, "KiB"}}))
		}),
		"format_pico_time": nullable(1, 1, typ{kind: store.String, length: 11}, func(a values) store.Value {
			return store.StringValue(withUnit(toNumber(a[0]).Float(), "%3d ps", []unitName{{864e14, "d"}, {36e14, "h"}, {6e13, "min"}, {1e12, "s"}, {1e9, "ms"}, {1e6, "us"}, {1e3, "ns"}}))
		}),
		"to_base64": textLike(func(a values) string { return inLines(a[0].String()) }),
		"from_base64": bytesFunction(1, 1, func(a values) (string, bool) {
			b, err := base64.StdEncoding.DecodeString(strings.Join(strings.Fields(a[0].String()), ""))
			return string(b), err == nil
		}),
		"random_bytes": failing(1, 1, typ{kind: store.Bytes, length: 1024}, func(a []store.Value) (store.Value, error) {
			n := whole(a[0])
			if n < 1 || n > 1024 {
				return store.Value{}, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "length", "random_bytes")
			}
			b := make([]byte, n)
			rand.Read(b)
			return store.BytesValue(string(b)), nil
		}),
		"compress": bytesFunction(1, 1, func(a values) (string, bool) {
			s := a[0].String()
			if s == "" {
				return "", true
			}
			var b bytes.Buffer
			w := zlib.NewWriter(&b)
			w.Write([]byte(s))
			w.Close()
			return string(binary.LittleEndian.AppendUint32(nil, uint32(len(s)))) + b.String(), true
		}),
		"uncompress": bytesFunction(1, 1, func(a values) (string, bool) {
			s := a[0].String()
			if s == "" {
				return "", true
			}
			if len(s) < 5 {
				return "", false
			}
			r, err := zlib.NewReader(strings.NewReader(s[4:]))
			if err != nil {
				return "", false
			}
			out, err := io.ReadAll(io.LimitReader(r, MaxAllowedPacket))
			return string(out), err == nil
		}),
		"uncompressed_length": number(1, 1, func(a values) int64 {
			if s := a[0].String(); len(s) >= 5 {
				return int64(binary.LittleEndian.Uint32([]byte(s)) & 0x3fffffff)
			}
			return 0
		}),
		"inet_aton": nullable(1, 1, typ{kind: store.Uint}, func(a values) store.Value {
			parts := strings.Split(a[0].String(), ".")
			n := uint64(0)
			for i, p := range parts {
				x, err := strconv.ParseUint(p, 10, 8)
				if err != nil || len(parts) > 4 {
					return store.Value{}
				}
				if i == len(parts)-1 { // 127.1 is 127.0.0.1
					n <<= 8 * (4 - len(parts))
				}
				n = n<<8 | x
			}
			return store.UintValue(n)
		}),
		"inet_ntoa": nullable(1, 1, text(15), func(a values) store.Value {
			n := bits(a[0])
			if n > math.MaxUint32 {
				return store.Value{}
			}
			return store.StringValue(netip.AddrFrom4([4]byte(binary.BigEndian.AppendUint32(nil, uint32(n)))).String())
		}),
		"inet6_aton": bytesFunction(1, 1, func(a values) (string, bool) {
			x, err := netip.ParseAddr(a[0].String())
			return string(x.AsSlice()), err == nil && x.Zone() == ""
		}),
		"inet6_ntoa": nullable(1, 1, text(39), func(a values) store.Value {
			kind, s := store.Inet6, a[0].String()
			if len(s) == 4 {
				kind = store.Inet4
			}
			if x, ok := store.AddressFromBytes(kind, s); ok && a[0].K == store.Bytes {
				return store.StringValue(x.String())
			}
			return store.Value{}
		}),
		"is_ipv4": truthFunction(func(a values) bool { x, err := netip.ParseAddr(a[0].String()); return err == nil && x.Is4() }),
		"is_ipv6": truthFunction(func(a values) bool {
			x, err := netip.ParseAddr(a[0].String())
			return err == nil && x.Is6() && x.Zone() == ""
		}),
		"is_ipv4_mapped": truthFunction(func(a values) bool { x, ok := netip.AddrFromSlice([]byte(a[0].String())); return ok && x.Is4In6() }),
		"is_ipv4_compat": truthFunction(func(a values) bool {
			s := a[0].String()
			return len(s) == 16 && s[:12] == strings.Repeat("\x00", 12) && binary.BigEndian.Uint32([]byte(s[12:])) > 1
		}),
		"is_uuid": truthFunction(func(a values) bool { return isUUID(a[0].String()) }),
		"uuid_to_bin": failing(1, 2, typ{kind: store.Bytes, length: 16}, func(a []store.Value) (store.Value, error) {
			s := a[0].String()
			if !isUUID(s) {
				return store.Value{}, mysql.NewError(1411, "Incorrect string value: '"+printable(s)+"' for function uuid_to_bin")
			}
			b, _ := hex.DecodeString(strings.Trim(strings.ReplaceAll(s, "-", ""), "{}"))
			if len(a) > 1 && truth(a[1]) {
				b = swapped(b, false)
			}
			return store.BytesValue(string(b)), nil
		}),
		"bin_to_uuid": failing(1, 2, text(36), func(a []store.Value) (store.Value, error) {
			b := []byte(a[0].String())
			if len(b) != 16 {
				return store.Value{}, mysql.NewError(1411, "Incorrect string value: '"+escapedBytes(a[0].String())+"' for function bin_to_uuid")
			}
			if len(a) > 1 && truth(a[1]) {
				b = swapped(b, true)
			}
			return store.StringValue(fmt.Sprintf("%x-%x-%x-%x-%x", b[:4], b[4:6], b[6:8], b[8:10], b[10:])), nil
		}),
		"export_set": growing(3, 5, func(a values) (n int64) {
			for _, v := range a[1:] {
				n += 64 * int64(len(v.String()))
			}
			return n
		}, func(a values) string {
			sep, n := ",", int64(64)
			if len(a) > 3 {
				sep = a[3].String()
			}
			if len(a) > 4 {
				if n = whole(a[4]); n < 0 || n > 64 {
					n = 64
				}
			}
			parts := make([]string, n)
			for i := range parts {
				if parts[i] = a[2].String(); bits(a[0])>>i&1 != 0 {
					parts[i] = a[1].String()
				}
			}
			return strings.Join(parts, sep)
		}),
		"make_set": {2, many, func(args []*expr) *expr {
			t := textOf(args[1:])
			for _, a := range args[1:] {
				t.length += max(a.length, 20) + 1
			}
			return apply(t, false, args, func(a []store.Value) (store.Value, error) {
				if a[0].IsNull() {
					return a[0], nil
				}
				var parts []string
				for i, v := range a[1:] {
					if i < 64 && bits(a[0])>>i&1 != 0 && !v.IsNull() {
						parts = append(parts, v.String())
					}
				}
				return store.StringValue(strings.Join(parts, ",")), nil
			})
		}},
		"interval": {2, many, func(args []*expr) *expr {
			return apply(intType, false, args, func(a []store.Value) (store.Value, error) {
				if a[0].IsNull() {
					return store.IntValue(-1), nil
				}
				n := 0
				for _, v := range a[1:] {
					if !v.IsNull() {
						if c, err := compare(toNumber(a[0]), toNumber(v)); err != nil || c < 0 {
							return store.IntValue(int64(n)), err
						}
					}
					n++
				}
				return store.IntValue(int64(n)), nil
			})
		}},
		"any_value": {1, 1, func(args []*expr) *expr { return args[0] }},
		"benchmark": {2, 2, func(args []*expr) *expr {
			return apply(typ{kind: store.Int}, false, args, func(a []store.Value) (store.Value, error) {
				if a[0].IsNull() || whole(a[0]) < 0 {
					return store.Value{}, nil
				}
				return store.IntValue(0), nil
			})
		}},
		"sleep": {1, 1, func(args []*expr) *expr {
			return applyIn(intType, false, args, func(e *env, a []store.Value) (store.Value, error) {
				f := a[0].Float()
				if f < 0 || a[0].IsNull() {
					return store.Value{}, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "sleep.")
				}
				if e.tx != nil && !e.tx.Lasts() {
					f = min(f, 4) // a transaction does not live longer than 5
				}
				i := e.session.interrupt.Load()
				select {
				case <-time.After(time.Duration(min(f, 1e9) * float64(time.Second))):
					return store.IntValue(0), nil
				case <-i.done:
					return store.IntValue(1), nil
				}
			})
		}},
		"charset": {1, 1, func(args []*expr) *expr {
			name := "binary"
			if args[0].comparesAsText() {
				name = charsetName
			}
			return constant(store.StringValue(name))
		}},
		"collation": {1, 1, func(args []*expr) *expr {
			name := "binary"
			if args[0].comparesAsText() {
				name = args[0].coll.String()
			}
			return constant(store.StringValue(name))
		}},
		"coercibility": {1, 1, func(args []*expr) *expr {
			n := int64(4)
			switch e := args[0]; {
			case e.kind == store.Null:
				n = 6
			case e.firm == explicit:
				n = 0
			case e.firm == implicit || e.src >= 0:
				n = 2
			case !e.isText() && !e.isList():
				n = 5
			}
			return constant(store.IntValue(n))
		}},
		"name_const": {2, 2, func(args []*expr) *expr { return args[1] }},
		"regexp_like": {2, 3, func(args []*expr) *expr {
			f := regexpFunction(2, 3, 0, 2, typ{kind: store.Int, truth: true, length: 1}, func(r regexpArgs, _ []store.Value) store.Value {
				return boolean(r.re.MatchString(r.text))
			})
			return f.compile(args)
		}},
		"regexp_instr": regexpFunction(2, 6, 2, 5, typ{kind: store.Int}, func(r regexpArgs, a []store.Value) store.Value {
			m := r.find()
			if m == nil {
				return store.IntValue(0)
			}
			at := m[0]
			if len(a) > 4 && truth(a[4]) {
				at = m[1]
			}
			return store.IntValue(int64(utf8.RuneCountInString(r.text[:at])) + 1)
		}),
		"regexp_substr": regexpFunction(2, 5, 2, 4, text(1<<16), func(r regexpArgs, _ []store.Value) store.Value {
			if m := r.find(); m != nil {
				return store.StringValue(r.text[m[0]:m[1]])
			}
			return store.Value{}
		}),
		"regexp_substr of mariadb": regexpFunction(2, 5, 2, 4, text(1<<16), func(r regexpArgs, _ []store.Value) store.Value {
			if m := r.find(); m != nil {
				return store.StringValue(r.text[m[0]:m[1]])
			}
			return store.StringValue("")
		}),
		"regexp_replace": regexpFunction(3, 6, 3, 5, text(1<<16), func(r regexpArgs, a []store.Value) store.Value {
			by := groupReference.ReplaceAllStringFunc(a[2].String(), func(m string) string {
				if m[0] == '$' {
					return "${" + m[1:] + "}"
				}
				if m[1] == '$' {
					return "$$"
				}
				return m[1:]
			})
			const most = 4 << 20 // matches, each of which needs memory
			all, wanted := r.re.FindAllStringSubmatchIndex(r.text[r.from:], most), int64(0)
			if len(all) == most {
				return store.Value{}
			}
			if len(a) > 4 {
				wanted = whole(a[4])
			}
			out, rest, at := []byte(r.text[:r.from]), r.text[r.from:], 0
			for i, m := range all {
				if wanted > 0 && int64(i+1) != wanted {
					continue
				}
				out = append(out, rest[at:m[0]]...)
				out = r.re.ExpandString(out, by, rest, m)
				if at = m[1]; len(out) > MaxAllowedPacket {
					return store.Value{}
				}
			}
			return store.StringValue(string(out) + rest[at:])
		}),
		"weight_string": bytesFunction(1, 3, func(a values) (string, bool) {
			if a[0].K == store.String {
				return string(store.AppendWeight(nil, a[0].S, a[0].Collation())), true
			}
			return a[0].String(), a[0].K == store.Bytes
		}),
	}
}

// truncated cuts the fraction of a number.
func truncated(v store.Value) store.Value {
	if v.IsInteger() {
		return v
	}
	if v.IsText() && !(v.K == store.Bytes && v.Scale == 1) {
		v = numberIn(v)
	}
	out, _ := floorTowardsZero(toNumber(v))
	return out
}

func escapedBytes(s string) string {
	var b strings.Builder
	for _, c := range []byte(s) {
		if c < ' ' || c > '~' {
			fmt.Fprintf(&b, `\x%02X`, c)
		} else {
			b.WriteByte(c)
		}
	}
	return b.String()
}

type unitName struct {
	size float64
	name string
}

// withUnit writes a number in the largest unit that fits, or as a whole number
// if none does.
func withUnit(n float64, whole string, units []unitName) string {
	for _, u := range units {
		if math.Abs(n) < u.size {
			continue
		}
		if n /= u.size; math.Abs(n) >= 100000 {
			return fmt.Sprintf("%4.2e %s", n, u.name)
		}
		return fmt.Sprintf("%4.2f %s", n, u.name)
	}
	return fmt.Sprintf(whole, int64(n))
}

// inLines returns s as Base64, in lines of 76 characters.
func inLines(s string) string {
	s = base64.StdEncoding.EncodeToString([]byte(s))
	var b strings.Builder
	for len(s) > 76 {
		b.WriteString(s[:76] + "\n")
		s = s[76:]
	}
	return b.String() + s
}
