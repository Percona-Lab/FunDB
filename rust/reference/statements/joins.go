package main

import (
	"fmt"
	"strings"
)

// Queries whose plans differ much: joins of all kinds, queries in FROM and WITH, and subqueries in
// conditions, also inside each other and with values from around them. Small numbers, NULLs and
// columns of several types make that rows meet.

const joined = "a INT, b INT NOT NULL, s VARCHAR(10), d DECIMAL(8,2)"

var joinedTables = []string{"j1", "j2", "j3"}

// joinedSetup makes the tables. Each has other indexes.
func joinedSetup(g *generator) []string {
	out := []string{
		"CREATE TABLE j1 (id INT PRIMARY KEY, " + joined + ", KEY (a), KEY (s, b))",
		"CREATE TABLE j2 (id INT PRIMARY KEY, " + joined + ", KEY (b), UNIQUE KEY (a, b, id))",
		"CREATE TABLE j3 (id BIGINT UNSIGNED PRIMARY KEY, a BIGINT, b INT NOT NULL, s VARCHAR(10), d DECIMAL(10,3), KEY (a, b), KEY (d))",
	}
	for i, t := range joinedTables {
		rows := []string{}
		for id := range []int{60, 40, 90}[i] {
			a := "NULL"
			if g.IntN(13) > 0 {
				a = fmt.Sprint(g.IntN(12))
			}
			rows = append(rows, fmt.Sprintf("(%d, %s, %d, %s, %s)", id+1, a, g.IntN(8),
				g.pick("NULL", "'a'", "'A'", "'b'", "'ab'", "'Abc'", "'c'", "'x '"), g.pick("NULL", "1.5", "2", "3.25", "10", "0")))
		}
		out = append(out, "INSERT INTO "+t+" VALUES "+strings.Join(rows, ", "))
	}
	return out
}

// joins makes the queries.
type joins struct {
	*generator
	names int
	with  []string
}

func (j *joins) table() string { return j.pick(joinedTables...) }

func (j *joins) number() string { return j.pick("id", "a", "b", "d") }

// alias returns a new name.
func (j *joins) alias() string {
	j.names++
	return fmt.Sprintf("q%d", j.names)
}

func (j *joins) value(column string) string {
	if column == "s" {
		return j.pick("'a'", "'b'", "'AB'", "'c'")
	}
	return fmt.Sprint(j.IntN(12))
}

// test is a condition on one of the sources.
func (j *joins) test(of []string) string {
	c := j.pick("id", "a", "b", "s", "d")
	x := j.pick(of...) + "." + c
	switch k := j.IntN(9); {
	case k < 4:
		return x + j.pick(" = ", " < ", " > ", " <> ", " <= ", " >= ") + j.value(c)
	case k == 4:
		return x + " IS " + j.pick("", "NOT ") + "NULL"
	case k == 5:
		return fmt.Sprintf("%s IN (%s, %s, %s)", x, j.value(c), j.value(c), j.value(c))
	case k == 6:
		return fmt.Sprintf("%s BETWEEN %s AND %s", x, j.value(c), j.value(c))
	case k == 7 && c == "s":
		return x + " LIKE " + j.pick("'a%'", "'%b%'", "'_'")
	case j.IntN(3) == 0:
		return fmt.Sprintf("((%s AND %s) OR %s OR %s)", j.test(of), j.test(of), j.test(of), j.test(of))
	}
	return fmt.Sprintf("(%s OR %s)", j.test(of), j.test(of))
}

// link is a condition on two sources.
func (j *joins) link(x, y string, equal bool) string {
	how := " = "
	if !equal {
		how = j.pick(" = ", " = ", " <> ", " < ", " >= ")
	}
	if j.IntN(7) == 0 {
		return x + ".s" + how + y + ".s"
	}
	return x + "." + j.number() + how + y + "." + j.number()
}

func all(l []string) string {
	if len(l) == 0 {
		return "1 = 1"
	}
	return strings.Join(l, " AND ")
}

func (j *joins) where(of []string, depth int) string {
	l := []string{}
	for range j.IntN(3) {
		l = append(l, j.test(of))
	}
	if depth > 0 {
		for range j.IntN(3) {
			l = append(l, j.subquery(of, depth-1))
		}
	}
	if n := len(l) - 1; n > 0 && j.IntN(7) == 0 {
		return fmt.Sprintf("((%s AND %s) OR (%s AND %s))", l[n], all(l[:n]), l[n], j.test(of))
	}
	if n := len(l) - 1; n > 0 && j.IntN(4) == 0 {
		l = append(l[:n-1], fmt.Sprintf("(%s OR %s)", l[n-1], l[n]))
	}
	return all(l)
}

// query in FROM or WITH with the columns of a table.
func (j *joins) inner(depth int) string {
	x, y := j.alias(), j.alias()
	switch k := j.IntN(8); {
	case k < 3:
		return fmt.Sprintf("SELECT %[1]s.id, %[1]s.a, %[1]s.b, %[1]s.s, %[1]s.d FROM %[2]s %[1]s WHERE %[3]s", x, j.table(), j.where([]string{x}, depth-1))
	case k < 5:
		return fmt.Sprintf("SELECT MIN(%[1]s.id) id, %[1]s.a, MAX(%[1]s.b) b, CONCAT('k', %[1]s.a) s, SUM(%[1]s.d) d FROM %[2]s %[1]s WHERE %[3]s GROUP BY %[1]s.a", x, j.table(), j.where([]string{x}, 0))
	case k < 7:
		return fmt.Sprintf("SELECT %[1]s.id, %[1]s.a, %[2]s.b, %[2]s.s, %[1]s.d + 1 d FROM %[3]s %[1]s JOIN %[4]s %[2]s ON %[5]s WHERE %[6]s", x, y, j.table(), j.table(), j.link(x, y, true), j.where([]string{x, y}, 0))
	}
	return fmt.Sprintf("SELECT id, a, b, s, d FROM j1 %s WHERE %s UNION %sSELECT id, a, b, s, d FROM j2 %s WHERE %s", x, j.test([]string{x}), j.pick("", "ALL "), y, j.test([]string{y}))
}

