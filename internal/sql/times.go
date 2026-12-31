package sql

import (
	"fmt"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// asTime converts v to a date and time; ok is false for NULL and anything else
// that is not one.
func asTime(v store.Value) (t store.Value, ok bool) {
	if v.IsTime() || v.IsNull() {
		return v, !v.IsNull()
	}
	t, _, ok = store.ParseLooseDatetime(v.String(), 6, false)
	return t, ok
}

// timePart is a function from a date to a number. The zero date has parts but
// is no day on the calendar.
func timePart(calendar bool, high int, f func(v store.Value, a []store.Value) int64) function {
	return dated(1, high, typ{kind: store.Int}, func(a values) store.Value {
		v, ok := asTime(a[0])
		if !ok || calendar && !v.IsRealDate() {
			return store.Value{}
		}
		return store.IntValue(f(v, a))
	})
}

// dated is nullable for functions of a date, for which a text with the zero
// date is wrong if the SQL mode says so.
func dated(low, high int, t typ, f func(a []store.Value) store.Value) function {
	return function{low, high, func(args []*expr) *expr {
		return applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
			if a[0].IsText() && e.execution != nil && e.session != nil && e.session.modes.noZeroDate {
				if v, ok := asTime(a[0]); ok && (v.IsZeroDate() || t.kind == store.Date && !v.IsRealDate()) {
					return store.Value{}, nil
				}
			}
			if a[0].K == store.Time && e.execution != nil {
				a = slices.Clone(a)
				a[0] = store.DatetimeValue(e.clock(), 0) // the time is one of today
			}
			return f(a), nil
		})
	}}
}

func fieldOf(i int) function {
	return timePart(false, 1, func(v store.Value, _ []store.Value) int64 { return int64(v.Fields()[i]) })
}

func modeOf(a []store.Value) int {
	if len(a) > 1 {
		return int(whole(a[1]) & 7)
	}
	return 0
}

var dateType = typ{kind: store.Date}

