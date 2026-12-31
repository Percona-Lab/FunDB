package sql

import "strings"

// partitionCuts returns the changes for what the parser does not know about partitions. A
// name that begins with optionalMark stands for something else: alone for ALL.
func partitionCuts(t tokens) (cuts []cut) {
	if !t.at(0, "ALTER") && !t.at(0, "CREATE") {
		return nil
	}
	for i := range t.list {
		if t.at(i, "ANALYZE", "PARTITION", "ALL") {
			cuts = append(cuts, cut{t.start(i + 2), t.after(i + 2), "`" + optionalMark + "`"})
		}
		if t.at(i, "VALUES") && (t.at(i+1, "LESS") || t.at(i+1, "IN")) && i > 1 && (t.at(i-2, "(") || t.at(i-2, ",")) { // MariaDB does not need the word
			cuts = append(cuts, cut{t.start(i - 1), t.start(i - 1), "PARTITION "})
		}
		for name, number := range map[string]string{"MYSQL51": "1", "MYSQL55": "2"} {
			if t.at(i, "KEY", "ALGORITHM", "=", name) {
				cuts = append(cuts, cut{t.start(i + 3), t.after(i + 3), number})
			}
		}
	}
	// The parser wants REORGANIZE PARTITION first. How to lock does not matter.
	first := -1
	for i := 2; i+2 < len(t.list) && i < 16; i++ {
		if t.at(i, "ALGORITHM") || t.at(i, "LOCK") {
			if first < 0 {
				first = i
			}
		} else if first >= 0 && t.at(i, "REORGANIZE", "PARTITION") {
			return append(cuts, cut{t.start(first), t.start(i), ""})
		}
	}
	return append(cuts, conversion(t)...)
}

// conversion returns the changes that make CONVERT PARTITION and CONVERT TABLE, which
// MariaDB has, an EXCHANGE PARTITION and an ADD PARTITION with marked names. The one of the
// new partition has everything: the partition, schema and table, and whether to check.
func conversion(t tokens) []cut {
	i := 2 // where the name of the table ends
	for i < len(t.list) && !t.at(i, "CONVERT") {
		i++
	}
	name := func(i int) (schema, table string, end int) {
		if table, end = t.list[i].name(), i+1; t.at(end, ".") && end+1 < len(t.list) {
			schema, table, end = table, t.list[end+1].name(), end+2
		}
		return schema, table, end
	}
	quoted := func(s string) string { return "`" + strings.ReplaceAll(s, "`", "``") + "`" }
	if !t.at(1, "TABLE") || i > 6 || i+5 >= len(t.list) {
		return nil
	}
	if t.at(i, "CONVERT", "PARTITION") && t.at(i+3, "TO", "TABLE") {
		return []cut{{t.start(i), t.start(i + 5), "EXCHANGE PARTITION " + quoted(optionalMark+t.list[i+2].name()) + " WITH TABLE "}}
	}
	if !t.at(i, "CONVERT", "TABLE") {
		return nil
	}
	schema, table, j := name(i + 2)
	if !t.at(j, "TO", "PARTITION") || j+2 >= len(t.list) {
		return nil
	}
	checks, end := "1", len(t.text)
	for k := j + 3; k < len(t.list); k++ {
		if t.at(k, "WITH", "VALIDATION") || t.at(k, "WITHOUT", "VALIDATION") {
			end = t.start(k)
			if t.at(k, "WITHOUT") {
				checks = ""
			}
		}
	}
	marked := strings.Join([]string{"", t.list[j+2].name(), schema, table, checks}, optionalMark)
	return []cut{{t.start(i), t.after(j + 2), "ADD PARTITION (PARTITION " + quoted(marked)}, {end, len(t.text), ")"}}
}

// tooManyValues tells apart the two errors that MySQL has for a list of values that does
// not suit the columns of a partitioning: with too few it is one of the syntax.
func tooManyValues(query string) bool {
	var t tokens
	l := &lexer{text: query}
	for x := l.next(); x.kind != 0; x = l.next() {
		t.list = append(t.list, x)
	}
	items := func(i int) (n int) { // in the parentheses at i
		n = 1
		for end := t.closing(i); i < end; i++ {
			if i++; t.at(i, "(") {
				i = t.closing(i)
			} else if i--; t.at(i, ",") {
				n++
			}
		}
		return n
	}
	columns := 1
	for i := range t.list {
		switch {
		case t.at(i, "COLUMNS", "("):
			columns = items(i + 1)
		case t.at(i, "THAN", "("):
			if n := items(i + 1); n != columns {
				return n > columns
			}
		case t.at(i, "IN", "(", "("):
			for j := i + 2; t.at(j, "("); j = t.closing(j) + 2 {
				if n := items(j); n != columns {
					return n > columns
				}
			}
		}
	}
	return false
}

// partitionNames returns those of ANALYZE PARTITION, nil for all.
func partitionNames(names []string) []string {
	if len(names) == 1 && strings.HasPrefix(names[0], optionalMark) {
		return nil
	}
	return names
}
