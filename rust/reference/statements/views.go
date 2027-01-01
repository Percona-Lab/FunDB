package main

import (
	"context"
	"regexp"
	"slices"
)

// viewsSetup makes a view of each table that statements change, named like it with v_ before.
var viewsSetup = []string{
	"CREATE VIEW v_i1 AS SELECT * FROM i1 WHERE k IS NULL OR k<9 WITH CHECK OPTION",
	"CREATE VIEW v_u1 AS SELECT * FROM u1 WHERE id<11 WITH CHECK OPTION",
	"CREATE VIEW w_d1 AS SELECT * FROM d1 WHERE id>1",
	"CREATE VIEW v_d1 AS SELECT * FROM w_d1 WHERE id<5",
	"CREATE VIEW v_j1 AS SELECT * FROM j1 WHERE id>3",
	"CREATE VIEW w_j2 AS SELECT * FROM j2 WHERE b<7",
	"CREATE VIEW v_j2 AS SELECT * FROM w_j2 WHERE id>2 WITH CASCADED CHECK OPTION",
	"CREATE VIEW v_j3 AS SELECT * FROM j3 WHERE a IN (SELECT a FROM a1 WHERE a1.id=j3.b) OR b>2 WITH LOCAL CHECK OPTION",
}

var changedTable = regexp.MustCompile(`\b(i1|u1|d1|j[123])\b`)

// viewed is one of the other kinds of statements that do or do not change rows.
func viewed(g *generator, changes bool) string {
	var l []func(g *generator) string
	for _, k := range statements {
		if k.changes == changes && k.name != "define" && k.name[0] != 'z' && k.name[0] != 'v' && k.name[0] != 'k' {
			l = append(l, k.make)
		}
	}
	return l[g.IntN(len(l))](g)
}

// throughViews makes a statement that changes views instead of tables.
func throughViews(g *generator) string {
	q := viewed(g, true)
	all := []string{"i1", "u1", "d1", "j1", "j2", "j3"}
	kept := ""
	if g.IntN(3) == 0 {
		kept = all[g.IntN(len(all))]
	}
	return changedTable.ReplaceAllStringFunc(q, func(t string) string {
		if t == kept {
			return t
		}
		return "v_" + t
	})
}

// runView makes a view of a query, and returns its definition and rows.
func (s server) runView(q string) answer {
	a := s.run("CREATE OR REPLACE VIEW made AS " + q)
	if a.code != 0 {
		return a
	}
	var name, text, charset, collation string
	check(s.c.QueryRowContext(context.Background(), "SHOW CREATE VIEW made").Scan(&name, &text, &charset, &collation))
	a = s.run("SELECT * FROM made")
	a.warnings = nil // MySQL forgets most of those of a view
	a.done = "\n" + definer.ReplaceAllString(text, "")
	return a
}

var definer = regexp.MustCompile("DEFINER=`[^`]*`@`[^`]*` ")

func init() {
	statements = slices.Concat(statements, []kind{
		{"views", func(g *generator) string { return viewed(g, false) }, false},
		{"views change", throughViews, true},
	})
}
