package store

import (
	"fmt"
	"math"
	"strings"
)

// A Time is a span of up to 838:59:59 hours, in microseconds in N, that may be
// negative.

// MaxTime is the longest TIME in microseconds.
const MaxTime = (838*3600 + 59*60 + 59) * 1000000

// TimeValue returns a TIME of us microseconds, cut to scale digits of a second
// and to the longest possible one.
func TimeValue(us int64, scale int) Value {
	us = min(max(us, -MaxTime), MaxTime)
	unit := int64(math.Pow10(6 - scale))
	return Value{K: Time, Scale: uint8(scale), N: uint64(us - us%unit)}
}

func (v Value) clockFields() (neg bool, h, m, s, us int64) {
	n := v.Int()
	if n < 0 {
		neg, n = true, -n
	}
	return neg, n / 3600e6, n / 60e6 % 60, n / 1e6 % 60, n % 1e6
}

func (v Value) clockText() string {
	neg, h, m, s, us := v.clockFields()
	text := fmt.Sprintf("%02d:%02d:%02d", h, m, s)
	if neg {
		text = "-" + text
	}
	if v.Scale > 0 {
		text += fmt.Sprintf(".%06d", us)[:v.Scale+1]
	}
	return text
}

// ClockNumber returns a TIME as the number hhmmss, with its fraction.
func (v Value) ClockNumber() Value {
	neg, h, m, s, us := v.clockFields()
	n := (h*10000+m*100+s)*1e6 + us
	if neg {
		n = -n
	}
	d := Value{K: Decimal, Scale: 6, N: uint64(n)}
	return d.Rescale(int(v.Scale))
}

// TimeOfDay returns the time part of a Datetime.
func (v Value) TimeOfDay() Value {
	f := v.Fields()
	return Value{K: Time, Scale: v.Scale, N: uint64((int64(f[3])*3600+int64(f[4])*60+int64(f[5]))*1e6 + int64(f[6]))}
}

// ParseTime converts text like -101:59:30.5, 3 12:30, 1012 (ten minutes and
// twelve seconds) or a date and time, rounded to scale digits. exact tells that
// nothing was left over and nothing had to be cut.
func ParseTime(s string, scale int) (v Value, exact, ok bool) {
	s = strings.TrimSpace(s)
	body := strings.TrimPrefix(s, "-")
	neg := body != s
	if !neg {
		if d, rest, isDate := parseTime(s, scale); isDate && (len(s) > 12 || strings.Count(s, "-") >= 2) && (strings.Count(s, "-") >= 2 || !strings.Contains(s, ":")) {
			return d.TimeOfDay(), strings.TrimSpace(rest) == "", true
		}
	}
	at := 0
	number := func() (n int64, digits int) {
		from := at
		for at < len(body) && body[at] >= '0' && body[at] <= '9' {
			if n < 1e12 {
				n = n*10 + int64(body[at]-'0')
			}
			at++
		}
		return n, at - from
	}
	var h, m, sec int64
	first, digits := number()
	if digits == 0 && (at >= len(body) || body[at] != '.') {
		return v, false, false
	}
	days, large := int64(0), false
	colon := func() bool { return at+1 < len(body) && body[at] == ':' && body[at+1] >= '0' && body[at+1] <= '9' }
	if at+1 < len(body) && body[at] == ' ' && body[at+1] >= '0' && body[at+1] <= '9' {
		at++
		days = first
		first, _ = number()
		h = first
		large = days > math.MaxUint32
		if colon() {
			at++
			m, _ = number()
			if colon() {
				at++
				sec, _ = number()
			}
		}
	} else if colon() {
		at++
		h = first
		large = h > math.MaxUint32
		m, _ = number()
		if colon() {
			at++
			sec, _ = number()
		}
	} else {
		h, m, sec = first/10000, first/100%100, first%100
	}
	us := int64(0)
	if at < len(body) && body[at] == '.' {
		at++
		n := 0
		for ; at < len(body) && body[at] >= '0' && body[at] <= '9'; at++ {
			if d := int64(body[at] - '0'); n < 6 {
				us = us*10 + d
			} else if n == 6 && d >= 5 {
				us++
			}
			n++
		}
		for ; n < 6; n++ {
			us *= 10
		}
	}
	exact = strings.TrimSpace(body[at:]) == ""
	if m > 59 || sec > 59 || large {
		return v, false, false
	}
	total := MaxTime + int64(1)
	if h < 1e6 && days < 1e6 {
		total = ((days*24+h)*3600+m*60+sec)*1e6 + us
	}
	unit := int64(math.Pow10(6 - scale))
	total = (total + unit/2) / unit * unit
	if total > MaxTime {
		total, exact = MaxTime, false
	}
	if neg {
		total = -total
	}
	return Value{K: Time, Scale: uint8(scale), N: uint64(total)}, exact, true
}
