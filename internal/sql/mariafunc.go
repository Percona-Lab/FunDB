package sql

import (
	"bytes"
	"fmt"
	"hash/crc32"
	"math/rand/v2"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has functions of MariaDB that MySQL lacks. A stored function with
// the same name goes first, as in MySQL.

// fromMariaDB has the names of all of them.
var fromMariaDB = map[string]bool{}

func init() {
	for _, n := range strings.Fields("password nvl nvl2 chr add_months json_exists json_compact json_loose json_detailed json_query json_equals " +
		"uuid_v4 uuid_v7 crc32c to_char natural_sort_key lengthb") {
		fromMariaDB[n] = true
	}
}

// another compiles functions that are short for something else.
func (s *scope) another(name string, x *ast.FuncCallExpr) (e *expr, known bool, err error) {
	wrong := mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, x.FnName.O)
	call := func(name string, args ...ast.ExprNode) (*expr, bool, error) {
		e, err := s.compile(&ast.FuncCallExpr{FnName: ast.NewCIStr(name), Args: args})
		return e, true, err
	}
	if e, known, err := s.oracleFunction(name, x); known {
		return e, true, err
	}
	want, known := map[string]int{"nvl": 2, "nvl2": 3, "chr": 1, "add_months": 2, "json_exists": 2, "json_detailed": 1, "lengthb": 1, "uuid_v4": 0, "uuid_v7": 0}[name]
	if !known {
		return nil, false, nil
	}
	if len(x.Args) != want && !(name == "json_detailed" && len(x.Args) == 2) {
		return nil, true, wrong
	}
	switch name {
	case "nvl":
		return call("ifnull", x.Args...)
	case "nvl2":
		return call("if", &ast.IsNullExpr{Expr: x.Args[0], Not: true}, x.Args[1], x.Args[2])
	case "chr":
		return call("char_func", x.Args[0], ast.NewValueExpr(charsetName, "", ""))
	case "add_months":
		return call("date_add", x.Args[0], x.Args[1], &ast.TimeUnitExpr{Unit: ast.TimeUnitMonth})
	case "json_exists":
		return call("json_contains_path", x.Args[0], ast.NewValueExpr("one", "", ""), x.Args[1])
	case "json_detailed":
		return call("json_pretty", x.Args[0])
	case "lengthb":
		return call("length", x.Args[0])
	case "uuid_v4":
		return call("uuid")
	}
	return s.asUUID(&expr{typ: typ{kind: store.String, length: 36, notNull: true}, src: -1, deps: perRow, eval: func(*env) (store.Value, error) {
		return store.StringValue(uuid7(time.Now())), nil
	}}), true, nil
}

// lastUUID has the time in the last UUID, with 12 bits below the millisecond.
var lastUUID atomic.Uint64

// uuid7 returns a UUID that begins with the time, so that new keys are next to
// each other. Each one from this server is larger than those before it.
func uuid7(now time.Time) string {
	at := uint64(now.UnixMilli())<<12 | uint64(now.Nanosecond()%1_000_000)*4096/1_000_000
	for {
		last := lastUUID.Load()
		if at = max(at, last+1); lastUUID.CompareAndSwap(last, at) {
			break
		}
	}
	b := rand.Uint64()&^(3<<62) | 1<<63
	return fmt.Sprintf("%08x-%04x-7%03x-%04x-%012x", at>>28&0xffffffff, at>>12&0xffff, at&0xfff, b>>48, b&(1<<48-1))
}

func init() {
	text := typ{kind: store.String, length: 1 << 16}
	truth := typ{kind: store.Int, truth: true, length: 1}
	more := map[string]function{
		"crc32c": number(1, 2, func(a values) int64 {
			if len(a) == 2 {
				return int64(crc32.Update(uint32(a[0].Int()), crc32.MakeTable(crc32.Castagnoli), []byte(a[1].String())))
			}
			return int64(crc32.Checksum([]byte(a[0].String()), crc32.MakeTable(crc32.Castagnoli)))
		}),
		"to_char": nullable(1, 2, typ{kind: store.String, length: 255}, func(a values) store.Value {
			format := "YYYY-MM-DD HH24:MI:SS"
			if len(a) == 2 {
				format = a[1].String()
			}
			return toChar(a[0], format)
		}),
		"natural_sort_key": nullableText(1, 1, func(a values) store.Value { return store.StringValue(naturalKey(a[0].String())) }),
		"json_loose": jsonFunction("json_loose", 1, 1, 1, text, func(c *jsonCall) (store.Value, error) {
			doc, err := c.doc(0)
			if err != nil {
				return store.Value{}, err
			}
			return store.StringValue(string(appendJSON(nil, doc, -1))), nil
		}),
		"json_compact": jsonFunction("json_compact", 1, 1, 1, text, func(c *jsonCall) (store.Value, error) {
			doc, err := c.doc(0)
			if err != nil {
				return store.Value{}, err
			}
			return store.StringValue(string(withoutSpaces(appendJSON(nil, doc, -1)))), nil
		}),
		"json_query": jsonFunction("json_query", 2, 2, 1, text, func(c *jsonCall) (store.Value, error) {
			v, err := jsonExtract(c)
			if err != nil || v.IsNull() {
				return store.Value{}, err
			}
			t := v.String()
			if t[0] != '{' && t[0] != '[' {
				return store.Value{}, nil // JSON_VALUE is for these
			}
			return store.StringValue(t), nil
		}),
		"json_value": jsonFunction("json_value", 2, 2, 1, text, func(c *jsonCall) (store.Value, error) {
			v, err := jsonExtract(c)
			if err != nil || v.IsNull() || v.String() == "null" {
				return store.Value{}, err
			}
			switch t := v.String(); {
			case !c.maria():
			case t[0] == '{' || t[0] == '[':
				return store.Value{}, nil // JSON_QUERY is for these
			case t == "true":
				return store.StringValue("1"), nil
			case t == "false":
				return store.StringValue("0"), nil
			}
			c.vals = []store.Value{v}
			return unquoteJSON(c)
		}),
		"json_equals": jsonFunction("json_equals", 2, 2, 2, truth, func(c *jsonCall) (store.Value, error) {
			a, err := c.doc(0)
			if err != nil {
				return store.Value{}, err
			}
			b, err := c.doc(1)
			if err != nil {
				return store.Value{}, err
			}
			return boolean(bytes.Equal(appendJSON(nil, a, -1), appendJSON(nil, b, -1))), nil
		}),
	}
	for name, f := range more {
		functions[name] = f
	}
	functions["password"] = asciiFunction(1, 1, nativePasswordSize, func(a values) string {
		if a[0].String() == "" {
			return ""
		}
		return mysql.EncodePasswordHex(mysql.NativePasswordHash([]byte(a[0].String())))
	})
	otherFunctions = append(otherFunctions, strings.Fields("nvl nvl2 chr add_months json_exists json_detailed lengthb uuid_v4 uuid_v7")...)
	effective = append(effective, "uuid_v4", "uuid_v7")
}

