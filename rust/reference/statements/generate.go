package main

import (
	"fmt"
	"math/rand/v2"
	"regexp"
	"strings"
)

// columns of the tables, which are the same but for their rows.
const columns = `id INT PRIMARY KEY, ti TINYINT, su SMALLINT UNSIGNED, i INT, b BIGINT, bu BIGINT UNSIGNED, f FLOAT, d DOUBLE,
	n DECIMAL(12,3), v VARCHAR(20), c CHAR(5) NOT NULL DEFAULT 'def', x TEXT, vb VARBINARY(10), dt DATE, dm DATETIME(3), tm TIME(2),
	ts TIMESTAMP NULL, y YEAR, e ENUM('one','Two','three'), s SET('a','b','c'), vv VARCHAR(20) COLLATE utf8mb4_bin`

var setup = []string{
	"SET SESSION time_zone='+00:00'",
	"SET SESSION group_concat_max_len=1024",
	"DROP DATABASE IF EXISTS statements",
	"CREATE DATABASE statements",
	"USE statements",
	"CREATE TABLE a1 (" + columns + ", KEY i (i), KEY v (v, i), UNIQUE KEY bu (bu), KEY dt (dt), KEY n (n, b))",
	"CREATE TABLE b1 (" + columns + ", KEY i (i, ti), KEY v (v), KEY y (y), KEY e (e))",
	"CREATE VIEW view_a1 AS SELECT * FROM a1",
	"CREATE VIEW view_bx AS SELECT b1.*, i + 1 AS more FROM b1 WHERE id > 0",
	"CREATE VIEW view_b1 AS SELECT * FROM view_bx",
	"CREATE TABLE i1 (id INT AUTO_INCREMENT PRIMARY KEY, k INT, v VARCHAR(8) NOT NULL, n DECIMAL(6,2) DEFAULT 1.5, UNIQUE KEY k (k), KEY v (v))",
	"CREATE TABLE u1 (id INT PRIMARY KEY, k INT NOT NULL, v VARCHAR(8), n DECIMAL(6,2), dt DATETIME, KEY k (k), UNIQUE KEY v (v))",
	"CREATE TABLE d1 (id INT PRIMARY KEY, k INT, v VARCHAR(8), KEY k (k))",
}

var fill = []string{
	"INSERT INTO i1 (k, v) VALUES (1, 'a'), (2, 'b'), (NULL, 'c'), (NULL, 'D'), (10, 'e')",
	"INSERT INTO i1 (id, k, v) VALUES (100, 50, 'z')", // ids from here on are generated, and differ
	"INSERT INTO u1 VALUES (1, 1, 'a', 1.5, '2026-01-01'), (2, 1, 'b', NULL, NULL), (3, 2, NULL, -3, '2026-02-28 12:00:00'), (4, 7, NULL, 0, '2000-02-29')",
	"INSERT INTO d1 VALUES (1, 1, 'a'), (2, 1, 'b'), (3, 2, NULL), (4, NULL, 'x'), (5, 3, 'X')",
}

// tableNames are those that have a view with the same rows.
var tableNames = regexp.MustCompile(`\b([ab]1)\b`)

// viaViews makes a query of another kind that reads the rows through views.
func viaViews(g *generator) string {
	for {
		if k := statements[g.IntN(len(statements))]; !k.changes && !strings.HasPrefix(k.name, "zones") && k.name != "views" {
			return tableNames.ReplaceAllString(k.make(g), "view_$1")
		}
	}
}

