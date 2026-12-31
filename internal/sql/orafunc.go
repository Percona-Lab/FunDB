package sql

import (
	"cmp"
	"math"
	"strconv"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has the functions of sql_mode=ORACLE. Those that other modes have as
// well are named differently, such as substr_oracle, see oracleFunctions.

func init() {
	for _, n := range strings.Fields("concat_operator_oracle substr_oracle trim_oracle ltrim_oracle rtrim_oracle lpad_oracle rpad_oracle " +
		"replace_oracle decode_oracle regexp_replace_oracle rownum trunc months_between to_date to_number sys_guid sqlcode sqlerrm cursor_attribute") {
		fromMariaDB[n] = true
	}
}

// storedOracle has those that the definition of a table can contain.
var storedOracle = map[string]bool{"concat_operator_oracle": true, "substr_oracle": true, "trim_oracle": true, "ltrim_oracle": true, "rtrim_oracle": true,
	"lpad_oracle": true, "rpad_oracle": true, "replace_oracle": true, "decode_oracle": true, "regexp_replace_oracle": true, "trunc": true,
	"months_between": true, "to_number": true}

// oracleInMySQL writes the functions of sql_mode=ORACLE in an expression or query with those
// that MySQL has.
func oracleInMySQL(text string) string {
	if !strings.Contains(text, "_oracle") {
		return text
	}
	t := tokensOf(text, 0)
	var cuts []cut
	for i := 0; i < len(t.list); i++ {
		name := t.list[i].name()
		if !storedOracle[name] || !strings.HasSuffix(name, "_oracle") || !t.at(i+1, "(") {
			continue
		}
		end := t.closing(i + 1)
		if end >= len(t.list) {
			break
		}
		var args []string
		from := t.after(i + 1)
		for j := i + 2; j <= end; j++ {
			if j < end && t.at(j, "(") {
				j = t.closing(j)
			} else if j == end || t.at(j, ",") {
				args = append(args, strings.TrimSpace(text[from:t.start(j)]))
				from = t.after(j)
			}
		}
		if name == "concat_operator_oracle" {
			args = joined(args)
		}
		for k := range args {
			args[k] = oracleInMySQL(args[k])
		}
		cuts = append(cuts, cut{t.start(i), t.after(end), inMySQL(name, args)})
		i = end
	}
	return applied(text, cuts)
}

// joined puts the arguments of an inner || in the place of this one.
func joined(args []string) (out []string) {
	for _, a := range args {
		t := tokensOf(a, 0)
		if len(t.list) < 3 || t.list[0].name() != "concat_operator_oracle" || t.closing(1) != len(t.list)-1 {
			out = append(out, a)
			continue
		}
		var inner []string
		from := t.after(1)
		for j := 2; j < len(t.list); j++ {
			if t.at(j, "(") {
				j = t.closing(j)
			} else if j == len(t.list)-1 || t.at(j, ",") {
				inner = append(inner, strings.TrimSpace(a[from:t.start(j)]))
				from = t.after(j)
			}
		}
		out = append(out, joined(inner)...)
	}
	return out
}

func inMySQL(name string, args []string) string {
	const noText = "(_utf8mb4'' collate utf8mb4_0900_bin)"
	call := func(name string, args ...string) string { return name + "(" + strings.Join(args, ",") + ")" }
	filled := func(s string) string { return call("ifnull", s, "_utf8mb4''") }
	plain := strings.TrimSuffix(name, "_oracle")
	switch name {
	case "concat_operator_oracle":
		return call("if", "(coalesce("+strings.Join(args, ",")+") is null)", "NULL", call("concat_ws", append([]string{"_utf8mb4''"}, args...)...))
	case "decode_oracle":
		var b strings.Builder
		b.WriteString("(case")
		for i := 1; i+1 < len(args); i += 2 {
			b.WriteString(" when (" + args[0] + " <=> " + args[i] + ") then " + args[i+1])
		}
		if len(args)%2 == 0 {
			b.WriteString(" else " + args[len(args)-1])
		}
		return b.String() + " end)"
	case "regexp_replace_oracle":
		args[2] = filled(args[2])
		return call(plain, args...)
	case "replace_oracle":
		if isText := strings.HasSuffix(args[1], "'") && !strings.HasSuffix(args[1], "''"); !isText {
			plain := call("replace", args[0], filled(args[1]), filled(args[2]))
			return call("if", "(length("+filled(args[1])+") = 0)", plain, call("nullif", plain, noText))
		}
		args[2] = filled(args[2])
	case "substr_oracle":
		if n, err := strconv.Atoi(args[1]); err != nil {
			args[1] = "if((" + args[1] + " = 0),1," + args[1] + ")"
		} else if n == 0 {
			args[1] = "1"
		}
	case "lpad_oracle", "rpad_oracle":
		if len(args) == 2 {
			args = append(args, "_utf8mb4' '")
		}
	case "trim_oracle":
		if len(args) > 1 {
			where := "both "
			if len(args) == 3 {
				where = map[string]string{"1": "leading ", "2": "trailing "}[args[2]]
			}
			args = []string{cmp.Or(where, "both ") + args[1] + " from " + args[0]}
		}
	}
	return call("nullif", call(plain, args...), noText)
}

// emptyNull returns e with NULL instead of empty text.
func emptyNull(e *expr) *expr {
	out := *e
	out.notNull, out.src, out.name, out.known = false, -1, "", nil
	out.eval = func(env *env) (store.Value, error) {
		v, err := e.eval(env)
		if v.IsText() && v.S == "" {
			v = store.Value{}
		}
		return v, err
	}
	return &out
}

// oracleFunction compiles the functions of this file. known is false if name is
// none of them.
func (s *scope) oracleFunction(name string, x *ast.FuncCallExpr) (e *expr, known bool, err error) {
	low, high := 0, 0
	switch name {
	case "cursor_attribute":
		if s.session.modes.oracle && len(x.Args) == 2 {
			e, err = s.cursorAttribute(x)
			return e, true, err
		}
		return nil, false, nil
	case "concat_operator_oracle":
		low, high = 1, math.MaxInt
	case "decode_oracle":
		low, high = 3, math.MaxInt
	case "substr_oracle", "lpad_oracle", "rpad_oracle":
		low, high = 2, 3
	case "trim_oracle":
		low, high = 1, 3
	case "ltrim_oracle", "rtrim_oracle":
		low, high = 1, 1
	case "replace_oracle", "regexp_replace_oracle":
		low, high = 3, 3
	case "rownum", "sys_guid", "sqlcode", "sqlerrm":
	case "trunc", "to_number":
		low, high = 1, 2
	case "months_between", "to_date":
		low, high = 2, 2
	default:
		return nil, false, nil
	}
	if n := len(x.Args); n < low || n > high {
		return nil, true, mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, strings.ToUpper(strings.TrimSuffix(x.FnName.O, "_oracle")))
	}
	switch name {
	case "rownum":
		if s.block != nil {
			s.block.numbers = true
		}
		return &expr{typ: typ{kind: store.Uint, length: 21}, src: -1, eval: func(e *env) (store.Value, error) {
			return store.UintValue(max(e.number, 1)), nil
		}}, true, nil
	case "decode_oracle":
		c := &ast.CaseExpr{}
		for i := 1; i+1 < len(x.Args); i += 2 {
			c.WhenClauses = append(c.WhenClauses, &ast.WhenClause{Expr: &ast.BinaryOperationExpr{Op: opcode.NullEQ, L: x.Args[0], R: x.Args[i]}, Result: x.Args[i+1]})
		}
		if len(x.Args)%2 == 0 {
			c.ElseClause = x.Args[len(x.Args)-1]
		}
		e, err = s.compile(c)
		return e, true, err
	}
	args, err := s.compileAll(x.Args)
	if err == nil {
		args, err = addressArguments(name, args)
	}
	if err != nil {
		return nil, true, err
	}
	// same calls the function that works in the same way except for NULL and "".
	same := func(name string, args ...*expr) *expr {
		return s.connected(narrowed(name, args, functions[name].compile(args)), args)
	}
	// changed returns an argument with some values replaced.
	changed := func(a *expr, f func(store.Value) store.Value) *expr {
		if a.known != nil {
			return constant(f(*a.known))
		}
		out := *a
		out.src, out.name, out.notNull = -1, "", false
		out.eval = func(e *env) (store.Value, error) {
			v, err := a.eval(e)
			return f(v), err
		}
		return &out
	}
	noText := func(v store.Value) store.Value {
		if v.IsNull() {
			return store.StringValue("")
		}
		return v
	}
	switch name {
	case "concat_operator_oracle":
		t := textOf(args)
		t.length, t.notNull = 0, false
		for _, a := range args {
			t.length += a.chars()
			t.notNull = t.notNull || a.notNull
		}
		t = s.connected(&expr{typ: t}, args).typ
		e := apply(t, false, args, func(a []store.Value) (store.Value, error) {
			var b strings.Builder
			null := true
			for _, v := range a {
				if !v.IsNull() {
					null = false
					b.WriteString(v.String())
				}
			}
			if null {
				return store.Value{}, nil
			}
			return store.StringValue(b.String()), nil
		})
		e.called = "concat"
		return e, true, nil
	case "substr_oracle":
		args[1] = changed(args[1], func(v store.Value) store.Value {
			if !v.IsNull() && whole(v) == 0 {
				return store.IntValue(1)
			}
			return v
		})
		return emptyNull(same("substring", args...)), true, nil
	case "ltrim_oracle", "rtrim_oracle":
		return emptyNull(same(strings.TrimSuffix(name, "_oracle"), args...)), true, nil
	case "trim_oracle":
		where := ast.TrimBoth
		if len(args) == 3 {
			if args[2].known == nil {
				return nil, true, syntaxError(x.FnName.O)
			}
			where = map[int64]ast.TrimDirectionType{1: ast.TrimLeading, 2: ast.TrimTrailing}[whole(*args[2].known)]
			if where == 0 {
				where = ast.TrimBoth
			}
			args = args[:2]
		}
		f := textFunction(1, 2, func(a values) string { return trim(a, where) })
		return emptyNull(s.connected(narrowed("trim", args, f.compile(args)), args)), true, nil
	case "lpad_oracle", "rpad_oracle":
		if len(args) == 2 {
			args = append(args, constant(store.StringValue(" ")))
		}
		return emptyNull(same(strings.TrimSuffix(name, "_oracle"), args...)), true, nil
	case "replace_oracle":
		args[1], args[2] = changed(args[1], noText), changed(args[2], noText)
		e, from := same("replace", args...), args[1]
		out := *emptyNull(e)
		if from.known != nil && from.known.String() != "" {
			return &out, true, nil
		}
		filled := out.eval
		out.eval = func(env *env) (store.Value, error) {
			// Without anything to look for the text is returned as it is.
			if v, err := from.eval(env); err != nil || v.String() == "" {
				return e.eval(env)
			}
			return filled(env)
		}
		return &out, true, nil
	case "regexp_replace_oracle":
		args[2] = changed(args[2], noText)
		return same("regexp_replace", args...), true, nil
	case "sys_guid":
		return &expr{typ: typ{kind: store.String, length: 32, notNull: true}, src: -1, deps: perRow, eval: func(e *env) (store.Value, error) {
			return store.StringValue(strings.ReplaceAll(uuid7(time.Now()), "-", "")), nil
		}}, true, nil
	case "months_between":
		return s.timed(typ{kind: store.Float}, args, func(e *env, a values) (store.Value, error) {
			var t [2]time.Time
			for i := range t {
				d, valid := s.dateFrom(a[i], name)
				if !valid {
					return store.Value{}, nil
				}
				t[i] = d
			}
			return store.FloatValue(monthsBetween(t[0], t[1])), nil
		}), true, nil
	case "trunc":
		return s.timed(typ{kind: store.Datetime}, args, func(e *env, a values) (store.Value, error) {
			d, valid := s.dateFrom(a[0], name)
			if !valid {
				return store.Value{}, nil
			}
			format := "DD"
			if len(a) > 1 {
				format = a[1].String()
			}
			y, m, day := d.Date()
			switch strings.ToUpper(format) {
			case "DD", "DDD", "J":
			case "MM", "MON", "MONTH", "RM":
				day = 1
			case "SYEAR", "SYYYY", "Y", "YEAR", "YY", "YYY", "YYYY":
				m, day = 1, 1
			default:
				e.session.note("Warning", mysql.ER_TRUNCATED_WRONG_VALUE, "Incorrect TRUNC value: '"+format+"'")
				return store.Value{}, nil
			}
			return store.DatetimeValue(time.Date(y, m, day, 0, 0, 0, 0, time.UTC), 0), nil
		}), true, nil
	case "to_date":
		digits := 6
		if k := args[1].known; k != nil && !strings.Contains(strings.ToUpper(k.String()), "FF") {
			digits = 0
		}
		return s.timed(typ{kind: store.Datetime, scale: digits}, args, func(e *env, a values) (store.Value, error) {
			t, scale, valid, err := toDate(a[0].String(), a[1].String(), e.session.now())
			if err != nil {
				return store.Value{}, err
			}
			if !valid {
				e.session.note("Warning", 1411, "Incorrect datetime value: '"+a[0].String()+"' for function to_date")
				return store.Value{}, nil
			}
			return store.DatetimeValue(t, scale), nil
		}), true, nil
	case "to_number":
		return s.timed(typ{kind: store.Float}, args, func(e *env, a values) (store.Value, error) {
			format := ""
			if len(a) > 1 {
				format = a[1].String()
			}
			n, valid := toNumberBy(a[0].String(), format)
			if !valid {
				e.session.note("Warning", 1411, "Incorrect <number format>='"+format+"' value: '"+a[0].String()+"' for function to_number")
				return store.Value{}, nil
			}
			return store.FloatValue(n), nil
		}), true, nil
	}
	return nil, true, mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, x.FnName.O, s.clause) // SQLCODE outside of a program
}