var timeFunctions = map[string]function{
	"year": timePart(false, 1, func(v store.Value, _ []store.Value) int64 { return int64(v.Fields()[0]) }), "month": fieldOf(1), "dayofmonth": fieldOf(2), "hour": fieldOf(3), "minute": fieldOf(4),
	"second": fieldOf(5), "microsecond": fieldOf(6),
	"quarter":    timePart(false, 1, func(v store.Value, _ []store.Value) int64 { return int64(v.Fields()[1]+2) / 3 }),
	"dayofweek":  timePart(true, 1, func(v store.Value, _ []store.Value) int64 { return int64(v.Time().Weekday()) + 1 }),
	"weekday":    timePart(true, 1, func(v store.Value, _ []store.Value) int64 { return int64(v.Time().Weekday()+6) % 7 }),
	"dayofyear":  timePart(true, 1, func(v store.Value, _ []store.Value) int64 { return int64(v.Time().YearDay()) }),
	"to_days":    timePart(true, 1, func(v store.Value, _ []store.Value) int64 { return dayNumber(v.Time()) }),
	"weekofyear": timePart(true, 1, func(v store.Value, _ []store.Value) int64 { _, w := weekOf(v.Time(), 3); return int64(w) }),
	"week": timePart(true, 2, func(v store.Value, a []store.Value) int64 {
		_, w := weekOf(v.Time(), modeOf(a))
		return int64(w)
	}),
	"yearweek": timePart(true, 2, func(v store.Value, a []store.Value) int64 {
		y, w := weekOf(v.Time(), modeOf(a)|2)
		return int64(y*100 + w)
	}),
	"date": dated(1, 1, dateType, func(a values) store.Value {
		if v, ok := asTime(a[0]); ok {
			return v.ToDate()
		}
		return store.Value{}
	}),
	"last_day": nullable(1, 1, dateType, func(a values) store.Value {
		v, ok := asTime(a[0])
		if !ok || !v.IsRealDate() {
			return store.Value{}
		}
		t := v.Time()
		return store.DatetimeValue(time.Date(t.Year(), t.Month()+1, 0, 0, 0, 0, 0, time.UTC), 0).ToDate()
	}),
	"datediff": nullable(2, 2, typ{kind: store.Int}, func(a values) store.Value {
		x, ok1 := asTime(a[0])
		y, ok2 := asTime(a[1])
		if !ok1 || !ok2 || x.IsZeroDate() || y.IsZeroDate() {
			return store.Value{}
		}
		return store.IntValue(dayNumber(x.Time()) - dayNumber(y.Time()))
	}),
	"date_format": {2, 2, func(args []*expr) *expr {
		return applyIn(typ{kind: store.String, length: 64}, true, args, func(e *env, a []store.Value) (store.Value, error) {
			v, ok := asTime(a[0])
			if !ok {
				return store.Value{}, nil
			}
			format := a[1].String()
			if e.execution != nil && e.session.maria() && strings.Contains(strings.ToLower(format), "%z") {
				format = e.session.withZone(format, v)
			}
			return formatTime(v, format), nil
		})
	}},
	"unix_timestamp": {1, 1, func(args []*expr) *expr {
		t := typ{kind: store.Int}
		if args[0].kind == store.Datetime && args[0].scale > 0 {
			t = typ{kind: store.Decimal, length: 12 + args[0].scale, scale: args[0].scale}
		} else if args[0].isText() {
			scale := 6
			if known := args[0].known; known != nil {
				_, fraction, _ := strings.Cut(known.S, ".")
				if scale = min(len(fraction), 6); !known.IsNull() {
					if _, ok := asTime(*known); !ok {
						scale = 6
					}
				}
			}
			if scale > 0 {
				t = typ{kind: store.Decimal, length: 12 + scale, scale: scale}
			}
		}
		return applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
			v, ok := asTime(a[0])
			if ok {
				v = e.session.utc(v)
			}
			if e.execution != nil && e.session.maria() && (!ok || !v.IsRealDate() || v.Time().Unix() < 0 || v.Time().Unix() > math.MaxUint32) {
				return store.Value{}, nil
			}
			if !ok || !v.IsRealDate() || v.Time().Unix() < 0 || v.Time().Unix() > lastUnixTime {
				return t.whole(0), nil
			}
			if t.scale > 0 {
				d, _ := store.IntValue(v.Time().UnixMicro()).ToDecimal()
				d.Scale = 6
				return d.Rescale(t.scale), nil
			}
			return store.IntValue(v.Time().Unix()), nil
		})
	}},
	"from_unixtime": {1, 2, func(args []*expr) *expr {
		t := typ{kind: store.Datetime, scale: min(args[0].scale, 6)}
		if args[0].isText() || args[0].kind == store.Float {
			t.scale = 6
		}
		if len(args) == 2 {
			t = typ{kind: store.String, length: 64}
		}
		return applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
			f := toNumber(a[0]).Float()
			if f < 0 || f > lastUnixTime || e.execution != nil && e.session.maria() && f >= math.MaxUint32+1 {
				return store.Value{}, nil
			}
			at := time.Unix(whole(store.FloatValue(math.Floor(f))), int64(math.Mod(f, 1)*1e6+0.5)*1000).UTC()
			if e.session != nil && e.session.zone != nil {
				at = wallClock(at.In(e.session.zone))
			}
			if len(a) == 2 {
				return formatTime(store.DatetimeValue(at, 6), a[1].String()), nil
			}
			return store.DatetimeValue(at, t.scale), nil
		})
	}},
}

// lastUnixTime is the end of what MySQL converts from and to seconds, in 3001.
const lastUnixTime = 32536771199

// dayNumber counts days as TO_DAYS() does.
func dayNumber(t time.Time) int64 {
	return time.Date(t.Year(), t.Month(), t.Day(), 0, 0, 0, 0, time.UTC).Unix()/86400 + 719528
}

// weekOf returns the number of t's week and the year it belongs to. Bit 0 of
// mode makes weeks start on Monday, bit 1 counts the days before week 1 to the
// previous year, and bit 2 selects how week 1 is found, see WEEK() in the MySQL
// manual.
func weekOf(t time.Time, mode int) (year, week int) {
	mondayFirst, weekYear, fullFirst := mode&1 != 0, mode&2 != 0, mode&4 != 0
	if !mondayFirst {
		fullFirst = !fullFirst
	}
	daysIn := func(year int) int { return time.Date(year, 12, 31, 0, 0, 0, 0, time.UTC).YearDay() }
	year = t.Year()
	first := int(time.Date(year, 1, 1, 0, 0, 0, 0, time.UTC).Weekday()) // of the year
	if mondayFirst {
		first = (first + 6) % 7
	}
	day, start := t.YearDay()-1, 0
	short := func(weekday int) bool { return fullFirst && weekday != 0 || !fullFirst && weekday >= 4 }
	if t.Month() == time.January && t.Day() <= 7-first {
		if !weekYear && short(first) {
			return year, 0
		}
		weekYear = true
		year--
		days := daysIn(year)
		start = -days
		first = (first + 53*7 - days) % 7
	}
	days := day - (start - first)
	if short(first) {
		days = day - (start + 7 - first)
	}
	if weekYear && days >= 52*7 {
		next := (first + daysIn(year)) % 7
		if !short(next) {
			return year + 1, 1
		}
	}
	return year, days/7 + 1
}