func init() {
	statements = append(statements, kind{"views", viaViews, false})
	g := &generator{Rand: rand.New(rand.NewPCG(99, 7))}
	for _, t := range []string{"a1", "b1"} {
		for id := range 40 {
			pick := func(l ...string) string { return l[g.IntN(len(l))] }
			null := func(s string) string {
				if g.IntN(6) == 0 {
					return "NULL"
				}
				return s
			}
			bu := fmt.Sprint(g.IntN(50))
			if t == "a1" {
				bu = fmt.Sprint(id * 3)
				if id == 39 {
					bu = "18446744073709551615"
				}
			}
			values := []string{
				null(pick("0", "1", "-1", "127", "-128", "5", "10")), null(pick("0", "1", "65535", "7", "20")),
				null(pick("0", "1", "2", "3", "5", "10", "-5", "2147483647", "-2147483648")),
				null(pick("0", "1", "-1", "9223372036854775807", "-9223372036854775808", "1000", "20260101")), null(bu),
				null(pick("0", "1", "-2.5", "0.1", "1e10", "3.14159")), null(pick("0", "1", "-2.5", "0.1", "1e100", "1e-5", "3.5")),
				null(pick("0", "1", "-1.5", "2.5", "999999999.999", "0.001", "10", "3.140")),
				null(pick("''", "'a'", "'A'", "'abc'", "'1'", "'10'", "'1.5abc'", "'é'", "'E'", "'a '", "'2026-01-01'", "'%'", "'x_y'", "'漢字'")),
				pick("''", "'a'", "'B'", "'1'", "'ab '", "'é'"), null(pick("''", "'text'", "'Text'", "'12'", "'a long text with words'")),
				null(pick("''", "'a'", "'A'", "x'00ff'", "'10'")), null(pick("'2026-01-01'", "'2024-02-29'", "'1999-12-31'", "'2026-01-31'")),
				null(pick("'2026-01-01 00:00:00'", "'2026-01-01 12:30:45.678'", "'2024-02-29 23:59:59.999'", "'1970-01-01 00:00:01'")),
				null(pick("'00:00:00'", "'12:30:45.67'", "'-10:00:00'", "'838:59:59'", "'01:02:03'")),
				null(pick("'2026-01-01 00:00:00'", "'1970-01-02 00:00:00'", "'2037-12-31 23:59:59'")), null(pick("2026", "1999", "1901", "2155", "0")),
				null(pick("'one'", "'Two'", "'three'")), null(pick("''", "'a'", "'a,c'", "'a,b,c'", "'b'")), null(pick("'a'", "'A'", "'b'", "''", "'é'")),
			}
			fill = append(fill, fmt.Sprintf("INSERT INTO %s VALUES (%d, %s)", t, id+1, strings.Join(values, ", ")))
		}
	}
}

type generator struct {
	*rand.Rand
	// tables are the names that columns can have in front, of a1 and b1.
	tables []string
}

func (g *generator) pick(l ...string) string { return l[g.IntN(len(l))] }

// The columns by what they hold.
var (
	numbers  = []string{"id", "ti", "su", "i", "b", "bu", "f", "d", "n", "y"}
	integers = []string{"id", "ti", "su", "i", "b", "y"}
	texts    = []string{"v", "c", "x", "vv", "v", "e", "s", "vb"}
	times    = []string{"dt", "dm", "ts", "dt", "dm"}
	every    = []string{"id", "ti", "su", "i", "b", "bu", "f", "d", "n", "y", "v", "c", "x", "vv", "e", "s", "vb", "dt", "dm", "tm", "ts"}
)

func (g *generator) column(of []string) string {
	c := of[g.IntN(len(of))]
	if len(g.tables) == 0 {
		return c
	}
	return g.tables[g.IntN(len(g.tables))] + "." + c
}