// timed is apply for functions that may warn.
func (s *scope) timed(t typ, args []*expr, f func(e *env, a values) (store.Value, error)) *expr {
	return &expr{typ: t, src: -1, deps: depsOf(args), eval: func(e *env) (store.Value, error) {
		a := make([]store.Value, len(args))
		for i, x := range args {
			var err error
			if a[i], err = x.eval(e); err != nil || a[i].IsNull() {
				return store.Value{}, err
			}
		}
		return f(e, a)
	}}
}

// dateFrom returns the date in v and warns if there is none.
func (s *scope) dateFrom(v store.Value, name string) (time.Time, bool) {
	if v.K == store.Time {
		v = today(v, s.session.now(), 6)
	}
	d, valid := asTime(v)
	if !valid || d.IsZeroDate() || !d.IsRealDate() {
		s.session.note("Warning", mysql.ER_TRUNCATED_WRONG_VALUE, "Incorrect datetime value: '"+v.String()+"'")
		return time.Time{}, false
	}
	return d.Time(), true
}

// monthsBetween returns the difference in months, where the rest counts as parts of
// a month with 31 days. The time of day matters only if the days differ and neither
// is the last of its month.
func monthsBetween(a, b time.Time) float64 {
	months := float64((a.Year()-b.Year())*12 + int(a.Month()) - int(b.Month()))
	last := func(t time.Time) bool { return t.AddDate(0, 0, 1).Day() == 1 }
	if a.Day() == b.Day() || last(a) && last(b) {
		return months
	}
	seconds := func(t time.Time) float64 {
		return float64(t.Day())*86400 + float64(t.Hour()*3600+t.Minute()*60+t.Second()) + float64(t.Nanosecond())/1e9
	}
	return months + (seconds(a)-seconds(b))/(31*86400)
}

