package store

import (
	"fmt"
	"strconv"
	"strings"
	"time"
)

// A Datetime packs its fields into N so that values sort by time:
// year, month (4 bits), day (5), hour (5), minute (6), second (6), µs (20).
// N = 0 is MySQL's zero date, 0000-00-00 00:00:00. A Date has no time of day.

// DatetimeValue converts t's wall clock time, cut to scale digits of a second.
func DatetimeValue(t time.Time, scale int) Value {
	us := t.Nanosecond() / 1000
	for i, unit := 6, 1; i > scale; i-- {
		unit *= 10
		us -= us % unit
	}
	n := uint64(t.Year())
	for _, f := range [][2]int{{4, int(t.Month())}, {5, t.Day()}, {5, t.Hour()}, {6, t.Minute()}, {6, t.Second()}, {20, us}} {
		n = n<<f[0] | uint64(f[1])
	}
	return Value{K: Datetime, Scale: uint8(scale), N: n}
}

const timeOfDay = 37 // bits

// ToDate cuts the time of day.
func (v Value) ToDate() Value { return Value{K: Date, N: v.N >> timeOfDay << timeOfDay} }

// IsZeroDate reports whether v is 0000-00-00 00:00:00.
func (v Value) IsZeroDate() bool { return v.IsTime() && v.N == 0 }

// Fields returns year, month, day, hour, minute, second and microsecond.
func (v Value) Fields() (f [7]int) {
	n := v.N
	for i, bits := range [...]int{20, 6, 6, 5, 5, 4} {
		f[6-i] = int(n & (1<<bits - 1))
		n >>= bits
	}
	f[0] = int(n)
	return f
}

// Time returns a Datetime as a time in UTC.
func (v Value) Time() time.Time {
	f := v.Fields()
	return time.Date(f[0], time.Month(f[1]), f[2], f[3], f[4], f[5], f[6]*1000, time.UTC)
}

func (v Value) datetimeText() string {
	f := v.Fields()
	s := fmt.Sprintf("%04d-%02d-%02d", f[0], f[1], f[2])
	if v.K == Date {
		return s
	}
	s += fmt.Sprintf(" %02d:%02d:%02d", f[3], f[4], f[5])
	if v.Scale > 0 {
		s += fmt.Sprintf(".%06d", f[6])[:v.Scale+1]
	}
	return s
}

// ParseDatetime converts text like 2026-12-28 17:05:00.25, 2026-12-28 or
// 20261228170500, rounded to scale digits of a second.
func ParseDatetime(s string, scale int) (Value, bool) {
	s = strings.TrimSpace(s)
	if len(s) == 8 || len(s) == 14 {
		if _, err := strconv.ParseUint(s, 10, 64); err == nil {
			d := s[:4] + "-" + s[4:6] + "-" + s[6:8]
			if len(s) == 14 {
				d += " " + s[8:10] + ":" + s[10:12] + ":" + s[12:]
			}
			s = d
		}
	}
	if strings.HasPrefix(s, "0000-00-00") && strings.Trim(s[10:], " T0:.") == "" {
		return Value{K: Datetime, Scale: uint8(scale)}, true
	}
	s = strings.Replace(s, "T", " ", 1)
	for _, layout := range []string{"2006-1-2 15:4:5", "2006-1-2 15:4", "2006-1-2"} { // fractions are accepted implicitly
		t, err := time.Parse(layout, s)
		if err != nil {
			continue
		}
		unit := time.Second
		for range scale {
			unit /= 10
		}
		t = t.Round(unit)
		return DatetimeValue(t, scale), t.Year() <= 9999
	}
	return Value{}, false
}