func ordinal(n int) string {
	suffix := "th"
	if n%100 < 11 || n%100 > 13 {
		switch n % 10 {
		case 1:
			suffix = "st"
		case 2:
			suffix = "nd"
		case 3:
			suffix = "rd"
		}
	}
	return strconv.Itoa(n) + suffix
}

// formatTime implements DATE_FORMAT.
func formatTime(v store.Value, format string) store.Value {
	f := v.Fields()
	t := v.Time()
	hour12 := (f[3]+11)%12 + 1
	half := "AM"
	if f[3] >= 12 {
		half = "PM"
	}
	var b strings.Builder
	for i := 0; i < len(format); i++ {
		if format[i] != '%' || i+1 == len(format) {
			b.WriteByte(format[i])
			continue
		}
		i++
		c := format[i]
		if (v.IsZeroDate() || f[1] == 0 || f[0] == 0 && c != 'b' && c != 'M') && strings.IndexByte("abMWjUuVvXxw", c) >= 0 {
			return store.Value{} // there is no such day
		}
		switch c {
		case 'a':
			b.WriteString(t.Weekday().String()[:3])
		case 'b':
			b.WriteString(t.Month().String()[:3])
		case 'c':
			b.WriteString(strconv.Itoa(f[1]))
		case 'D':
			b.WriteString(ordinal(f[2]))
		case 'd':
			fmt.Fprintf(&b, "%02d", f[2])
		case 'e':
			b.WriteString(strconv.Itoa(f[2]))
		case 'f':
			fmt.Fprintf(&b, "%06d", f[6])
		case 'H':
			fmt.Fprintf(&b, "%02d", f[3])
		case 'h', 'I':
			fmt.Fprintf(&b, "%02d", hour12)
		case 'i':
			fmt.Fprintf(&b, "%02d", f[4])
		case 'j':
			fmt.Fprintf(&b, "%03d", t.YearDay())
		case 'k':
			b.WriteString(strconv.Itoa(f[3]))
		case 'l':
			b.WriteString(strconv.Itoa(hour12))
		case 'M':
			b.WriteString(t.Month().String())
		case 'm':
			fmt.Fprintf(&b, "%02d", f[1])
		case 'p':
			b.WriteString(half)
		case 'r':
			fmt.Fprintf(&b, "%02d:%02d:%02d %s", hour12, f[4], f[5], half)
		case 'S', 's':
			fmt.Fprintf(&b, "%02d", f[5])
		case 'T':
			fmt.Fprintf(&b, "%02d:%02d:%02d", f[3], f[4], f[5])
		case 'U', 'u', 'V', 'v':
			_, w := weekOf(t, map[byte]int{'U': 0, 'u': 1, 'V': 2, 'v': 3}[c])
			fmt.Fprintf(&b, "%02d", w)
		case 'X', 'x':
			y, _ := weekOf(t, map[byte]int{'X': 2, 'x': 3}[c])
			fmt.Fprintf(&b, "%04d", y)
		case 'W':
			b.WriteString(t.Weekday().String())
		case 'w':
			b.WriteString(strconv.Itoa(int(t.Weekday())))
		case 'Y':
			fmt.Fprintf(&b, "%04d", f[0])
		case 'y':
			fmt.Fprintf(&b, "%02d", f[0]%100)
		default:
			b.WriteByte(c)
		}
	}
	return store.StringValue(b.String())
}

// units maps the units of INTERVAL to months or microseconds.
var units = map[ast.TimeUnitType]struct{ months, us int64 }{
	ast.TimeUnitMicrosecond: {0, 1}, ast.TimeUnitSecond: {0, 1e6}, ast.TimeUnitMinute: {0, 60e6}, ast.TimeUnitHour: {0, 3600e6},
	ast.TimeUnitDay: {0, 86400e6}, ast.TimeUnitWeek: {0, 7 * 86400e6},
	ast.TimeUnitMonth: {1, 0}, ast.TimeUnitQuarter: {3, 0}, ast.TimeUnitYear: {12, 0},
}

