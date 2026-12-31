package sql

import (
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// TestNextRun checks when events are due, by the clock of their time zone.
func TestNextRun(t *testing.T) {
	const layout = "2006-01-02 15:04:05"
	for _, x := range []struct {
		zone, starts string // starts and ends in the zone
		every        int64
		unit, ends   string
		after        string // UTC, as are the results
		want         []string
	}{
		{"+00:00", "2026-01-31 10:00:00", 1, "MONTH", "", "2026-01-31 10:00:00", []string{"2026-02-28 10:00:00", "2026-03-31 10:00:00", "2026-04-30 10:00:00"}},
		{"+00:00", "2024-02-29 00:00:00", 1, "YEAR", "", "2024-03-01 00:00:00", []string{"2025-02-28 00:00:00", "2026-02-28 00:00:00", "2027-02-28 00:00:00", "2028-02-29 00:00:00"}},
		{"+00:00", "2026-01-01 00:00:00", 15, "YEAR_MONTH", "", "2026-01-01 00:00:00", []string{"2027-04-01 00:00:00", "2028-07-01 00:00:00"}},
		{"+00:00", "2026-01-01 00:00:00", 1, "QUARTER", "2026-07-01 00:00:00", "2025-01-01 00:00:00", []string{"2026-01-01 00:00:00", "2026-04-01 00:00:00", "2026-07-01 00:00:00", ""}},
		{"+00:00", "2026-01-01 00:00:00", 7, "SECOND", "", "2026-01-01 00:00:15", []string{"2026-01-01 00:00:21", "2026-01-01 00:00:28"}},
		{"+05:30", "2026-01-01 02:00:00", 1, "DAY", "", "2026-01-10 00:00:00", []string{"2026-01-10 20:30:00"}},
		{"+00:00", "2026-01-01 00:00:00", mostInterval, "WEEK", "", "2025-01-01 00:00:00", []string{"2026-01-01 00:00:00", ""}},
		{"+00:00", "2026-01-01 00:00:00", mostInterval, "HOUR", "", "2025-01-01 00:00:00", []string{"2026-01-01 00:00:00", ""}},
		{"+00:00", "2026-01-01 00:00:00", mostInterval, "YEAR", "", "2025-01-01 00:00:00", []string{"2026-01-01 00:00:00", ""}},
		{"+00:00", "2026-01-01 00:00:00", mostInterval, "SECOND", "", "2026-01-01 00:00:00", []string{"2057-09-09 01:46:40"}},
		// Clocks change on 2026-03-08 and 2026-11-01.
		{"America/New_York", "2026-03-06 09:00:00", 1, "DAY", "", "2026-03-06 15:00:00", []string{"2026-03-07 14:00:00", "2026-03-08 13:00:00", "2026-03-09 13:00:00"}},
		{"America/New_York", "2026-10-25 09:00:00", 1, "WEEK", "", "2026-10-25 13:00:00", []string{"2026-11-01 14:00:00", "2026-11-08 14:00:00"}},
		{"America/New_York", "2026-03-07 23:00:00", 2, "HOUR", "", "2026-03-08 04:00:00", []string{"2026-03-08 06:00:00", "2026-03-08 08:00:00"}},
	} {
		zone, known := zoneNamed(x.zone)
		if !known {
			t.Fatal(x.zone)
		}
		starts, err := time.ParseInLocation(layout, x.starts, zone)
		if err != nil {
			t.Fatal(err)
		}
		e := &store.Event{Zone: x.zone, Every: x.every, Unit: x.unit, Starts: &starts}
		if x.ends != "" {
			ends, _ := time.ParseInLocation(layout, x.ends, zone)
			e.Ends = &ends
		}
		at, _ := time.Parse(layout, x.after)
		for _, w := range x.want {
			got := ""
			if at = nextRun(e, at); !at.IsZero() {
				got = at.UTC().Format(layout)
			}
			if got != w {
				t.Errorf("%+v: got %s, want %s", x, got, w)
				break
			}
		}
	}
}
