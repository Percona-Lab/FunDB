package sql

import (
	"fmt"
	"math"
	"strconv"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// timeLiteral compiles DATE'...', TIME'...' and TIMESTAMP'...'.
func (s *scope) timeLiteral(name string, x *ast.FuncCallExpr) (*expr, error) {
	arg, isValue := x.Args[0].(*driver.ValueExpr)
	if !isValue {
		return nil, unsupported("this literal")
	}
	text := arg.GetString()
	fraction := 0
	if _, after, found := strings.Cut(text, "."); found {
		fraction = min(len(after), 6)
	}
	switch {
	case strings.Contains(name, "timestamp") || strings.Contains(name, "datetime"):
		digits := len(strings.TrimLeft(strings.TrimSpace(text), "0123456789"))
		if v, ok := s.looseTime(text, fraction); ok && (strings.ContainsAny(strings.TrimSpace(text), ": T") || len(strings.TrimSpace(text))-digits >= 8) {
			v.K = store.Datetime
			return constant(v), nil
		}
		return nil, wrongTime("DATETIME", text)
	case strings.Contains(name, "date"):
		if v, ok := s.looseTime(text, 0); ok && !strings.Contains(text, ":") {
			return constant(v.ToDate()), nil
		}
		return nil, wrongTime("DATE", text)
	}
	if v, exact, ok := store.ParseTime(text, fraction); ok && exact {
		return constant(v), nil
	}
	return nil, wrongTime("TIME", text)
}

// looseTime parses a literal, in which some modes allow a month or day of 0.
func (s *scope) looseTime(text string, scale int) (store.Value, bool) {
	m := s.session.modes
	v, rest, ok := store.ParseLooseDatetime(text, scale, m.invalid)
	return v, ok && strings.TrimSpace(rest) == "" && (m.invalid || !m.noZeroIn || v.IsRealDate() || v.IsZeroDate())
}

func wrongTime(kind, text string) error {
	return mysql.NewError(mysql.ER_WRONG_VALUE, "Incorrect "+kind+" value: '"+printable(text)+"'")
}

// cutSeconds is cutFraction if the SQL mode asks for it.
func (e *env) cutSeconds(v store.Value, scale int) store.Value {
	if e.execution != nil && e.session.modes.truncate {
		return cutFraction(v, scale)
	}
	return v
}

// asClock converts v to a TIME.
func asClock(v store.Value) (store.Value, bool) {
	switch {
	case v.K == store.Time:
		return v, true
	case v.IsTime():
		return v.TimeOfDay(), true
	case v.IsNull():
		return v, false
	}
	t, _, ok := store.ParseTime(v.String(), 6)
	return t, ok
}

func clockPart(f func(us int64) int64) function {
	return nullable(1, 1, typ{kind: store.Int}, func(a values) store.Value {
		t, ok := asClock(a[0])
		if !ok {
			return store.Value{}
		}
		n := t.Int()
		return store.IntValue(f(max(n, -n)))
	})
}

// fractionOf returns how many digits of a second a result made from t has.
func fractionOf(t typ) int {
	switch {
	case t.isTime() || t.kind == store.Time || t.kind == store.Decimal:
		return min(t.scale, 6)
	case t.isText():
		return 6
	case t.kind == store.Float:
		return 6
	}
	return 0
}

// fractionIn is fractionOf for an argument, which may be a literal.
func fractionIn(e *expr) int {
	if e.known != nil && e.known.IsText() {
		_, digits, _ := strings.Cut(e.known.S, ".")
		return min(len(digits)-len(strings.TrimLeft(digits, "0123456789")), 6)
	}
	return fractionOf(e.typ)
}

// shortened leaves out the fraction of a text if it is zero.
func shortened(v store.Value) string { return strings.TrimSuffix(v.String(), ".000000") }

func isDateTimeText(s string) bool {
	return strings.Count(s, "-") >= 2 && !strings.HasPrefix(strings.TrimSpace(s), "-")
}

// addClock is ADDTIME and, with sign -1, SUBTIME.
func addClock(sign int64) function {
	return function{2, 2, func(args []*expr) *expr {
		scale := max(fractionIn(args[0]), fractionIn(args[1]))
		t := typ{kind: store.String, length: 26}
		switch args[0].kind {
		case store.Datetime, store.Date:
			t = typ{kind: store.Datetime, scale: scale}
		case store.Time:
			t = typ{kind: store.Time, scale: scale}
		}
		return applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
			if a[1].IsText() && isDateTimeText(a[1].S) && strings.Contains(a[1].S, ":") && (e.execution == nil || e.session == nil || e.session.compat == store.MySQL97) {
				if v, ok := asTime(a[1]); ok {
					a = []store.Value{a[0], v.TimeOfDay()}
				}
			}
			if a[1].IsTime() || a[1].IsText() && isDateTimeText(a[1].S) {
				return store.Value{}, nil
			}
			by, ok := asClock(a[1])
			if !ok {
				return store.Value{}, nil
			}
			n := sign * by.Int()
			if a[0].IsTime() || a[0].IsText() && isDateTimeText(a[0].S) {
				v, ok := asTime(a[0])
				if !ok || !v.IsRealDate() {
					return store.Value{}, nil
				}
				at := v.Time().Add(time.Duration(n) * time.Microsecond)
				if at.Year() < 1 || at.Year() > 9999 {
					return store.Value{}, nil
				}
				if t.kind == store.String {
					return store.StringValue(shortened(store.DatetimeValue(at, 6))), nil
				}
				return store.DatetimeValue(at, scale), nil
			}
			v, ok := asClock(a[0])
			if !ok {
				return store.Value{}, nil
			}
			if t.kind == store.String {
				return store.StringValue(shortened(store.TimeValue(v.Int()+n, 6))), nil
			}
			return store.TimeValue(v.Int()+n, scale), nil
		})
	}}
}

