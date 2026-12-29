package sql

import (
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// TIMESTAMP values are stored in UTC. A session with another time_zone sees
// them, and the current time, on its own clock.

func wallClock(t time.Time) time.Time {
	return time.Date(t.Year(), t.Month(), t.Day(), t.Hour(), t.Minute(), t.Second(), t.Nanosecond(), time.UTC)
}

// local converts a point in time from UTC to the session's clock.
func (s *Session) local(v store.Value) store.Value {
	if s == nil || s.zone == nil || !v.IsTime() || !v.IsRealDate() {
		return v
	}
	return store.DatetimeValue(wallClock(v.Time().In(s.zone)), int(v.Scale))
}

// utc is the reverse of local.
func (s *Session) utc(v store.Value) store.Value {
	if s == nil || s.zone == nil || !v.IsTime() || !v.IsRealDate() {
		return v
	}
	t := v.Time()
	at := time.Date(t.Year(), t.Month(), t.Day(), t.Hour(), t.Minute(), t.Second(), t.Nanosecond(), s.zone)
	return store.DatetimeValue(at.UTC(), int(v.Scale))
}

// clock is the current time as the session sees it.
func (x *execution) clock() time.Time {
	if x.session == nil || x.session.zone == nil {
		return x.now
	}
	return wallClock(x.now.In(x.session.zone))
}

// current is the current time as c stores it.
func (x *execution) current(c *store.Column) store.Value {
	if c.Type == store.TimestampType {
		return store.DatetimeValue(x.now.UTC(), c.Scale)
	}
	return store.DatetimeValue(x.clock(), c.Scale)
}

func (s *Session) setZone(name string) error {
	z, known := zoneNamed(name)
	if !known {
		return mysql.NewDefaultError(mysql.ER_UNKNOWN_TIME_ZONE, name)
	}
	if s.zone = z; z == time.UTC || name == "+00:00" || name == "-00:00" || strings.EqualFold(name, "UTC") {
		s.zone = nil
	}
	return nil
}

// truncated reports that only a part of v, or nothing, could be converted. It
// is an error where the result is stored in strict mode.
func (x *execution) truncated(kind string, v store.Value) error {
	return x.conversion("Truncated incorrect " + kind + " value: '" + printable(v.String()) + "'")
}

func (x *execution) conversion(message string) error {
	if x == nil || x.session == nil {
		return nil
	}
	if x.changing && x.session.modes.strict {
		return mysql.NewError(mysql.ER_TRUNCATED_WRONG_VALUE, message)
	}
	x.warn("Warning", mysql.ER_TRUNCATED_WRONG_VALUE, message)
	return nil
}