// withoutSpaces removes the spaces of a JSON text that are not in strings.
func withoutSpaces(b []byte) []byte {
	out, inside := b[:0], false
	for i := 0; i < len(b); i++ {
		switch c := b[i]; {
		case inside && c == '\\' && i+1 < len(b):
			out = append(out, c, b[i+1])
			i++
			continue
		case c == '"':
			inside = !inside
		case c == ' ' && !inside:
			continue
		}
		out = append(out, b[i])
	}
	return out
}

// naturalKey returns a text that sorts numbers in v by their value: a digit
// before each number tells how long it is.
func naturalKey(v string) string {
	var out strings.Builder
	for i := 0; i < len(v); {
		if v[i] < '0' || v[i] > '9' {
			out.WriteByte(v[i])
			i++
			continue
		}
		from := i
		for i < len(v) && v[i] >= '0' && v[i] <= '9' {
			i++
		}
		digits := strings.TrimLeft(v[from:i], "0")
		if digits == "" {
			digits = "0"
		}
		n := len(digits)
		switch {
		case n <= 9:
			out.WriteByte(byte('0' + n - 1))
		case n <= 18:
			out.WriteString("9" + strconv.Itoa(n-10))
		default:
			fmt.Fprintf(&out, "99%09d", n)
		}
		out.WriteString(digits)
	}
	return out.String()
}

// toChar formats a date with the words of Oracle's TO_CHAR.
func toChar(v store.Value, format string) store.Value {
	d, valid := asTime(v)
	if !valid {
		return store.Value{}
	}
	t := d.Time()
	hour := (t.Hour()+11)%12 + 1
	words := []struct {
		name string
		text func() string
	}{
		{"YYYY", func() string { return t.Format("2006") }},
		{"RRRR", func() string { return t.Format("2006") }},
		{"YYY", func() string { return t.Format("2006")[1:] }},
		{"YY", func() string { return t.Format("06") }},
		{"RR", func() string { return t.Format("06") }},
		{"MONTH", func() string { return fmt.Sprintf("%-9s", t.Month()) }},
		{"MON", func() string { return t.Format("Jan") }},
		{"MM", func() string { return t.Format("01") }},
		{"MI", func() string { return t.Format("04") }},
		{"DAY", func() string { return fmt.Sprintf("%-9s", t.Weekday()) }},
		{"DY", func() string { return t.Format("Mon") }},
		{"DD", func() string { return t.Format("02") }},
		{"HH24", func() string { return t.Format("15") }},
		{"HH12", func() string { return fmt.Sprintf("%02d", hour) }},
		{"HH", func() string { return fmt.Sprintf("%02d", hour) }},
		{"SS", func() string { return t.Format("05") }},
		{"AM", func() string { return t.Format("PM") }},
		{"PM", func() string { return t.Format("PM") }},
		{"Y", func() string { return t.Format("2006")[3:] }},
	}
	var out strings.Builder
next:
	for i := 0; i < len(format); {
		if format[i] == '"' {
			if end := strings.IndexByte(format[i+1:], '"'); end >= 0 {
				out.WriteString(format[i+1 : i+1+end])
				i += end + 2
				continue
			}
		}
		for _, w := range words {
			if len(format)-i >= len(w.name) && strings.EqualFold(format[i:i+len(w.name)], w.name) {
				out.WriteString(w.text())
				i += len(w.name)
				continue next
			}
		}
		out.WriteByte(format[i])
		i++
	}
	return store.StringValue(out.String())
}