// dateWords are what the format of TO_DATE can have, longer ones first.
var dateWords = []string{"SYYYY", "YYYY", "RRRR", "YYY", "MONTH", "HH24", "HH12", "A.M.", "P.M.", "MON", "DDD", "DAY", "FF1", "FF2", "FF3", "FF4", "FF5", "FF6", "YY", "RR", "MM", "MI", "DD", "DY", "HH", "SS", "FF", "AM", "PM", "A.D.", "B.C.", "AD", "BC", "Y"}

// toDate reads a date by a format. valid is false if the text does not fit it.
func toDate(text, format string, now time.Time) (t time.Time, scale int, valid bool, err error) {
	year, month, day, days := now.Year(), int(now.Month()), now.Day(), 0
	hour, minute, second, nanos, half := 0, 0, 0, 0, ""
	at := 0
	number := func(most int) (int, bool) {
		from := at
		for at < len(text) && at-from < most && text[at] >= '0' && text[at] <= '9' {
			at++
		}
		n, err := strconv.Atoi(text[from:at])
		return n, err == nil
	}
	mark := func(r rune) bool { return r < utf8.RuneSelf && !unicode.IsLetter(r) && !unicode.IsDigit(r) }
	skip := func() {
		for at < len(text) && mark(rune(text[at])) {
			at++
		}
	}
	word := func(names func(i int) string, n, short int) (int, bool) {
		for i := range n {
			name := names(i)
			if short > 0 {
				name = name[:short]
			}
			if len(text)-at >= len(name) && strings.EqualFold(text[at:at+len(name)], name) {
				at += len(name)
				return i, true
			}
		}
		return 0, false
	}
	seen := map[string]bool{}
	for i := 0; i < len(format); {
		c, size := utf8.DecodeRuneInString(format[i:])
		if c == '"' {
			end := strings.IndexByte(format[i+1:], '"')
			if end < 0 {
				return t, 0, false, badFormat(format[i:], "to_date")
			}
			want := format[i+1 : i+1+end]
			i += end + 2
			if len(text)-at < len(want) || !strings.EqualFold(text[at:at+len(want)], want) {
				return t, 0, false, nil
			}
			at += len(want)
			continue
		}
		if mark(c) {
			i += size
			skip()
			continue
		}
		name := ""
		for _, w := range dateWords {
			if len(format)-i >= len(w) && strings.EqualFold(format[i:i+len(w)], w) {
				name = w
				break
			}
		}
		if name == "" {
			return t, 0, false, badFormat(format[i:], "to_date")
		}
		i += len(name)
		if seen[name] {
			return t, 0, false, badFormat(format[i-len(name):], "to_date")
		}
		seen[name] = true
		if at == len(text) { // the rest is as it is without them
			continue
		}
		ok := true
		switch name {
		case "SYYYY", "YYYY", "RRRR":
			if name == "SYYYY" && text[at] == '+' {
				at++
			}
			from := at
			if year, ok = number(4); name == "RRRR" && at-from <= 2 {
				year = nearYear(year, now)
			}
		case "YY":
			year, ok = number(2)
			year += now.Year() / 100 * 100
		case "YYY":
			year, ok = number(3)
			year += now.Year() / 1000 * 1000
		case "Y":
			year, ok = number(1)
			year += now.Year() / 10 * 10
		case "AD", "A.D.", "BC", "B.C.": // years before the first one have no date
			ok = false
			for _, w := range []string{"A.D.", "AD"} {
				if len(text)-at >= len(w) && strings.EqualFold(text[at:at+len(w)], w) {
					ok = true
					at += len(w)
					break
				}
			}
		case "RR":
			year, ok = number(2)
			year = nearYear(year, now)
		case "MM":
			month, ok = number(2)
		case "MON", "MONTH":
			short := 0
			if name == "MON" {
				short = 3
			}
			month, ok = word(func(i int) string { return time.Month(i + 1).String() }, 12, short)
			month++
		case "DD":
			day, ok = number(2)
		case "DDD":
			days, ok = number(3)
			ok = ok && days > 0
		case "DAY", "DY":
			short := 0
			if name == "DY" {
				short = 3
			}
			_, ok = word(func(i int) string { return time.Weekday(i).String() }, 7, short)
		case "HH24":
			hour, ok = number(2)
		case "HH", "HH12":
			hour, ok = number(2)
			ok = ok && hour >= 1 && hour <= 12
			if half == "" {
				half = "AM"
			}
		case "MI":
			minute, ok = number(2)
		case "SS":
			second, ok = number(2)
		case "AM", "PM", "A.M.", "P.M.":
			rest := strings.ToUpper(text[at:])
			ok = false
			for _, w := range []string{"A.M.", "P.M.", "AM", "PM"} {
				if strings.HasPrefix(rest, w) {
					half, ok = w[:1]+"M", true
					at += len(w)
					break
				}
			}
		default: // FF
			from, most := at, 6
			if len(name) == 3 {
				most = int(name[2] - '0')
			}
			var n int
			n, ok = number(most)
			for k := at - from; k < 9; k++ {
				n *= 10
			}
			nanos, scale = n, max(scale, most)
		}
		if !ok {
			return t, 0, false, nil
		}
	}
	if skip(); at < len(text) {
		return t, 0, false, nil
	}
	if half == "AM" && hour == 12 {
		hour = 0
	} else if half == "PM" && hour < 12 {
		hour += 12
	}
	if days > 0 {
		month, day = 1, days
	}
	t = time.Date(year, time.Month(month), day, hour, minute, second, nanos, time.UTC)
	valid = t.Hour() == hour && t.Minute() == minute && t.Second() == second && t.Year() == year && (days > 0 || int(t.Month()) == month && t.Day() == day)
	return t, scale, valid, nil
}