func daysToDate(n int64) store.Value {
	if n < 366 || n > 3652424 {
		return store.Value{K: store.Date}
	}
	return store.DatetimeValue(time.Unix((n-719528)*86400, 0).UTC(), 0).ToDate()
}

// periodMonths converts YYMM or YYYYMM to a number of months.
func periodMonths(p int64) (int64, bool) {
	year, month := p/100, p%100
	if p <= 0 || month < 1 || month > 12 {
		return 0, false
	}
	if year < 70 {
		year += 2000
	} else if year < 100 {
		year += 1900
	}
	return year*12 + month - 1, true
}

func nowPart(kind store.Kind, scale int) *expr {
	return &expr{typ: typ{kind: kind, scale: scale, notNull: true}, src: -1, eval: func(e *env) (store.Value, error) {
		v := store.DatetimeValue(e.clock(), scale)
		if kind == store.Time {
			return v.TimeOfDay(), nil
		}
		return v, nil
	}}
}

var clockFunctions map[string]function

func defineClockFunctions() {
	timeType := typ{kind: store.Time, scale: 6}
	clockFunctions = map[string]function{
		"hour":        clockPart(func(us int64) int64 { return us / 3600e6 }),
		"minute":      clockPart(func(us int64) int64 { return us / 60e6 % 60 }),
		"second":      clockPart(func(us int64) int64 { return us / 1e6 % 60 }),
		"microsecond": clockPart(func(us int64) int64 { return us % 1e6 }),
		"time": {1, 1, func(args []*expr) *expr {
			t := typ{kind: store.Time, scale: fractionIn(args[0])}
			return apply(t, true, args, func(a []store.Value) (store.Value, error) {
				v, ok := asClock(a[0])
				if !ok {
					return store.Value{}, nil
				}
				return store.TimeValue(v.Int(), t.scale), nil
			})
		}},
		"timestamp": {1, 2, func(args []*expr) *expr {
			t := typ{kind: store.Datetime, scale: fractionIn(args[0])}
			if len(args) == 2 {
				t.scale = max(t.scale, fractionIn(args[1]))
			}
			return applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
				if a[0].K == store.Time {
					y, m, d := e.clock().Date()
					a[0] = store.DatetimeValue(time.Date(y, m, d, 0, 0, 0, 0, time.UTC).Add(time.Duration(a[0].Int())*time.Microsecond), t.scale)
				}
				v, ok := asTime(a[0])
				if !ok {
					return store.Value{}, nil
				}
				if len(a) == 1 || v.IsZeroDate() {
					v.K, v.Scale = store.Datetime, uint8(t.scale)
					return v, nil
				}
				by, ok := asClock(a[1])
				if !ok {
					return store.Value{}, nil
				}
				at := v.Time().Add(time.Duration(by.Int()) * time.Microsecond)
				if at.Year() > 9999 {
					return store.Value{}, nil
				}
				return store.DatetimeValue(at, t.scale), nil
			})
		}},
		"time_to_sec": number(1, 1, nil),
		"sec_to_time": {1, 1, func(args []*expr) *expr {
			t := typ{kind: store.Time, scale: fractionIn(args[0])}
			return applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
				f := e.cutSeconds(toNumber(a[0]), t.scale).Float()
				return store.TimeValue(int64(math.Round(min(max(f, -4e6), 4e6)*1e6)), t.scale), nil
			})
		}},
		"maketime": {3, 3, func(args []*expr) *expr {
			t := typ{kind: store.Time, scale: fractionIn(args[2])}
			return applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
				h, m, s := whole(a[0]), whole(a[1]), e.cutSeconds(toNumber(a[2]), t.scale).Float()
				if m < 0 || m > 59 || s < 0 || s >= 60 {
					return store.Value{}, nil
				}
				neg := h < 0
				us := (min(max(h, -h), 1000)*3600+m*60)*1e6 + int64(math.Round(s*1e6))
				if neg {
					us = -us
				}
				return store.TimeValue(us, t.scale), nil
			})
		}},
		"makedate": nullable(2, 2, dateType, func(a values) store.Value {
			y, d := whole(a[0]), whole(a[1])
			if y < 0 || y > 9999 || d <= 0 {
				return store.Value{}
			}
			if y < 70 {
				y += 2000
			} else if y < 100 {
				y += 1900
			}
			t := time.Date(int(y), 1, 1, 0, 0, 0, 0, time.UTC).AddDate(0, 0, int(min(d, 4e6))-1)
			if t.Year() > 9999 {
				return store.Value{}
			}
			return store.DatetimeValue(t, 0).ToDate()
		}),
		"timediff": {2, 2, func(args []*expr) *expr {
			t := typ{kind: store.Time, scale: max(fractionIn(args[0]), fractionIn(args[1]))}
			return apply(t, true, args, func(a []store.Value) (store.Value, error) {
				dated := func(v store.Value) bool { return v.IsTime() || v.IsText() && isDateTimeText(v.S) }
				if dated(a[0]) != dated(a[1]) {
					return store.Value{}, nil
				}
				if dated(a[0]) {
					x, ok1 := asTime(a[0])
					y, ok2 := asTime(a[1])
					if !ok1 || !ok2 {
						return store.Value{}, nil
					}
					return store.TimeValue(x.Time().UnixMicro()-y.Time().UnixMicro(), t.scale), nil
				}
				x, ok1 := asClock(a[0])
				y, ok2 := asClock(a[1])
				if !ok1 || !ok2 {
					return store.Value{}, nil
				}
				return store.TimeValue(x.Int()-y.Int(), t.scale), nil
			})
		}},
		"addtime": addClock(1), "subtime": addClock(-1),
		"from_days": nullable(1, 1, dateType, func(a values) store.Value { return daysToDate(whole(a[0])) }),
		"to_seconds": timePart(true, 1, func(v store.Value, _ []store.Value) int64 {
			return dayNumber(v.Time())*86400 + int64(v.Time().Sub(v.Time().Truncate(24*time.Hour))/time.Second)
		}),
		"period_add": {2, 2, func(args []*expr) *expr {
			return apply(typ{kind: store.Int}, true, args, func(a []store.Value) (store.Value, error) {
				m, ok := periodMonths(whole(a[0]))
				if !ok {
					return store.Value{}, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "period_add")
				}
				m += whole(a[1])
				return store.IntValue(m/12*100 + m%12 + 1), nil
			})
		}},
		"period_diff": {2, 2, func(args []*expr) *expr {
			return apply(typ{kind: store.Int}, true, args, func(a []store.Value) (store.Value, error) {
				x, ok1 := periodMonths(whole(a[0]))
				y, ok2 := periodMonths(whole(a[1]))
				if !ok1 || !ok2 {
					return store.Value{}, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "period_diff")
				}
				return store.IntValue(x - y), nil
			})
		}},
		"dayname": nullable(1, 1, typ{kind: store.String, length: 9}, func(a values) store.Value {
			if v, ok := asTime(a[0]); ok && !v.IsZeroDate() {
				return store.StringValue(v.Time().Weekday().String())
			}
			return store.Value{}
		}),
		"monthname": nullable(1, 1, typ{kind: store.String, length: 9}, func(a values) store.Value {
			if v, ok := asTime(a[0]); ok && v.Fields()[1] > 0 {
				return store.StringValue(time.Month(v.Fields()[1]).String())
			}
			return store.Value{}
		}),
		"time_format": nullable(2, 2, typ{kind: store.String, length: 64}, func(a values) store.Value {
			t, ok := asClock(a[0])
			if !ok || a[1].String() == "" {
				return store.Value{}
			}
			return formatClock(t, a[1].String())
		}),
		"str_to_date": {2, 2, func(args []*expr) *expr {
			t := typ{kind: store.Datetime, scale: 6}
			if args[1].deps == 0 && args[1].isText() { // the format tells the type
				if f, err := args[1].eval(&env{}); err == nil {
					t = formatType(f.String())
				}
			}
			return applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
				v := parseWithFormat(a[0].String(), a[1].String(), t)
				if v.IsNull() && e.execution != nil && e.session != nil {
					my := mysql.NewError(1411, "Incorrect "+strings.ToLower(kindName(t.kind))+" value: '"+printable(a[0].String())+"' for function str_to_date")
					if e.changing && e.session.modes.strict {
						return v, my
					}
					e.warn("Warning", my.Code, my.Message)
				}
				return v, nil
			})
		}},
		"get_format": nullable(2, 2, typ{kind: store.String, length: 17}, func(a values) store.Value {
			f := map[string][3]string{ // DATE, TIME, DATETIME
				"USA": {"%m.%d.%Y", "%h:%i:%s %p", "%Y-%m-%d %H.%i.%s"}, "JIS": {"%Y-%m-%d", "%H:%i:%s", "%Y-%m-%d %H:%i:%s"},
				"ISO": {"%Y-%m-%d", "%H:%i:%s", "%Y-%m-%d %H:%i:%s"}, "EUR": {"%d.%m.%Y", "%H.%i.%s", "%Y-%m-%d %H.%i.%s"},
				"INTERNAL": {"%Y%m%d", "%H%i%s", "%Y%m%d%H%i%s"}}[strings.ToUpper(a[1].String())]
			i, known := map[string]int{"DATE": 0, "TIME": 1, "DATETIME": 2, "TIMESTAMP": 2}[strings.ToUpper(a[0].String())]
			if !known || f[0] == "" {
				return store.Value{}
			}
			return store.StringValue(f[i])
		}),
		"convert_tz": {3, 3, func(args []*expr) *expr {
			t := typ{kind: store.Datetime, scale: min(args[0].scale, 6)}
			if known := args[0].known; known != nil && args[0].isText() {
				_, fraction, _ := strings.Cut(known.S, ".")
				t.scale = min(len(fraction), 6)
			} else if args[0].isText() || args[0].kind == store.Float {
				t.scale = 6
			}
			return apply(t, true, args, func(a []store.Value) (store.Value, error) { return convertZone(a, t.scale), nil })
		}},
	}
	clockFunctions["time_to_sec"] = nullable(1, 1, typ{kind: store.Int}, func(a values) store.Value {
		t, ok := asClock(a[0])
		if !ok {
			return store.Value{}
		}
		return store.IntValue(t.Int() / 1e6)
	})
	_ = timeType
}