// compoundUnits are the units whose amounts have several fields, such as
// '1:30' HOUR_MINUTE. Each is described by the units of its fields.
var compoundUnits = map[ast.TimeUnitType][]ast.TimeUnitType{
	ast.TimeUnitYearMonth: {ast.TimeUnitYear, ast.TimeUnitMonth}, ast.TimeUnitDayHour: timeFields[:2], ast.TimeUnitDayMinute: timeFields[:3],
	ast.TimeUnitDaySecond: timeFields[:4], ast.TimeUnitDayMicrosecond: timeFields, ast.TimeUnitHourMinute: timeFields[1:3],
	ast.TimeUnitHourSecond: timeFields[1:4], ast.TimeUnitHourMicrosecond: timeFields[1:], ast.TimeUnitMinuteSecond: timeFields[2:4],
	ast.TimeUnitMinuteMicrosecond: timeFields[2:], ast.TimeUnitSecondMicrosecond: timeFields[3:],
}

var timeFields = []ast.TimeUnitType{ast.TimeUnitDay, ast.TimeUnitHour, ast.TimeUnitMinute, ast.TimeUnitSecond, ast.TimeUnitMicrosecond}

// compoundAmount adds up the fields of text in the unit that they all share,
// months or microseconds. The last fields count if some are missing.
func compoundAmount(text string, fields []ast.TimeUnitType) (sum int64) {
	parts := strings.FieldsFunc(text, func(r rune) bool { return r < '0' || r > '9' })
	if len(parts) > len(fields) {
		parts = parts[:len(fields)]
	}
	fields = fields[len(fields)-len(parts):]
	for i, p := range parts {
		if fields[i] == ast.TimeUnitMicrosecond { // digits after a point
			p = (p + "000000")[:6]
		}
		n, _ := strconv.ParseInt(p, 10, 32)
		u := units[fields[i]]
		sum += n * (u.months + u.us)
	}
	if strings.HasPrefix(strings.TrimSpace(text), "-") {
		return -sum
	}
	return sum
}

