package main

import (
	"fmt"
	"strings"
)

// Statements about TIMESTAMP columns in sessions of all time zones, with times around the changes
// of clocks and the ends of the range. The tables have rows that were written in different zones.

var zoneNames = []string{"UTC", "+00:00", "+02:00", "-11:30", "+14:00", "Europe/Berlin", "America/New_York", "Asia/Tokyo", "Australia/Lord_Howe",
	"America/St_Johns", "Asia/Kathmandu"}

var zoneDays = []string{"2026-03-29", "2026-10-25", "2026-11-01", "2026-04-05", "2025-12-31", "2026-07-03", "2026-07-04", "2038-01-19"}

// moment is a time as a session writes it.
func (g *generator) moment(days ...string) string {
	return fmt.Sprintf("%s %02d:%02d:%02d", g.pick(append(days, zoneDays...)...), g.IntN(24), []int{0, 0, 15, 30, 59, g.IntN(60)}[g.IntN(6)], g.IntN(2)*59)
}

// in makes the session's variables those of a random zone for a statement.
func (g *generator) in(q string, mode bool) string {
	hint := "SET_VAR(time_zone='" + g.pick(zoneNames...) + "')"
	if mode {
		hint += " SET_VAR(sql_mode='" + g.pick("NO_ENGINE_SUBSTITUTION", "STRICT_TRANS_TABLES", "STRICT_TRANS_TABLES,NO_ZERO_DATE,NO_ZERO_IN_DATE") + "')"
	}
	verb, rest, _ := strings.Cut(q, " ")
	return verb + " /*+ " + hint + " */ " + rest
}

// zonesSetup makes the tables.
func zonesSetup(g *generator) []string {
	out := []string{
		"CREATE TABLE z1 (id INT PRIMARY KEY, ts TIMESTAMP NULL, t3 TIMESTAMP(3) NULL, dt DATETIME, d TIMESTAMP NOT NULL DEFAULT '2026-07-01 12:00:00', k INT, KEY (ts), KEY (t3, k))",
		"CREATE TABLE z2 (ts TIMESTAMP NOT NULL PRIMARY KEY, n INT, g DATE AS (DATE(ts)) STORED)",
	}
	for id := range 300 {
		m := g.moment("1970-01-02")
		out = append(out, g.in(fmt.Sprintf("INSERT IGNORE INTO z1 (id, ts, t3, dt, k) VALUES (%d, '%s', '%s.%03d', '%s', %d)", id, m, g.moment("1970-01-02"), g.IntN(1000), m, g.IntN(9)), false))
		if id < 60 {
			out = append(out, g.in(fmt.Sprintf("INSERT IGNORE INTO z2 (ts, n) VALUES ('%s', %d)", m, id), false))
		}
	}
	return out
}

func zonesQuery(g *generator) string {
	// In a repeated hour it depends on MySQL's plan whether two times that are shown alike are equal.
	if g.IntN(7) == 0 {
		return strings.NewReplacer("ZONE", g.pick("UTC", "-11:30", "Asia/Tokyo"), "MOMENT", g.moment(), "COL", g.pick("ts", "t3", "d")).Replace(g.pick(
			"SELECT /*+ SET_VAR(time_zone='ZONE') */ x.id, y.ts, y.n, y.g FROM z1 x LEFT JOIN z2 y ON x.COL = y.ts",
			"SELECT /*+ SET_VAR(time_zone='ZONE') */ id FROM z1 WHERE dt > 'MOMENT' AND ts IN (SELECT ts FROM z2)"))
	}
	c, op, m := g.pick("ts", "t3", "d"), g.pick("=", "<", "<=", ">", ">=", "<=>", "<>"), g.moment()
	return g.in(strings.NewReplacer("COL", c, "OP", op, "MOMENT", m, "OTHER", g.moment(), "NUMBER", fmt.Sprint(g.IntN(300))).Replace(g.pick(
		"SELECT id, ts, t3, dt, d FROM z1 WHERE COL OP 'MOMENT'",
		"SELECT id, COL FROM z1 WHERE COL BETWEEN 'MOMENT' AND 'OTHER'",
		"SELECT id, COL FROM z1 WHERE COL IN ('MOMENT', 'OTHER', NULL)",
		"SELECT id FROM z1 WHERE COL OP TIMESTAMP'MOMENT' AND k < 5",
		"SELECT DATE(COL), COUNT(*), MIN(COL), MAX(ts) FROM z1 WHERE COL > '1970-01-05' GROUP BY DATE(COL)",
		"SELECT MIN(COL), MAX(COL), COUNT(DISTINCT DATE(COL)), SUM(UNIX_TIMESTAMP(COL)) FROM z1 WHERE COL > '1970-01-05'",
		"SELECT x.id, y.id, x.ts FROM z1 x JOIN z1 y ON x.ts = y.dt WHERE x.id < 60",
		"SELECT HOUR(COL), CONCAT(COL, ''), COL + 0, CAST(COL AS CHAR), UNIX_TIMESTAMP(COL) FROM z1 WHERE id = NUMBER",
		"SELECT id, v FROM (SELECT id, COL v FROM z1) q WHERE v OP 'MOMENT'",
		"SELECT id, LAG(COL) OVER (ORDER BY id), IF(k > 5, COL, dt), COALESCE(COL, 1) FROM z1",
		"SELECT ts FROM z1 UNION SELECT dt FROM z1",
		"SELECT id, (SELECT MAX(ts) FROM z2) FROM z1 WHERE COL = dt",
	)), false)
}

// zonesChange changes the tables. Conditions have no times before 1970, for which MySQL's indexes
// also find the zero date or nothing.
func zonesChange(g *generator) string {
	return g.in(strings.NewReplacer("COL", g.pick("ts", "t3", "d"), "MOMENT", g.moment("1970-01-01"), "OTHER", g.moment("1970-01-01"), "LATER", g.moment(),
		"NUMBER", fmt.Sprint(g.IntN(300)), "MINUTES", fmt.Sprint(g.IntN(181)-90), "DIGIT", fmt.Sprint(g.IntN(7))).Replace(g.pick(
		"INSERT INTO z1 (id, ts, t3, dt) VALUES (1000, 'MOMENT', 'OTHER.5', 'MOMENT')",
		"INSERT INTO z1 (id, ts, k, d) VALUES (1000, 'MOMENT', 1, DEFAULT), (1001, DEFAULT, 1, 'OTHER')",
		"INSERT INTO z1 (id, ts, t3, dt) VALUES (1000, 'MOMENT', ts, ts)",
		"INSERT INTO z1 (id, ts, t3, dt) SELECT id + 1000, COL, dt, COL FROM z1 WHERE id = NUMBER",
		"INSERT INTO z2 (ts, n) VALUES ('MOMENT', 1) ON DUPLICATE KEY UPDATE n = VALUES(n), ts = ts + INTERVAL HOUR(VALUES(ts)) MINUTE",
		"INSERT INTO z2 (ts, n) SELECT ts, id FROM z1 WHERE id = NUMBER ON DUPLICATE KEY UPDATE ts = z1.ts + INTERVAL MINUTES MINUTE",
		"REPLACE INTO z2 (ts, n) VALUES ('MOMENT', 1)",
		"UPDATE z1 SET t3 = ts, dt = ts, k = k + 1 WHERE id = NUMBER",
		"UPDATE z1 SET COL = COL + INTERVAL MINUTES MINUTE WHERE id % 7 = DIGIT",
		"DELETE FROM z1 WHERE COL > 'LATER' AND k = DIGIT",
	)), true)
}