func (j *joins) source(depth int, as string) string {
	switch k := j.IntN(10); {
	case k < 3 && len(j.with) > 0:
		return j.pick(j.with...) + " " + as
	case k < 6 || depth == 0:
		return j.table() + " " + as
	}
	return "(" + j.inner(depth) + ") " + as
}

// subquery is a condition with one.
func (j *joins) subquery(outer []string, depth int) string {
	x := j.alias()
	own, from := []string{x}, j.source(depth*j.IntN(2), x)
	if j.IntN(3) == 0 {
		y := j.alias()
		from += fmt.Sprintf(" %s %s %s ON %s", j.pick("JOIN", "LEFT JOIN"), j.table(), y, j.link(x, y, true))
		own = append(own, y)
	}
	l := []string{j.where(own, depth)}
	for range []int{0, 1, 1, 1, 2}[j.IntN(5)] {
		l = append(l, j.link(j.pick(own...), j.pick(outer...), j.IntN(5) > 0))
	}
	rest := "FROM " + from + " WHERE " + all(l)
	o, c, not := j.pick(outer...), j.number(), j.pick("", "", "NOT ")
	switch k := j.IntN(10); {
	case k < 3:
		return fmt.Sprintf("%sEXISTS (SELECT %s %s)", not, j.pick("1", "*", x+".a"), rest)
	case k < 6:
		return fmt.Sprintf("%s.%s %sIN (SELECT %s.%s %s)", o, c, not, x, j.number(), rest)
	case k == 6:
		return fmt.Sprintf("(%[1]s.a, %[1]s.s) %[2]sIN (SELECT %[3]s.%[4]s, %[3]s.s %[5]s)", o, not, x, j.number(), rest)
	case k == 7:
		return fmt.Sprintf("%s.%s %s %s (SELECT %s.%s %s)", o, c, j.pick("<", ">=", "="), j.pick("ANY", "ALL"), x, j.number(), rest)
	}
	of := fmt.Sprintf(j.pick("MAX(%s)", "MIN(%s)", "COUNT(%s)", "SUM(%s)", "COALESCE(MAX(%s), 3)", "COUNT(%s) + 1"), x+"."+j.number())
	return fmt.Sprintf("%s.%s %s (SELECT %s %s)", o, c, j.pick("=", "<", ">", "<=", "<>"), of, rest)
}

func (j *joins) query() string {
	head := ""
	if j.IntN(4) == 0 {
		// Read several times, mostly.
		q := j.inner(1)
		head, j.with = "WITH w1 AS ("+q+") ", []string{"w1"}
	}
	a := j.alias()
	of, from := []string{a}, j.source(2, a)
	for range []int{0, 1, 1, 2}[j.IntN(4)] {
		b := j.alias()
		from += fmt.Sprintf(" %s %s ON %s", j.pick("JOIN", "LEFT JOIN", "LEFT JOIN"), j.source(1, b), j.link(j.pick(of...), b, true))
		if j.IntN(3) == 0 {
			from += " AND " + j.test([]string{b})
		}
		of = append(of, b)
	}
	where := j.where(of, 2)
	switch j.IntN(6) {
	case 0:
		if j.IntN(3) == 0 {
			return fmt.Sprintf("%sSELECT COUNT(*), SUM(%s) FROM %s WHERE %s", head, j.subquery(of, 1), from, where)
		}
		return fmt.Sprintf("%sSELECT COUNT(*), SUM(%s.a), MAX(%s.b) FROM %s WHERE %s", head, a, of[len(of)-1], from, where)
	case 1:
		return fmt.Sprintf("%[1]sSELECT %[2]s.a, COUNT(*) FROM %[3]s WHERE %[4]s GROUP BY %[2]s.a ORDER BY %[2]s.a", head, a, from, where)
	}
	var columns, order []string
	for _, x := range of {
		for _, c := range []string{"id", "a", "s", "d"} {
			columns = append(columns, fmt.Sprintf("%s.%s %s%s", x, c, x, c))
			order = append(order, fmt.Sprint(len(columns)))
		}
	}
	if j.IntN(4) == 0 {
		columns = append(columns, j.subquery(of, 1)+" q")
		order = append([]string{fmt.Sprint(len(columns))}, order...)
	}
	for _, x := range of {
		order = append(order, "HEX("+x+".s)") // texts can be equal and not the same
	}
	limit := j.pick("", "", "", " LIMIT 5")
	return fmt.Sprintf("%sSELECT %s FROM %s WHERE %s ORDER BY %s%s", head, strings.Join(columns, ", "), from, where, strings.Join(order, ", "), limit)
}

// change updates or deletes rows that a subquery chooses. It may not read the table itself.
func (j *joins) change() string {
	for {
		t := j.table()
		where := j.subquery([]string{t}, 1)
		if strings.Contains(where, "FROM "+t+" ") || strings.Contains(where, "JOIN "+t+" ") {
			continue
		}
		return fmt.Sprintf(j.pick("DELETE FROM %s WHERE %s", "UPDATE %s SET b = b + 1 WHERE %s"), t, where)
	}
}
