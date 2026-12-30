package store

import (
	"fmt"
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
		s += fmt.Sprintf(".%06d", f[6])[:min(v.Scale, 6)+1]
	}
	return s
}

// ParseDatetime converts text like 2026-12-28 17:05:00.25, 2026-12-28T17:05Z or
// 20261228170500, rounded to scale digits of a second. Like MySQL it takes any
// punctuation between numbers and ignores what follows the last one. A time zone
// offset such as +02:00 is applied, as the session time zone is always UTC.
func ParseDatetime(s string, scale int) (Value, bool) {
	v, _, ok := parseTime(s, scale)
	return v, ok
}

// ParseExactDatetime is ParseDatetime for text without anything after the last
// number.
func ParseExactDatetime(s string, scale int) (Value, bool) {
	v, rest, ok := parseTime(s, scale)
	return v, ok && strings.TrimSpace(rest) == ""
}

// ParseLooseDatetime is ParseDatetime for SQL modes that allow a month or day of
// zero or, if invalid is set, days that a month does not have. It also returns
// what follows the last number.
func ParseLooseDatetime(s string, scale int, invalid bool) (Value, string, bool) {
	v, rest, ok := parseTime(s, scale)
	if ok || v.K != Datetime || strings.TrimSpace(rest) != "" {
		return v, rest, ok
	}
	f := v.Fields()
	return v, rest, f[1] == 0 || f[2] == 0 || invalid
}

// IsRealDate reports whether v is a day of the calendar.
func (v Value) IsRealDate() bool {
	f := v.Fields()
	return f[1] > 0 && f[2] > 0 && (f[2] <= 28 || v.Time().Day() == f[2])
}

func isSpace(c byte) bool { return c == ' ' || c >= '\t' && c <= '\r' }

// parseTime returns a value that is no day of the calendar along with false.
func parseTime(s string, scale int) (v Value, rest string, ok bool) {
	isDigit := func(i int) bool { return i < len(s) && s[i] >= '0' && s[i] <= '9' }
	s = strings.TrimSpace(s)
	run := 0
	for isDigit(run) || run < len(s) && s[run] == 'T' {
		run++
	}
	// Without separators every number has a fixed width.
	compact := run == len(s) || s[run] == '.'
	width := 2
	if compact && (run == 4 || run == 8 || run >= 14) {
		width = 4
	}
	var f [6]int
	us, fields, yearDigits, end := 0, 0, 0, 0 // end: of what is understood
	at := 0
	for ; fields < 6 && isDigit(at); fields++ {
		from := at
		for isDigit(at) && (!compact || at-from < width) {
			if f[fields] = f[fields]*10 + int(s[at]-'0'); f[fields] > 999999 {
				return v, "", false
			}
			at++
		}
		if fields == 0 {
			yearDigits = at - from
		}
		width, end = 2, at
		if fields == 2 && at < len(s) && s[at] == 'T' {
			at++
			continue
		}
		if fields == 5 {
			continue
		}
		for at < len(s) && (isSpace(s[at]) || s[at] > ' ' && s[at] < 127 && !isDigit(at) && (s[at]|0x20 < 'a' || s[at]|0x20 > 'z')) {
			if isSpace(s[at]) && fields != 2 {
				return v, "", false
			}
			at++
		}
		end = at
	}
	if fields == 6 {
		if end < len(s) && s[end] == '.' {
			end++
			for n := 0; isDigit(end); n++ {
				switch d := int(s[end] - '0'); {
				case n < 6:
					us = us*10 + d
				case n == 6 && d >= 5:
					us++
				}
				end++
				if !isDigit(end) {
					for n++; n < 6; n++ {
						us *= 10
					}
					break
				}
			}
		}
	}
	if yearDigits == 2 && f != [6]int{} {
		if f[0] += 1900; f[0] < 1970 {
			f[0] += 100
		}
	}
	if rest = s[end:]; fields < 3 || f[1] > 12 || f[2] > 31 || f[3] > 23 || f[4] > 59 || f[5] > 59 || f[0] > 9999 {
		return v, rest, false
	}
	if f == [6]int{} {
		return Value{K: Datetime, Scale: uint8(scale)}, rest, true
	}
	t := time.Date(f[0], time.Month(f[1]), f[2], f[3], f[4], f[5], us*1000, time.UTC)
	if f[1] == 0 || f[2] == 0 || us < 1e6 && t.Day() != f[2] {
		n := uint64(f[0]) // such as 2026-02-30
		for i, bits := range [...]int{4, 5, 5, 6, 6} {
			n = n<<bits | uint64(f[i+1])
		}
		return Value{K: Datetime, Scale: uint8(scale), N: n << 20}, rest, false
	}
	if fields == 6 && rest != "" && (rest[0] == '+' || rest[0] == '-') {
		zone, err := time.Parse("-07:00", rest)
		if err != nil {
			return v, rest, false
		}
		_, offset := zone.Zone()
		t, rest = t.Add(-time.Duration(offset)*time.Second), ""
	}
	unit := time.Second
	for range scale {
		unit /= 10
	}
	t = t.Round(unit)
	return DatetimeValue(t, scale), rest, t.Year() <= 9999
}