// interval compiles the functions that take a unit of time. It returns nil if
// their number of arguments is wrong.
func (s *scope) interval(name string, x *ast.FuncCallExpr) (*expr, error) {
	var unit *ast.TimeUnitExpr
	var rest []ast.ExprNode
	for _, a := range x.Args {
		if u, isUnit := a.(*ast.TimeUnitExpr); isUnit {
			unit = u
		} else {
			rest = append(rest, a)
		}
	}
	if unit == nil {
		return nil, nil
	}
	args, err := s.compileAll(rest)
	if err != nil {
		return nil, err
	}
	for i, a := range args {
		if a.isAddress() && name != "timestampdiff" && name != "extract" && i == 0 {
			return nil, noInterval(a.typ)
		}
		args[i] = addressText(a)
	}
	u, known := units[unit.Unit]
	fields := compoundUnits[unit.Unit]
	switch {
	case known:
	case name == "extract" && len(args) == 1:
		return extractParts(args[0], fields), nil
	case fields == nil || len(args) != 2 || strings.HasPrefix(name, "timestamp"):
		return nil, unsupported("the unit " + unit.Unit.String() + " here")
	default:
		u = units[ast.TimeUnitMicrosecond]
		if unit.Unit == ast.TimeUnitYearMonth {
			u = units[ast.TimeUnitMonth]
		}
		args[1] = apply(typ{kind: store.Int}, true, []*expr{args[1]}, func(a []store.Value) (store.Value, error) {
			return store.IntValue(compoundAmount(a[0].String(), fields)), nil
		})
	}
	if name == "extract" {
		if len(args) != 1 {
			return nil, nil
		}
		part := strings.ToLower(unit.Unit.String())
		if part == "day" {
			part = "dayofmonth"
		}
		e := functions[part].compile(args)
		if part != "hour" && part != "minute" && part != "second" && part != "microsecond" || args[0].isTime() {
			return e, nil
		}
		return apply(e.typ, true, []*expr{e, args[0]}, func(a []store.Value) (store.Value, error) {
			if t, ok := asClock(a[1]); ok && t.Int() < 0 {
				return store.IntValue(-a[0].Int()), nil
			}
			return a[0], nil
		}), nil
	}
	if len(args) != 2 {
		return nil, nil
	}
	if name == "timestampdiff" {
		return apply(typ{kind: store.Int}, true, args, func(a []store.Value) (store.Value, error) {
			from, ok1 := asTime(a[0])
			to, ok2 := asTime(a[1])
			if !ok1 || !ok2 || from.IsZeroDate() || to.IsZeroDate() {
				return store.Value{}, nil
			}
			return store.IntValue(timeBetween(from.Time(), to.Time(), u.months, u.us)), nil
		}), nil
	}
	negative := name == "date_sub" || name == "subdate"
	if name == "timestampadd" {
		args[0], args[1] = args[1], args[0]
	}
	// Dates remain dates unless hours or less are added; text remains text.
	day := u.months > 0 || u.us%86400e6 == 0
	t := typ{kind: store.Datetime, scale: min(args[0].scale, 6)}
	switch {
	case args[0].kind == store.Date && day:
		t.kind = store.Date
	case args[0].kind == store.Time && !day:
		t.kind = store.Time
		if u.us == 1 && (fields == nil || fields[len(fields)-1] == ast.TimeUnitMicrosecond) || u.us == 1e6 && (args[1].scale > 0 || args[1].isText() || args[1].kind == store.Float) {
			t.scale = secondsScale(u.us, args)
		}
		return apply(t, true, args, func(a []store.Value) (store.Value, error) {
			f := toNumber(a[1])
			n := f.Float()
			if u.us != 1e6 {
				n = float64(whole(f))
			}
			if negative {
				n = -n
			}
			us := float64(a[0].Int()) + n*float64(u.us)
			if math.Abs(us) >= 839*3600e6 {
				return store.Value{}, nil
			}
			return store.TimeValue(int64(math.Round(us)), t.scale), nil
		}), nil
	case args[0].kind == store.Time:
		return applyIn(t, true, args, func(e *env, a []store.Value) (store.Value, error) {
			n := whole(a[1])
			if negative {
				n = -n
			}
			today := e.clock()
			at := time.Date(today.Year(), today.Month(), today.Day(), 0, 0, 0, 0, time.UTC).Add(time.Duration(a[0].Int()) * time.Microsecond)
			if u.months > 0 {
				at = addMonths(at, n*u.months)
			} else {
				at = at.AddDate(0, 0, int(n*u.us/86400e6))
			}
			if n > 4e6 || n < -4e6 || at.Year() < 1 || at.Year() > 9999 {
				return store.Value{}, nil
			}
			return store.DatetimeValue(at, t.scale), nil
		}), nil
	case args[0].isTime() && u.us > 0 && (u.us == 1 && (fields == nil || fields[len(fields)-1] == ast.TimeUnitMicrosecond) || u.us == 1e6 && (args[1].scale > 0 || args[1].isText() || args[1].kind == store.Float)):
		t.scale = secondsScale(u.us, args)
	case !args[0].isTime():
		t = typ{kind: store.String, length: 26}
	}
	maria := s.session.maria()
	return apply(t, true, args, func(a []store.Value) (store.Value, error) {
		v, ok := asTime(a[0])
		if !ok || !v.IsRealDate() {
			return store.Value{}, nil
		}
		at := v.Time()
		if u.months > 0 {
			n := whole(a[1])
			if negative {
				n = -n
			}
			if n > 120000 || n < -120000 {
				return store.Value{}, nil
			}
			at = addMonths(at, n*u.months)
		} else {
			f := toNumber(a[1])
			n := f.Float()
			if u.us != 1e6 { // only seconds can have a fraction
				n = float64(whole(f))
			}
			if negative {
				n = -n
			}
			if n *= float64(u.us); math.Abs(n) > 4e17 {
				return store.Value{}, nil
			}
			us := int64(math.Round(n))
			at = at.AddDate(0, 0, int(us/86400e6)).Add(time.Duration(us%86400e6) * time.Microsecond)
		}
		if at.Year() < 1 || at.Year() > 9999 {
			return store.Value{}, nil
		}
		if t.kind == store.String {
			out := store.DatetimeValue(at, 6)
			digits := strings.TrimSpace(a[0].String())
			if day && !strings.Contains(digits, ":") && (len(digits) < 12 || strings.Trim(digits, "0123456789") != "") {
				return store.StringValue(out.ToDate().String()), nil
			}
			if text := strings.TrimSuffix(out.String(), ".000000"); !maria || a[1].K == store.String || u.us == 1 {
				return store.StringValue(text), nil
			}
			// MariaDB shows no more digits than there were.
			scale := int(a[1].Scale)
			if _, fraction, _ := strings.Cut(digits, "."); a[1].K != store.Decimal || len(fraction) > scale {
				scale = len(fraction)
			}
			return store.StringValue(store.DatetimeValue(at, min(scale, 6)).String()), nil
		}
		out := store.DatetimeValue(at, t.scale)
		if t.kind == store.Date {
			out = out.ToDate()
		}
		return out, nil
	}), nil
}