// nearYear returns the year with two digits that is nearest.
func nearYear(year int, now time.Time) int {
	century := now.Year() / 100 * 100
	switch this := now.Year() % 100; {
	case year < 50 && this >= 50:
		century += 100
	case year >= 50 && this < 50:
		century -= 100
	}
	return century + year
}

func badFormat(at, function string) error {
	return mysql.NewError(3047, "Invalid argument error: date format not recognized at "+at+" in function "+function+".")
}

// toNumberBy reads a number, of which format tells the form.
func toNumberBy(text, format string) (float64, bool) {
	text = strings.TrimSpace(text)
	if format == "" {
		n, err := strconv.ParseFloat(text, 64)
		return n, err == nil && !math.IsInf(n, 0) && !math.IsNaN(n)
	}
	f, sign := strings.ToUpper(format), 1.0
	if strings.Trim(f, "X") == "" {
		n, err := strconv.ParseUint(text, 16, 64)
		return float64(n), err == nil && len(text) <= len(f)
	}
	if strings.HasSuffix(f, "MI") || strings.HasSuffix(f, "S") {
		f = strings.TrimSuffix(strings.TrimSuffix(f, "MI"), "S")
		if strings.HasSuffix(text, "-") {
			sign = -1
		}
		text = strings.TrimRight(text, "+-")
	} else {
		f = strings.TrimPrefix(f, "S")
		if strings.HasPrefix(text, "-") {
			sign = -1
		}
		text = strings.TrimLeft(text, "+-")
	}
	if strings.HasPrefix(f, "$") {
		f, text = f[1:], strings.TrimPrefix(text, "$")
	}
	f, text = strings.NewReplacer("G", ",", "D", ".", "0", "9").Replace(f), strings.TrimSpace(text)
	if strings.Trim(f, "9,.") != "" || strings.Count(f, ".") > 1 {
		return 0, false
	}
	whole, part, _ := strings.Cut(f, ".")
	left, right, _ := strings.Cut(text, ".")
	if len(right) > len(part) || len(left) > len(whole) {
		return 0, false
	}
	for i, c := range left { // the groups are counted from the end
		if (c == ',') != (whole[len(whole)-len(left)+i] == ',') {
			return 0, false
		}
	}
	n, err := strconv.ParseFloat(strings.ReplaceAll(left, ",", "")+"."+right+"0", 64)
	return n * sign, err == nil
}