func (g *generator) number(depth int) string {
	if depth == 0 || g.IntN(4) == 0 {
		if g.IntN(3) == 0 {
			return g.pick("0", "1", "-1", "2", "3", "10", "0.5", "1.50", "1e0", "-3.7", "100", "NULL", "'5'", "'1.5'", "127", "2147483648", "9223372036854775807", "18446744073709551615")
		}
		return g.column(numbers)
	}
	n := func() string { return g.number(depth - 1) }
	switch g.IntN(20) {
	case 0, 1, 2, 3:
		return fmt.Sprintf("(%s %s %s)", n(), g.pick("+", "-", "*", "/"), n())
	case 4:
		return fmt.Sprintf("(%s %s %s)", n(), g.pick("DIV", "%", "MOD"), n())
	case 5:
		return fmt.Sprintf("%s(%s)", g.pick("ABS", "FLOOR", "CEIL", "ROUND", "SIGN", "-"), n())
	case 6:
		return fmt.Sprintf("%s(%s, %s)", g.pick("ROUND", "TRUNCATE"), n(), g.pick("0", "1", "2", "-1", "3"))
	case 7:
		return fmt.Sprintf("%s(%s, %s)", g.pick("IFNULL", "COALESCE", "NULLIF", "GREATEST", "LEAST"), n(), n())
	case 8:
		return fmt.Sprintf("IF(%s, %s, %s)", g.truth(depth-1), n(), n())
	case 9:
		return fmt.Sprintf("CASE WHEN %s THEN %s ELSE %s END", g.truth(depth-1), n(), n())
	case 10:
		return fmt.Sprintf("CASE %s WHEN %s THEN %s END", n(), n(), n())
	case 11, 12:
		return fmt.Sprintf("%s(%s)", g.pick("LENGTH", "CHAR_LENGTH", "ASCII", "CRC32", "ORD", "BIT_LENGTH"), g.text(depth-1))
	case 13:
		return fmt.Sprintf("%s(%s)", g.pick("YEAR", "MONTH", "DAY", "QUARTER", "DAYOFWEEK", "WEEKDAY", "DAYOFYEAR", "TO_DAYS", "WEEK", "LAST_DAY"), g.time(depth-1))
	case 14:
		return fmt.Sprintf("DATEDIFF(%s, %s)", g.time(depth-1), g.time(depth-1))
	case 15:
		return fmt.Sprintf("CAST(%s AS %s)", g.any(depth-1), g.pick("SIGNED", "UNSIGNED", "DECIMAL(10,2)", "DOUBLE", "FLOAT"))
	case 16:
		return fmt.Sprintf("(%s %s %s)", g.column(integers), g.pick("&", "|", "^", "<<", ">>"), g.pick("1", "3", "255", g.column(integers)))
	case 17:
		return fmt.Sprintf("LOCATE(%s, %s)", g.text(depth-1), g.text(depth-1))
	case 18:
		return fmt.Sprintf("TIMESTAMPDIFF(%s, %s, %s)", g.pick("DAY", "MONTH", "YEAR", "HOUR", "SECOND"), g.time(depth-1), g.time(depth-1))
	}
	return fmt.Sprintf("(%s)", g.truth(depth-1))
}

func (g *generator) text(depth int) string {
	if depth == 0 || g.IntN(4) == 0 {
		if g.IntN(3) == 0 {
			return g.pick("''", "'a'", "'A'", "'abc'", "'12'", "' a '", "'é'", "NULL", "'a%'", "'2026-01-01'", "'10abc'")
		}
		return g.column(texts)
	}
	t := func() string { return g.text(depth - 1) }
	switch g.IntN(12) {
	case 0, 1:
		return fmt.Sprintf("CONCAT(%s, %s)", g.any(depth-1), t())
	case 2:
		return fmt.Sprintf("%s(%s)", g.pick("UPPER", "LOWER", "TRIM", "LTRIM", "RTRIM", "REVERSE", "HEX"), t())
	case 3:
		return fmt.Sprintf("%s(%s, %s)", g.pick("LEFT", "RIGHT", "REPEAT"), t(), g.pick("0", "1", "2", "3", "-1", "NULL"))
	case 4:
		return fmt.Sprintf("SUBSTRING(%s, %s, %s)", t(), g.pick("1", "2", "-2", "0", "5"), g.pick("1", "2", "10", "-1"))
	case 5:
		return fmt.Sprintf("REPLACE(%s, %s, %s)", t(), t(), t())
	case 6:
		return fmt.Sprintf("%s(%s, %s, %s)", g.pick("LPAD", "RPAD"), t(), g.pick("2", "5", "0"), t())
	case 7:
		return fmt.Sprintf("%s(%s, %s)", g.pick("IFNULL", "COALESCE", "NULLIF"), t(), t())
	case 8:
		return fmt.Sprintf("IF(%s, %s, %s)", g.truth(depth-1), t(), t())
	case 9:
		return fmt.Sprintf("CAST(%s AS CHAR)", g.any(depth-1))
	case 10:
		return fmt.Sprintf("DATE_FORMAT(%s, %s)", g.time(depth-1), g.pick("'%Y-%m-%d'", "'%H:%i:%s.%f'", "'%W %M %e %Y'", "'%j %U %y %b %a'"))
	}
	return fmt.Sprintf("CONCAT_WS(%s, %s, %s)", g.pick("','", "'-'", "NULL"), t(), g.any(depth-1))
}