// zoneNamed finds a time zone by name or offset.
func zoneNamed(name string) (*time.Location, bool) {
	if strings.EqualFold(name, "SYSTEM") {
		return time.UTC, true
	}
	if name != "" && (name[0] == '+' || name[0] == '-') {
		h, m, found := strings.Cut(name[1:], ":")
		hours, err1 := strconv.Atoi(h)
		minutes, err2 := strconv.Atoi(m)
		if !found || err1 != nil || err2 != nil || minutes > 59 || hours > 14 || hours == 14 && minutes > 0 {
			return nil, false
		}
		offset := hours*3600 + minutes*60
		if name[0] == '-' {
			offset = -offset
		}
		if offset < -(13*3600 + 59*60) {
			return nil, false
		}
		return time.FixedZone(name, offset), true
	}
	if name == "" || strings.EqualFold(name, "local") {
		return nil, false
	}
	z, err := time.LoadLocation(name)
	return z, err == nil
}

// formatClock implements TIME_FORMAT, for which only the parts of a time exist.
func formatClock(v store.Value, format string) store.Value {
	n := v.Int()
	sign := ""
	if n < 0 {
		sign, n = "-", -n
	}
	h, m, s, us := n/3600e6, n/60e6%60, n/1e6%60, n%1e6
	half := "AM"
	if h%24 >= 12 {
		half = "PM"
	}
	var b strings.Builder
	b.WriteString(sign)
	for i := 0; i < len(format); i++ {
		if format[i] != '%' || i+1 == len(format) {
			b.WriteByte(format[i])
			continue
		}
		i++
		switch format[i] {
		case 'f':
			fmt.Fprintf(&b, "%06d", us)
		case 'H':
			fmt.Fprintf(&b, "%02d", h)
		case 'k':
			fmt.Fprintf(&b, "%d", h)
		case 'h', 'I':
			fmt.Fprintf(&b, "%02d", (h%24+11)%12+1)
		case 'l':
			fmt.Fprintf(&b, "%d", (h%24+11)%12+1)
		case 'i':
			fmt.Fprintf(&b, "%02d", m)
		case 'p':
			b.WriteString(half)
		case 'r':
			fmt.Fprintf(&b, "%02d:%02d:%02d %s", (h%24+11)%12+1, m, s, half)
		case 'S', 's':
			fmt.Fprintf(&b, "%02d", s)
		case 'T':
			fmt.Fprintf(&b, "%02d:%02d:%02d", h, m, s)
		case 'c', 'e':
			b.WriteString("0")
		case 'd', 'm', 'y':
			b.WriteString("00")
		case 'Y':
			b.WriteString("0000")
		case 'a', 'b', 'D', 'j', 'M', 'U', 'u', 'V', 'v', 'W', 'w', 'X', 'x':
			return store.Value{}
		default:
			b.WriteByte(format[i])
		}
	}
	return store.StringValue(b.String())
}

