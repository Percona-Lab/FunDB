package main

import (
	"fmt"
	"strings"
)

// Some answers of MySQL are not to be had: it puts rows in place of ones to which they refer, and
// with IGNORE keeps what a change has done to other rows when that is refused. So these are the
// tables that refer to themselves, and those whose changes go on to other tables.
var ownKeys, spread = map[string]bool{}, map[string]bool{}

// keysSetup makes the tables k1 to k5, whose rows refer to each other with foreign keys that
// depend on the seed.
func keysSetup(g *generator) []string {
	q := []string{}
	for i := 1; i <= 5; i++ {
		l := []string{"id INT PRIMARY KEY", "a INT", "b INT", "u INT UNIQUE", "w INT AS (a+b)"}
		if g.IntN(4) == 0 {
			l[2] = "b INT NOT NULL DEFAULT 1"
		}
		for range g.IntN(4) {
			own := g.pick("a", "a", "b", "b", "u", "id")
			action := func(on string) string {
				if own == "id" || strings.Contains(l[2], "NOT") && own == "b" {
					return g.pick("", on+"CASCADE", on+"RESTRICT")
				}
				return g.pick("", on+"CASCADE", on+"CASCADE", on+"SET NULL", on+"SET NULL", on+"RESTRICT", on+"NO ACTION")
			}
			to := i - g.IntN(min(i, 3))
			column := g.pick("id", "id", "u")
			if to == i && (own == "id" || own == column) {
				continue
			}
			on := action(" ON DELETE ") + action(" ON UPDATE ")
			name := fmt.Sprintf("k%d", to)
			ownKeys[name] = ownKeys[name] || to == i
			spread[name] = spread[name] || strings.Contains(on, "CASCADE") || strings.Contains(on, "SET")
			l = append(l, fmt.Sprintf("FOREIGN KEY (%s) REFERENCES %s (%s)%s", own, name, column, on))
		}
		q = append(q, fmt.Sprintf("CREATE TABLE k%d (%s)", i, strings.Join(l, ", ")))
	}
	for range 3 {
		for i := 1; i <= 5; i++ {
			for range 4 {
				q = append(q, fmt.Sprintf("INSERT IGNORE INTO k%d (id, a, b, u) VALUES (%d, %s, %s, %s)", i, 1+g.IntN(8), key(g), key(g), key(g)))
			}
		}
	}
	return q
}

func key(g *generator) string {
	return g.pick("NULL", "1", "2", "3", "4", "5", "6", "7", "8")
}

// keysChange makes a statement that changes rows with foreign keys.
func keysChange(g *generator) string {
	t := func() string { return fmt.Sprintf("k%d", 1+g.IntN(5)) }
	ignore := func(t string) string {
		if spread[t] {
			return ""
		}
		return g.pick("", "IGNORE ")
	}
	where := func() string {
		return " WHERE " + g.pick("id=", "id>", "a=", "b=", "u=", "u<", "id=") + fmt.Sprint(1+g.IntN(8))
	}
	set := func(of string) string {
		c := g.pick("id", "a", "a", "b", "b", "u", "u")
		v := g.pick("NULL", fmt.Sprint(1+g.IntN(9)), of+c+"+1", of+c+"+10", of+c, of+"a", of+"id")
		if c == "id" && v == "NULL" {
			v = "11"
		}
		return of + c + "=" + v
	}
	switch g.IntN(12) {
	case 0, 1, 2, 3:
		rows := []string{}
		for range 1 + g.IntN(3) {
			rows = append(rows, fmt.Sprintf("(%d, %s, %s, %s)", 1+g.IntN(11), key(g), key(g), key(g)))
		}
		how, after, to := g.pick("INSERT", "INSERT", "INSERT IGNORE", "REPLACE"), "", t()
		if how == "REPLACE" && ownKeys[to] {
			how = "INSERT"
		}
		if how == "INSERT" {
			after = g.pick("", " ON DUPLICATE KEY UPDATE "+set(""))
		}
		return fmt.Sprintf("%s INTO %s (id, a, b, u) VALUES %s%s", how, to, strings.Join(rows, ", "), after)
	case 4:
		return fmt.Sprintf("%s INTO %s (id, a, b, u) SELECT id+%d, %s, %s, u FROM %s ORDER BY id", g.pick("INSERT", "INSERT IGNORE"), t(), g.IntN(9), g.pick("a", "id", "id+1"), g.pick("b", "1", "id"), t())
	case 5, 6, 7:
		more := ""
		if g.IntN(3) == 0 {
			more = ", " + set("")
		}
		to := t()
		return fmt.Sprintf("UPDATE %s%s SET %s%s%s ORDER BY id%s", ignore(to), to, set(""), more, g.pick("", where()), g.pick("", " DESC"))
	case 8, 9, 10:
		to := t()
		return fmt.Sprintf("DELETE %sFROM %s%s ORDER BY id%s", ignore(to), to, g.pick("", where(), where()), g.pick("", " DESC"))
	}
	x := fmt.Sprintf("%s x JOIN %s y ON x.id=y.%s", t(), t(), g.pick("a", "b", "id"))
	if g.IntN(2) == 0 {
		return fmt.Sprintf("DELETE %s FROM %s%s", g.pick("x", "y", "x, y"), x, g.pick("", " WHERE x.id>3", " WHERE y.id=2"))
	}
	return fmt.Sprintf("UPDATE %s SET %s%s", x, g.pick(set("x."), set("y."), set("x.")+", "+set("y.")), g.pick("", " WHERE x.id>3", " WHERE y.id=2"))
}

func init() {
	statements = append(statements, kind{"keys change", keysChange, true})
}