func (g *generator) time(depth int) string {
	if depth == 0 || g.IntN(3) == 0 {
		if g.IntN(4) == 0 {
			return g.pick("DATE'2026-01-31'", "TIMESTAMP'2024-02-29 10:11:12.5'", "'2026-01-01'", "NULL", "'2026-01-01 10:00:00'", "'2026-02-31'")
		}
		return g.column(times)
	}
	switch g.IntN(4) {
	case 0, 1:
		return fmt.Sprintf("%s(%s, INTERVAL %s %s)", g.pick("DATE_ADD", "DATE_SUB"), g.time(depth-1), g.pick("1", "-1", "31", "100", "NULL"), g.pick("DAY", "MONTH", "YEAR", "HOUR", "SECOND", "WEEK"))
	case 2:
		return fmt.Sprintf("DATE(%s)", g.time(depth-1))
	}
	return fmt.Sprintf("CAST(%s AS %s)", g.time(depth-1), g.pick("DATE", "DATETIME", "DATETIME(3)"))
}

func (g *generator) any(depth int) string {
	switch g.IntN(5) {
	case 0, 1:
		return g.number(depth)
	case 2, 3:
		return g.text(depth)
	}
	return g.time(depth)
}

func (g *generator) truth(depth int) string {
	compare := g.pick("=", "<", ">", "<=", ">=", "<>", "<=>")
	if depth == 0 || g.IntN(3) == 0 {
		switch g.IntN(8) {
		case 0:
			return fmt.Sprintf("%s %s %s", g.column(every), compare, g.column(every))
		case 1:
			return g.column(every) + g.pick(" IS NULL", " IS NOT NULL")
		case 2, 3:
			return fmt.Sprintf("%s %s %s", g.column(texts), compare, g.text(0))
		case 4:
			return fmt.Sprintf("%s %s %s", g.column(times), compare, g.pick("'2026-01-01'", "DATE'2024-02-29'", "'2026-01-01 12:00:00'", "20260101"))
		}
		return fmt.Sprintf("%s %s %s", g.column(numbers), compare, g.number(0))
	}
	t := func() string { return g.truth(depth - 1) }
	switch g.IntN(10) {
	case 0, 1:
		return fmt.Sprintf("(%s %s %s)", t(), g.pick("AND", "OR", "XOR"), t())
	case 2:
		return fmt.Sprintf("NOT (%s)", t())
	case 3:
		return fmt.Sprintf("%s %sBETWEEN %s AND %s", g.number(depth-1), g.pick("", "NOT "), g.number(0), g.number(0))
	case 4:
		return fmt.Sprintf("%s %sIN (%s, %s, %s)", g.number(depth-1), g.pick("", "NOT "), g.number(0), g.number(0), g.number(0))
	case 5:
		return fmt.Sprintf("%s %sIN (%s, %s)", g.text(depth-1), g.pick("", "NOT "), g.text(0), g.text(0))
	case 6:
		return fmt.Sprintf("%s %sLIKE %s", g.text(depth-1), g.pick("", "NOT "), g.pick("'a%'", "'%b%'", "'_'", "'%'", "'A_c'", "''", "'%1%'"))
	case 7:
		return fmt.Sprintf("(%s) IS %s", t(), g.pick("TRUE", "NOT TRUE", "FALSE", "UNKNOWN", "NOT NULL"))
	case 8:
		return fmt.Sprintf("%s %s %s", g.time(depth-1), compare, g.time(depth-1))
	}
	return fmt.Sprintf("%s %s %s", g.any(depth-1), compare, g.any(depth-1))
}

