package store

import (
	"fmt"
	"strings"
	"time"
)

// A Datetime packs its fields into N so that values sort by time:
// year, month (4 bits), day (5), hour (5), minute (6), second (6), µs (20).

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

// Time returns a Datetime as a time in UTC.
func (v Value) Time() time.Time {
	n := v.N
	next := func(bits int) int {
		f := int(n & (1<<bits - 1))
		n >>= bits
		return f
	}
	us, s, mi, h, d, mo := next(20), next(6), next(6), next(5), next(5), next(4)
	return time.Date(int(n), time.Month(mo), d, h, mi, s, us*1000, time.UTC)
}

func (v Value) datetimeText() string {
	t := v.Time()
	s := fmt.Sprintf("%04d-%02d-%02d %02d:%02d:%02d", t.Year(), t.Month(), t.Day(), t.Hour(), t.Minute(), t.Second())
	if v.Scale > 0 {
		s += fmt.Sprintf(".%06d", t.Nanosecond()/1000)[:v.Scale+1]
	}
	return s
}

// ParseDatetime converts text like 2026-12-28 17:05:00.25 or 2026-12-28,
// rounded to scale digits of a second.
func ParseDatetime(s string, scale int) (Value, bool) {
	s = strings.Replace(strings.TrimSpace(s), "T", " ", 1)
	for _, layout := range []string{"2006-1-2 15:4:5", "2006-1-2"} { // fractions are accepted implicitly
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