// formatType returns the type of STR_TO_DATE with a format.
func formatType(format string) typ {
	var date, clock, fraction bool
	for i := 0; i+1 < len(format); i++ {
		if format[i] != '%' {
			continue
		}
		i++
		switch {
		case strings.IndexByte("aDdbcejMmUuVvWwXxYy", format[i]) >= 0:
			date = true
		case format[i] == 'f':
			fraction, clock = true, true
		case strings.IndexByte("HIhikloprSsT", format[i]) >= 0:
			clock = true
		}
	}
	t := typ{kind: store.Datetime}
	switch {
	case !clock:
		t.kind = store.Date
	case !date:
		t.kind = store.Time
	}
	if fraction {
		t.scale = 6
	}
	return t
}

// parseWithFormat implements STR_TO_DATE.
func parseWithFormat(s, format string, t typ) store.Value {
	null := store.Value{}
	var y, mon, d, h, mi, sec, us, yday, week int64
	weekday, weekMode, half, half12 := int64(-1), -1, 0, false
	at := 0
	number := func(digits int) (int64, bool) {
		from := at
		for at < len(s) && at-from < digits && s[at] >= '0' && s[at] <= '9' {
			at++
		}
		n, err := strconv.ParseInt(s[from:at], 10, 64)
		return n, err == nil
	}
	word := func(match func(w string) (int64, bool)) (int64, bool) {
		from := at
		for at < len(s) && (s[at]|0x20) >= 'a' && (s[at]|0x20) <= 'z' {
			at++
		}
		return match(s[from:at])
	}
	// named finds the only name, or its short form, that begins with a word.
	named := func(first, last int64, name func(int64) string, short bool) func(string) (int64, bool) {
		return func(w string) (found int64, ok bool) {
			for m := first; m <= last; m++ {
				full := name(m)
				if short {
					full = full[:3]
				}
				if strings.EqualFold(full, w) {
					return m, true
				}
				if w != "" && len(w) < len(full) && strings.EqualFold(full[:len(w)], w) {
					if ok {
						return 0, false
					}
					found, ok = m, true
				}
			}
			return found, ok
		}
	}
	month := func(short bool) func(string) (int64, bool) {
		return named(1, 12, func(m int64) string { return time.Month(m).String() }, short)
	}
	day := func(short bool) func(string) (int64, bool) {
		return named(0, 6, func(d int64) string { return time.Weekday(d).String() }, short)
	}
	format = strings.NewReplacer("%T", "%H:%i:%S", "%r", "%h:%i:%S %p").Replace(format)
	for i := 0; i < len(format); i++ {
		if format[i] != '%' && format[i] != ' ' { // spaces match any number of them
			for at < len(s) && s[at] == ' ' {
				at++
			}
		}
		if at >= len(s) {
			break
		}
		if format[i] == ' ' {
			for at < len(s) && s[at] == ' ' {
				at++
			}
			continue
		}
		if format[i] != '%' || i+1 == len(format) {
			if s[at] != format[i] {
				return null
			}
			at++
			continue
		}
		i++
		for at < len(s) && s[at] == ' ' {
			at++
		}
		ok := true
		switch format[i] {
		case 'Y':
			from := at
			if y, ok = number(4); ok && at-from <= 2 {
				y += 2000
				if y >= 2070 {
					y -= 100
				}
			}
		case 'y':
			if y, ok = number(2); ok {
				y += 2000
				if y >= 2070 {
					y -= 100
				}
			}
		case 'm', 'c':
			mon, ok = number(2)
		case 'M':
			mon, ok = word(month(false))
		case 'b':
			mon, ok = word(month(true))
		case 'd', 'e':
			d, ok = number(2)
		case 'D':
			if d, ok = number(2); ok {
				at = min(at+2, len(s))
			}
		case 'H', 'k':
			h, ok = number(2)
		case 'h', 'I', 'l':
			h, ok = number(2)
			half12 = true
			ok = ok && h >= 1 && h <= 12
		case 'i':
			mi, ok = number(2)
		case 'S', 's':
			sec, ok = number(2)
		case 'f':
			from := at
			if us, ok = number(6); ok {
				us *= int64(math.Pow10(6 - (at - from)))
			}
		case 'p':
			if at+2 > len(s) {
				return null
			}
			switch strings.ToUpper(s[at : at+2]) {
			case "AM":
			case "PM":
				half = 12
			default:
				return null
			}
			at += 2
		case 'W':
			weekday, ok = word(day(false))
		case 'a':
			weekday, ok = word(day(true))
		case 'w':
			weekday, ok = number(1)
			ok = ok && weekday < 7
		case 'j':
			yday, ok = number(3)
			ok = ok && yday >= 1 && yday <= 366
		case 'U', 'u', 'V', 'v':
			week, ok = number(2)
			weekMode = map[byte]int{'U': 0, 'u': 1, 'V': 2, 'v': 3}[format[i]]
			ok = ok && week <= 53
		case 'X', 'x':
			y, ok = number(4)
		case '.':
			for at < len(s) && s[at] >= '!' && s[at] <= '/' {
				at++
			}
		case '@':
			for at < len(s) && (s[at]|0x20) >= 'a' && (s[at]|0x20) <= 'z' {
				at++
			}
		case '#':
			for at < len(s) && s[at] >= '0' && s[at] <= '9' {
				at++
			}
		case '%':
			ok = s[at] == '%'
			at++
		default:
			ok = false
		}
		if !ok {
			return null
		}
	}
	if half12 {
		h = h%12 + int64(half)
	} else if half > 0 {
		return null
	}
	if h > 23 && t.kind != store.Time || mi > 59 || sec > 59 || mon > 12 || d > 31 {
		return null
	}
	if yday > 0 {
		date := time.Date(int(y), 1, 1, 0, 0, 0, 0, time.UTC).AddDate(0, 0, int(yday)-1)
		y, mon, d = int64(date.Year()), int64(date.Month()), int64(date.Day())
	}
	if weekMode >= 0 && weekday >= 0 {
		date := time.Date(int(y), 1, 1, 0, 0, 0, 0, time.UTC).AddDate(0, 0, -7)
		for range 385 {
			wy, w := weekOf(date, weekMode)
			if int64(date.Weekday()) == weekday && w == int(week) && wy == int(y) {
				y, mon, d = int64(date.Year()), int64(date.Month()), int64(date.Day())
				break
			}
			date = date.AddDate(0, 0, 1)
		}
	}
	if t.kind == store.Time {
		if y|mon|d != 0 {
			return null
		}
		return store.TimeValue(((h*60+mi)*60+sec)*1e6+us, t.scale)
	}
	if mon == 0 || d == 0 || y == 0 && false {
		return null
	}
	v, ok := store.ParseExactDatetime(fmt.Sprintf("%04d-%02d-%02d %02d:%02d:%02d.%06d", y, mon, d, h, mi, sec, us), t.scale)
	if !ok {
		return null
	}
	if t.kind == store.Date {
		return v.ToDate()
	}
	v.K = store.Datetime
	return v
}

func kindName(k store.Kind) string {
	switch k {
	case store.Date:
		return "DATE"
	case store.Time:
		return "TIME"
	}
	return "DATETIME"
}

func convertZone(a []store.Value, scale int) store.Value {
	v, ok := asTime(a[0])
	from, ok1 := zoneNamed(a[1].String())
	to, ok2 := zoneNamed(a[2].String())
	if !ok || !ok1 || !ok2 || v.IsZeroDate() {
		return store.Value{}
	}
	t := v.Time()
	at := time.Date(t.Year(), t.Month(), t.Day(), t.Hour(), t.Minute(), t.Second(), t.Nanosecond(), from).In(to)
	return store.DatetimeValue(time.Date(at.Year(), at.Month(), at.Day(), at.Hour(), at.Minute(), at.Second(), at.Nanosecond(), time.UTC), scale)
}