// extractParts implements EXTRACT with a unit of several fields, which stand
// side by side in the result.
func extractParts(e *expr, fields []ast.TimeUnitType) *expr {
	return applyIn(typ{kind: store.Int}, true, []*expr{e}, func(x *env, a []store.Value) (store.Value, error) {
		v := a[0]
		if fields[0] == ast.TimeUnitYear {
			if v.K == store.Time && x.execution != nil {
				v = store.DatetimeValue(x.clock(), 0)
			}
			t, ok := asTime(v)
			if !ok {
				return store.Value{}, nil
			}
			f := t.Fields()
			return store.IntValue(int64(f[0]*100 + f[1])), nil
		}
		var part [5]int64
		negative := false
		if v.IsText() {
			if t, rest, ok := store.ParseLooseDatetime(v.S, 6, false); ok && rest == "" && t.IsRealDate() && strings.Count(v.S, "-") == 2 {
				v = t
			}
		}
		if v.K == store.Date {
			return store.IntValue(0), nil // midnight
		}
		if v.IsTime() {
			f := v.Fields()
			if !a[0].IsText() {
				f[2] = 0 // taken as a time of day
			}
			part = [5]int64{int64(f[2]), int64(f[3]), int64(f[4]), int64(f[5]), int64(f[6])}
		} else {
			t, ok := asClock(v)
			if !ok {
				return store.Value{}, nil
			}
			us := t.Int()
			if negative = us < 0; negative {
				us = -us
			}
			part = [5]int64{0, us / 3600e6, us / 60e6 % 60, us / 1e6 % 60, us % 1e6}
		}
		n := int64(0)
		for i, unit := range timeFields {
			if !slices.Contains(fields, unit) {
				continue
			}
			if unit == ast.TimeUnitMicrosecond {
				n *= 10000
			}
			n = n*100 + part[i]
		}
		if negative {
			n = -n
		}
		return store.IntValue(n), nil
	})
}

// addMonths keeps the day of the month if the new month has it, else takes its
// last day.
func addMonths(t time.Time, n int64) time.Time {
	first := time.Date(t.Year(), t.Month()+time.Month(n), 1, t.Hour(), t.Minute(), t.Second(), t.Nanosecond(), time.UTC)
	last := time.Date(first.Year(), first.Month()+1, 0, 0, 0, 0, 0, time.UTC).Day()
	return first.AddDate(0, 0, min(t.Day(), last)-1)
}

// timeBetween counts the complete units from one time to another.
func timeBetween(from, to time.Time, months, us int64) int64 {
	if to.Before(from) {
		return -timeBetween(to, from, months, us)
	}
	if months == 0 {
		return (to.UnixMicro() - from.UnixMicro()) / us
	}
	n := int64(to.Year()-from.Year())*12 + int64(to.Month()-from.Month())
	clock := func(t time.Time) time.Duration {
		return time.Duration(t.Day())*24*time.Hour + t.Sub(time.Date(t.Year(), t.Month(), t.Day(), 0, 0, 0, 0, time.UTC))
	}
	if clock(to) < clock(from) {
		n--
	}
	return n / months
}

// secondsScale returns the number of decimals of a time to which seconds or
// microseconds are added.
func secondsScale(unit int64, args []*expr) int {
	if unit == 1 || args[1].kind != store.Decimal {
		return 6
	}
	return min(max(args[0].scale, args[1].scale), 6)
}

// withZone replaces %z and %Z, which only MariaDB knows, by the offset and the
// name of the time zone at a time.
func (s *Session) withZone(format string, at store.Value) string {
	zone := s.zone
	if zone == nil {
		zone = time.UTC
	}
	t := at.Time()
	name, offset := time.Date(t.Year(), t.Month(), t.Day(), t.Hour(), t.Minute(), t.Second(), 0, zone).Zone()
	sign := '+'
	if offset < 0 {
		sign, offset = '-', -offset
	}
	return strings.NewReplacer("%%", "%%", "%z", fmt.Sprintf("%c%02d%02d", sign, offset/3600, offset/60%60), "%Z", strings.ReplaceAll(name, "%", "%%")).Replace(format)
}