func (g *generator) where() string {
	if g.IntN(4) == 0 {
		return ""
	}
	return " WHERE " + g.truth(g.IntN(3))
}

func (g *generator) aggregate() string {
	return g.pick("COUNT(*)", "COUNT("+g.any(1)+")", "COUNT(DISTINCT "+g.column(every)+")", "SUM("+g.number(1)+")", "AVG("+g.number(1)+")",
		"MIN("+g.number(1)+")", "MAX("+g.column([]string{"v", "c", "x", "vv", "dt", "dm", "ts", "tm", "n"})+")", "SUM(DISTINCT "+g.column(numbers)+")", "AVG(DISTINCT "+g.column(numbers)+")")
}

type kind struct {
	name string
	make func(*generator) string
	// The table to look at afterwards is called like the kind, with a 1.
	changes bool
}

func values(g *generator) string {
	return g.pick("0", "1", "2", "3", "NULL", "'7'", "'x'", "2.5", "-1", "99999999999", "'2026-01-01'", "''", "1000", "'12a'", "DEFAULT", "1+1", "'abcdefghijk'")
}

var statements = []kind{
	{"values", func(g *generator) string {
		g.tables = nil
		return fmt.Sprintf("SELECT id, %s AS x1, %s AS x2 FROM a1", g.any(3), g.any(2))
	}, false},
	{"filter", func(g *generator) string {
		g.tables = nil
		return fmt.Sprintf("SELECT id, %s FROM a1%s", g.column(every), g.where())
	}, false},
	{"join", func(g *generator) string {
		g.tables = []string{"a", "b"}
		defer func() { g.tables = nil }()
		on := g.pick("a.i=b.i", "a.v=b.v", "a.id=b.id", "a.y=b.y", "a.n=b.i", "a.v=b.vv", "a.dt=b.dt", "a.bu=b.id", "a.e=b.e", "a.id=b.ti", "a.i=b.i AND a.ti=b.ti", "a.v=b.v AND b.i>1", "a.id<b.ti", g.truth(1))
		first := "a1 a"
		if on == "a.v=b.vv" {
			// MySQL looks up values in the index of v by its own collation, in which spaces at the
			// end count, and misses rows that are equal by the one of the comparison.
			first += " IGNORE INDEX (v)"
		}
		return fmt.Sprintf("SELECT a.id, b.id, %s FROM %s %s b1 b ON %s%s", g.any(1), first, g.pick("JOIN", "LEFT JOIN", "RIGHT JOIN", "JOIN"), on, g.where())
	}, false},
	{"group", func(g *generator) string {
		g.tables = nil
		key := g.pick(g.column(every), g.column(texts), g.number(1), g.text(1))
		having := g.pick("", "", "", " HAVING COUNT(*)>1", " HAVING "+g.aggregate()+" IS NOT NULL")
		return fmt.Sprintf("SELECT %s AS k, %s, %s FROM a1%s GROUP BY k%s", key, g.aggregate(), g.aggregate(), g.where(), having)
	}, false},
	{"total", func(g *generator) string {
		g.tables = nil
		return fmt.Sprintf("SELECT %s, %s, %s FROM b1%s", g.aggregate(), g.aggregate(), g.aggregate(), g.where())
	}, false},
	{"order", func(g *generator) string {
		g.tables = nil
		return fmt.Sprintf("SELECT %s, id FROM a1%s ORDER BY %s%s, id LIMIT %d OFFSET %d", g.column(every), g.where(), g.column(every), g.pick("", " DESC"), g.IntN(20), g.IntN(5))
	}, false},
	{"distinct", func(g *generator) string {
		g.tables = nil
		return fmt.Sprintf("SELECT DISTINCT %s, %s FROM a1%s", g.column(every), g.pick("1", g.column(every)), g.where())
	}, false},
	{"subquery", func(g *generator) string {
		g.tables = []string{"a"}
		defer func() { g.tables = nil }()
		outer := g.truth(1)
		g.tables = []string{"b"}
		inner := g.truth(1)
		link := g.pick("b.i=a.i", "b.v=a.v", "b.id=a.id", "b.y=a.y AND b.id>a.id", "b.id<a.ti", "1")
		sub := g.pick(
			fmt.Sprintf("EXISTS (SELECT 1 FROM b1 b WHERE %s AND %s)", link, inner),
			fmt.Sprintf("NOT EXISTS (SELECT 1 FROM b1 b WHERE %s AND %s)", link, inner),
			fmt.Sprintf("a.i %sIN (SELECT b.i FROM b1 b WHERE %s)", g.pick("", "NOT "), inner),
			fmt.Sprintf("a.v %sIN (SELECT b.v FROM b1 b WHERE %s)", g.pick("", "NOT "), link),
			fmt.Sprintf("a.id > (SELECT %s FROM b1 b WHERE %s)", g.pick("MAX(b.i)", "COUNT(*)", "MIN(b.id)", "AVG(b.ti)"), link),
			fmt.Sprintf("a.i %s %s (SELECT b.i FROM b1 b WHERE %s)", g.pick("=", ">", "<", "<>", ">="), g.pick("ANY", "ALL"), inner))
		if g.IntN(4) == 0 {
			return fmt.Sprintf("SELECT a.id, (SELECT %s FROM b1 b WHERE %s) AS q FROM a1 a", g.pick("MAX(b.v)", "COUNT(*)", "SUM(b.n)"), link)
		}
		return fmt.Sprintf("SELECT a.id FROM a1 a WHERE %s %s %s", outer, g.pick("AND", "OR"), sub)
	}, false},
	{"derived", func(g *generator) string {
		g.tables = nil
		return fmt.Sprintf("SELECT q.k, q.n, a.id FROM (SELECT %s AS k, COUNT(*) AS n FROM b1%s GROUP BY k) q JOIN a1 a ON a.i=q.n", g.column(every), g.where())
	}, false},
	{"union", func(g *generator) string {
		g.tables = nil
		return fmt.Sprintf("(SELECT %s AS u FROM a1%s) UNION %s(SELECT %s FROM b1%s)", g.column(every), g.where(), g.pick("", "ALL "), g.column(every), g.where())
	}, false},
	{"insert", func(g *generator) string {
		rows := []string{}
		for range 1 + g.IntN(3) {
			rows = append(rows, fmt.Sprintf("(%s, %s, %s, %s)", g.pick("NULL", "0", "3", "20", "DEFAULT"), values(g), values(g), values(g)))
		}
		after := g.pick("", "", " ON DUPLICATE KEY UPDATE v='dup'", " ON DUPLICATE KEY UPDATE k=VALUES(k)+1, n=n+1", " ON DUPLICATE KEY UPDATE v=CONCAT(v, VALUES(v))")
		how := "INSERT"
		if after == "" {
			how = g.pick("INSERT", "INSERT IGNORE", "REPLACE")
		}
		return fmt.Sprintf("%s INTO i1 (id, k, v, n) VALUES %s%s", how, strings.Join(rows, ", "), after)
	}, true},
	{"insert select", func(g *generator) string {
		return fmt.Sprintf("%s INTO i1 (k, v, n) SELECT %s, %s, %s FROM b1 WHERE id<%d ORDER BY id", g.pick("INSERT", "INSERT IGNORE", "REPLACE"), g.column(numbers), g.column(texts), g.column(every), g.IntN(6))
	}, true},
	{"update", func(g *generator) string {
		set := g.pick("k=k+1", "v='z'", "v=CONCAT(v, k)", "n=n*2", "n=1000000", "k=NULL", "v=NULL", "dt=DATE_ADD(dt, INTERVAL 1 MONTH)", "k=v", "n='abc'", "id=id+10", "id=id+1", "dt='2026-02-30'", "v=DEFAULT, k=id", "k=k", "v='abcdefghijkl'")
		where := g.pick("", " WHERE id=2", " WHERE k=1", " WHERE v IS NULL", " WHERE id>1 AND n<2", " WHERE v='A'", " WHERE dt>='2026-01-01'", " WHERE k IN (1,7)", " WHERE id=(SELECT MAX(i) FROM b1 WHERE i<4)")
		return "UPDATE u1 SET " + set + where + g.pick("", "", " ORDER BY id DESC", " ORDER BY id LIMIT 1")
	}, true},
	{"delete", func(g *generator) string {
		where := g.pick("", " WHERE id=2", " WHERE k=1", " WHERE v IS NULL", " WHERE v='x'", " WHERE k IN (SELECT i FROM a1)", " WHERE id>2 OR k=1", " WHERE k+0=2")
		return "DELETE FROM d1" + where + g.pick("", "", " ORDER BY id DESC LIMIT 1", " LIMIT 2")
	}, true},
	{"define", definition, true},
	{"sets", func(g *generator) string {
		g.tables = nil
		column := g.column(every)
		q := fmt.Sprintf("(SELECT %s AS u FROM a1%s)", column, g.where())
		for range 1 + g.IntN(2) {
			other := g.pick(column, column, g.column(every))
			q += fmt.Sprintf(" %s %s(SELECT %s FROM b1%s)", g.pick("EXCEPT", "INTERSECT", "UNION"), g.pick("", "ALL "), other, g.where())
		}
		return q
	}, false},
	// Values that come from queries and from the columns before them.
	{"insert queries", func(g *generator) string {
		value := func() string {
			return g.pick(values(g), values(g), "(SELECT MAX("+g.column(numbers)+") FROM a1)", "(SELECT "+g.column(every)+" FROM b1 WHERE id="+g.pick("1", "2", "99")+")",
				"(SELECT v FROM a1 WHERE id=i1.k)", "k", "k+1", "v", "n*2", "CONCAT(v, k)", "DEFAULT(k)", "DEFAULT(n)")
		}
		rows := []string{}
		for range 1 + g.IntN(3) {
			rows = append(rows, fmt.Sprintf("(%s, %s, %s, %s)", g.pick("3", "20", "21", "(SELECT MIN(id) FROM a1)"), value(), value(), value()))
		}
		after := g.pick("", " AS new(a, b, c, d) ON DUPLICATE KEY UPDATE v=c, n=n+d", " AS new ON DUPLICATE KEY UPDATE k=(SELECT COUNT(*) FROM a1 WHERE ti>new.k), v=k",
			" ON DUPLICATE KEY UPDATE n=(SELECT MAX(n) FROM b1 WHERE i=i1.k), v='dup'")
		return fmt.Sprintf("INSERT %sINTO i1 (id, k, v, n) VALUES %s%s", g.pick("", "", map[bool]string{true: "IGNORE ", false: ""}[after == ""]), strings.Join(rows, ", "), after)
	}, true},
	{"joins", func(g *generator) string { return (&joins{generator: g}).query() }, false},
	{"joins change", func(g *generator) string { return (&joins{generator: g}).change() }, true},
	{"zones", zonesQuery, false},
	{"zones change", zonesChange, true},
	{"digits", digitsQuery, false},
}
