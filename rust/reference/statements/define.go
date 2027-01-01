package main

import (
	"context"
	"fmt"
	"strings"
)

// sources are the columns that expressions of c1 can read, and that get the values of a1.
var sources = strings.Join(every, ", ")

// definition makes a table with the columns of a1 and others that expressions define.
func definition(g *generator) string {
	g.tables = nil
	types := func() string {
		return g.pick("INT", "BIGINT", "VARCHAR(20)", "VARCHAR(100)", "DECIMAL(12,3)", "DOUBLE", "DATE", "DATETIME", "CHAR(8)", "TINYINT UNSIGNED", "TIME", "INT UNSIGNED", "VARBINARY(40)", "TEXT")
	}
	l := []string{columns}
	for i := range 1 + g.IntN(2) {
		switch g.IntN(5) {
		case 0, 1:
			l = append(l, fmt.Sprintf("g%d %s %sAS (%s)%s%s", i, types(), g.pick("", "GENERATED ALWAYS "), g.any(2), g.pick("", " VIRTUAL", " STORED"), g.pick("", "", "", " NOT NULL", " COMMENT 'it''s'", " INVISIBLE", " UNIQUE")))
		case 2:
			l = append(l, fmt.Sprintf("g%d %s DEFAULT (%s)", i, types(), g.any(2)))
		case 3:
			l = append(l, fmt.Sprintf("%sCHECK (%s)%s", g.pick("", fmt.Sprintf("CONSTRAINT k%d ", 9-i)), g.truth(2), g.pick("", "", " NOT ENFORCED")))
		case 4:
			l = append(l, fmt.Sprintf("%s ((%s)%s%s)", g.pick("KEY", "INDEX x", "UNIQUE KEY"), g.any(1), g.pick("", " DESC"), g.pick("", ", i", ", v(3)")))
		}
	}
	return "CREATE TABLE c1 (" + strings.Join(l, ", ") + ")" + g.pick("", "", " COMMENT='c'", " COLLATE utf8mb4_bin", " ROW_FORMAT=COMPRESSED", " AUTO_INCREMENT=7")
}

// runDefinition creates c1, fills it, and returns its definition and rows.
func (s server) runDefinition(q string) answer {
	s.run("DROP TABLE IF EXISTS c1")
	a := s.run(q)
	if a.code != 0 {
		return a
	}
	var name, text string
	check(s.c.QueryRowContext(context.Background(), "SHOW CREATE TABLE c1").Scan(&name, &text))
	text = strings.Replace(text, "ENGINE=FoundationDB", "ENGINE=InnoDB", 1)
	for id := 1; id <= 8; id++ {
		b := s.run(fmt.Sprintf("INSERT INTO c1 (%s) SELECT %s FROM a1 WHERE id=%d", sources, sources, id))
		a.done += fmt.Sprintf("\nrow %d: %d %s %q", id, b.code, b.text, b.warnings)
	}
	c := s.run("SELECT * FROM c1")
	a.columns, a.rows, a.floats = c.columns, c.rows, c.floats
	a.done += "\n" + text
	return a
}
