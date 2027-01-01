package main

import (
	"fmt"
	"strings"
)

// Statements about how many digits quotients and averages have, and with how many others compute:
// what is shown is not always what is used.

// digitsSetup makes the table.
func digitsSetup(g *generator) []string {
	// A product or a quotient that is 0 has no digits after the point for the next operation in
	// MySQL, so the numbers are others.
	rows := make([]string, 30)
	for i := range rows {
		rows[i] = fmt.Sprintf("(%d, %d, %s.%02d, %d.%08d, %d, %s)", i, g.IntN(40)+1, g.pick("-", "", "")+fmt.Sprint(g.IntN(300)+1), g.IntN(100), g.IntN(90), g.IntN(100000000), g.IntN(4)+1, g.pick("0", "0.5", "-7", "NULL"))
	}
	return []string{
		"CREATE TABLE q1 (id INT PRIMARY KEY, a INT, d DECIMAL(10,2), s DECIMAL(20,8), k INT, f DOUBLE)",
		"CREATE TABLE q2 (id INT AUTO_INCREMENT PRIMARY KEY, n DECIMAL(40,20), f DOUBLE, c VARCHAR(60))",
		"INSERT INTO q1 VALUES " + strings.Join(rows, ", "),
	}
}

// precisely is an expression with quotients of `leaf`, and with averages if it is for groups.
// AVG(DISTINCT) can have more digits in MySQL than the same average without DISTINCT.
func (g *generator) precisely(depth int, groups bool) string {
	if depth == 0 || g.IntN(5) == 0 {
		leaf := g.pick("1", "2", "3", "7", "1.5", "0.014", "10.00", "-3")
		if g.IntN(3) > 0 {
			leaf = g.pick("a", "d", "s", "k", "id")
			if groups {
				leaf = g.pick("AVG("+leaf, "AVG("+leaf+"/3", "SUM("+leaf, "SUM(DISTINCT "+leaf, "SUM("+leaf+"/3", "MAX("+leaf) + ")"
			}
		}
		return leaf
	}
	of := func() string { return g.precisely(depth-1, groups) }
	if g.IntN(3) > 0 {
		return "(" + of() + g.pick("/", "/", "/", "*", "*", "+", "-", "%") + of() + ")"
	}
	return strings.NewReplacer("X", of(), "Y", of()).Replace(g.pick("IF(k0, X, Y)", "COALESCE(X, Y)", "IFNULL(X, Y)", "NULLIF(X, Y)", "ABS(X)", "-(X)", "GREATEST(X, Y)",
		"LEAST(X, Y)", "ROUND(X, 2)", "ROUND(X, 9)", "TRUNCATE(X, 3)", "FLOOR(X)", "CEIL(X)", "CAST(X AS DECIMAL(40,15))", "(CASE WHEN X > Y THEN X ELSE Y END)", "(X)*1e0",
		"CAST(X AS SIGNED)", "(SELECT "+g.precisely(0, groups)+")"))
}

func (g *generator) digits(depth int, groups bool) string {
	e := strings.ReplaceAll(g.precisely(depth, groups), "k0", g.pick("1", "0"))
	if groups {
		// The ninth digit of a DOUBLE from an average depends on how MySQL makes the groups.
		e = strings.ReplaceAll(e, ")*1e0", ")*10")
	}
	return e
}

// more gives a statement another number of digits.
func (g *generator) more(q string) string {
	if g.IntN(2) == 0 {
		return q
	}
	verb, rest, _ := strings.Cut(q, " ")
	return fmt.Sprintf("%s /*+ SET_VAR(div_precision_increment=%d) */ %s", verb, []int{0, 1, 2, 7, 9, 10, 20}[g.IntN(7)], rest)
}

func digitsQuery(g *generator) string {
	switch g.IntN(5) {
	case 0:
		return g.more(fmt.Sprintf("SELECT %s x1, %s x2, %s x3", g.pick("1/3", "2/7", "1.5/7"), strings.NewReplacer("a", "5", "d", "2.25", "s", "1.00000001", "k", "9", "id", "11").Replace("s/a*d"), "5/3*3"))
	case 1:
		return g.more(fmt.Sprintf("SELECT k, %s x1, %s x2 FROM q1 GROUP BY k", g.digits(2, true), g.digits(1, true)))
	case 2:
		return g.more(fmt.Sprintf("SELECT %s x1, %s x2, %s %s %s x3 FROM q1", g.digits(3, true), g.digits(1, true), g.digits(1, true), g.pick("=", "<", ">=", "<>"), g.digits(1, true)))
	case 3:
		return g.more(fmt.Sprintf("SELECT id FROM q1 WHERE %s %s %s", g.digits(2, false), g.pick("=", "<", ">="), g.digits(1, false)))
	}
	return g.more(fmt.Sprintf("SELECT id, %s x1, %s x2, CONCAT(%s) x3 FROM q1", g.digits(2, false), g.digits(3, false), g.digits(1, false)))
}

func digitsChange(g *generator) string {
	a, b, c := g.digits(2, false), g.digits(1, false), g.digits(1, false)
	return g.more(g.pick(
		fmt.Sprintf("INSERT INTO q2 (n, f, c) SELECT %s, %s, %s FROM q1 WHERE id < 3", a, b, c),
		fmt.Sprintf("INSERT INTO q2 (n, f, c) SELECT %s, %s, %s FROM q1", g.digits(1, true), g.digits(1, true), g.digits(1, true)),
		fmt.Sprintf("UPDATE q1 SET s = %s, f = %s WHERE id < 9", a, b)))
}
