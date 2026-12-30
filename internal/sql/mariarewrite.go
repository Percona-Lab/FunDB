package sql

import (
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
)

// cut replaces a part of a statement.
type cut struct {
	from, to int
	text     string
}

// tokens is a statement in pieces.
type tokens struct {
	list []token
	text string
}

func (t tokens) at(i int, words ...string) bool {
	for j, w := range words {
		if i+j < 0 || i+j >= len(t.list) || !t.list[i+j].is(w) && t.list[i+j].text != w {
			return false
		}
	}
	return true
}

// start is where token i begins, and the end of the text before it.
func (t tokens) start(i int) int {
	if i < len(t.list) {
		return t.list[i].at
	}
	return len(t.text)
}

func (t tokens) after(i int) int { return t.list[i].at + len(t.list[i].text) }

func (t tokens) isCount(i int) bool {
	if i >= len(t.list) {
		return false
	}
	if t.list[i].text == "?" {
		return true
	}
	_, err := strconv.ParseUint(t.list[i].text, 10, 64)
	return err == nil
}

// closing returns the token that closes the parenthesis at i, or the number of
// tokens.
func (t tokens) closing(i int) int {
	depth := 0
	for ; i < len(t.list); i++ {
		if t.at(i, "(") {
			depth++
		} else if t.at(i, ")") {
			if depth--; depth == 0 {
				break
			}
		}
	}
	return i
}

// optionalMark begins a name in ALTER TABLE that stood behind IF [NOT] EXISTS
// where the parser does not know it.
const optionalMark = "\x04"

// limitMark begins a separator of GROUP_CONCAT that has a LIMIT before it.
const limitMark = "\x03limit "

// mariaCuts returns the changes for clauses that only MariaDB has.
func mariaCuts(t tokens) []cut {
	var cuts []cut
	replace := func(i, j int, text string) { cuts = append(cuts, cut{t.start(i), t.after(j - 1), text}) }
	either := func(i int, words ...string) bool { return i < len(t.list) && t.list[i].isOne(words...) }
	updates := false
	for i := range t.list {
		switch {
		case t.at(i, "ON", "DUPLICATE", "KEY", "UPDATE"):
			updates = true
		case updates && t.at(i, "VALUE", "(") && !t.at(i-1, "."):
			replace(i, i+1, "VALUES")
		case t.at(i, "PREVIOUS", "VALUE", "FOR") && i+3 < len(t.list):
			last := i + 3
			if t.at(last+1, ".") && last+2 < len(t.list) {
				last += 2
			}
			replace(i, last+1, "LASTVAL("+t.text[t.start(i+3):t.after(last)]+")")
		case t.at(i, "VALUES", "(") && !t.at(i-2, "DEFAULT", "(") && !t.at(0, "INSERT") && !t.at(0, "REPLACE"): // MySQL wants ROW(...)
			for j := i + 1; t.at(j, "("); j++ {
				cuts = append(cuts, cut{t.start(j), t.start(j), " ROW"})
				if j = t.closing(j) + 1; !t.at(j, ",") {
					break
				}
			}
		case t.at(i, "SETVAL", "("):
			replace(i, i+1, setValue)
		case t.at(i, "OFFSET") && t.isCount(i+1) && either(i+2, "ROW", "ROWS"):
			count, end := "18446744073709551615", i+3
			if n, e, found := t.fetch(end); found {
				count, end = n, e
			}
			replace(i, end, "LIMIT "+t.list[i+1].text+", "+count)
		case t.at(i, "FETCH") && !(i >= 3 && t.at(i-3, "OFFSET")):
			if n, end, found := t.fetch(i); found {
				replace(i, end, "LIMIT "+n)
			}
		case t.at(i, "JSON_VALUE", "("): // RETURNING type
			end := t.closing(i + 1)
			for k := i + 2; k < end; k++ {
				if t.at(k, "RETURNING") && k+1 < end && !slices.ContainsFunc(t.list[k:end], func(x token) bool { return x.isOne("ON") }) {
					cuts = append(cuts, cut{t.start(i), t.start(i), "CAST("}, cut{t.start(k), t.after(k), ") AS"})
					break
				}
			}
		case t.at(i, "CAST", "("):
			j := t.closing(i + 1)
			for k := j - 1; k > i && k > j-8 && j < len(t.list); k-- {
				if !t.at(k, "AS") {
					continue
				}
				if either(k+1, "INT", "INTEGER", "BIGINT") && k+2 == j {
					replace(k+1, k+2, "SIGNED")
				} else if t.at(k+1, "VARCHAR", "(") {
					replace(k+1, k+2, "CHAR")
				}
				break
			}
		case t.at(i, "GROUP_CONCAT", "("):
			if c, found := t.concatLimit(i + 1); found {
				cuts = append(cuts, c...)
			}
		}
	}
	if len(t.list) == 0 || !t.list[0].isOne("CREATE", "ALTER", "DROP", "TRUNCATE", "RENAME", "OPTIMIZE") {
		return cuts
	}
	for i := 1; i < len(t.list); i++ {
		switch {
		case t.at(i, "PERSISTENT") && t.at(i-1, ")"):
			replace(i, i+1, "STORED")
		case t.at(i, "COMPRESSED") && (t.at(i-1, ")") || t.list[i-1].isOne("TINYBLOB", "BLOB", "MEDIUMBLOB", "LONGBLOB", "TINYTEXT", "TEXT", "MEDIUMTEXT", "LONGTEXT")):
			end := i + 1 // the storage engine decides about compression
			if t.at(end, "=") {
				end += 2
			}
			replace(i, end, " ")
		case t.at(i, "WAIT") && t.isCount(i+1):
			replace(i, i+2, " ")
		case t.at(i, "NOWAIT"):
			replace(i, i+1, " ")
		}
		if !t.at(0, "ALTER", "TABLE") {
			continue
		}
		j := i
		switch {
		case t.at(i, "DROP", "FOREIGN", "KEY"), t.at(i, "DROP", "CONSTRAINT"), t.at(i, "RENAME", "COLUMN"), t.at(i, "RENAME", "INDEX"), t.at(i, "RENAME", "KEY"):
			for j++; !t.at(j, "IF", "EXISTS") && j < i+3; j++ {
			}
			if t.at(j, "IF", "EXISTS") && j+2 < len(t.list) {
				replace(j, j+3, "`"+optionalMark+strings.ReplaceAll(t.list[j+2].name(), "`", "``")+"`")
			}
		case t.at(i, "ADD", "CONSTRAINT", "IF", "NOT", "EXISTS") && i+5 < len(t.list):
			replace(i+2, i+6, "`"+optionalMark+strings.ReplaceAll(t.list[i+5].name(), "`", "``")+"`")
		case t.at(i, "ADD", "PRIMARY", "KEY", "IF", "NOT", "EXISTS"):
			replace(i, i+6, "ADD CONSTRAINT `"+optionalMark+"` PRIMARY KEY")
		case t.at(i, "ADD", "UNIQUE"), t.at(i, "ADD", "FULLTEXT"), t.at(i, "ADD", "VECTOR"), t.at(i, "ADD", "FOREIGN", "KEY"):
			for j += 2; !t.at(j, "IF", "NOT", "EXISTS") && j < i+3; j++ {
			}
			if !t.at(j, "IF", "NOT", "EXISTS") || j+3 >= len(t.list) {
				continue
			}
			name, last := "", j+3
			if !t.at(last, "(") {
				name = strings.ReplaceAll(t.list[last].name(), "`", "``")
				last++
			}
			name = " `" + optionalMark + name + "`"
			if t.at(i+1, "FOREIGN") {
				replace(i, last, "ADD CONSTRAINT"+name+" FOREIGN KEY")
			} else {
				replace(j, last, name)
			}
		}
	}
	return cuts
}

// fetch reads FETCH FIRST n ROWS ONLY at token i.
func (t tokens) fetch(i int) (count string, end int, found bool) {
	if !t.at(i, "FETCH", "FIRST") && !t.at(i, "FETCH", "NEXT") {
		return "", i, false
	}
	count, end = "1", i+2
	if t.isCount(end) {
		count = t.list[end].text
		end++
	}
	if t.at(end, "ROW", "ONLY") || t.at(end, "ROWS", "ONLY") {
		return count, end + 2, true
	}
	return "", i, false
}

// concatLimit moves the LIMIT of a GROUP_CONCAT, whose parenthesis opens at
// token i, into its separator.
func (t tokens) concatLimit(i int) ([]cut, bool) {
	end, limit, separator, depth := t.closing(i), 0, 0, 0
	for j := i; j < end; j++ {
		switch {
		case t.at(j, "("):
			depth++
		case t.at(j, ")"):
			depth--
		case depth == 1 && t.at(j, "LIMIT"):
			limit = j
		case depth == 1 && t.at(j, "SEPARATOR"):
			separator = j + 1
		}
	}
	if end == len(t.list) || limit == 0 {
		return nil, false
	}
	var numbers []string
	for j := limit + 1; j < end; j++ {
		if _, err := strconv.ParseUint(t.list[j].text, 10, 63); err == nil {
			numbers = append(numbers, t.list[j].text)
		}
	}
	mark := limitMark
	switch {
	case t.isCount(limit+1) && limit+2 == end && len(numbers) == 1:
		mark += "0 " + numbers[0]
	case limit+4 == end && len(numbers) == 2 && t.at(limit+2, ","):
		mark += numbers[0] + " " + numbers[1]
	case limit+4 == end && len(numbers) == 2 && t.at(limit+2, "OFFSET"):
		mark += numbers[1] + " " + numbers[0]
	default:
		return nil, false
	}
	mark += ";"
	if separator == 0 {
		return []cut{{t.start(limit), t.start(end), "SEPARATOR '" + mark + ",'"}}, true
	}
	if t.list[separator].kind != 's' {
		return nil, false
	}
	at := t.start(separator) + 1
	return []cut{{at, at, mark}, {t.start(limit), t.start(end), ""}}, true
}

// limitOf takes the limit of a GROUP_CONCAT out of its separator.
func limitOf(separator string) (offset, count uint64, rest string, found bool) {
	text, found := strings.CutPrefix(separator, limitMark)
	if !found {
		return 0, 0, separator, false
	}
	numbers, rest, _ := strings.Cut(text, ";")
	first, second, _ := strings.Cut(numbers, " ")
	offset, _ = strconv.ParseUint(first, 10, 63)
	count, _ = strconv.ParseUint(second, 10, 63)
	return offset, count, rest, true
}

// optional removes the marks for IF [NOT] EXISTS from the parts of ALTER TABLE
// and returns those that had one.
func optional(specs []*ast.AlterTableSpec) (own []*ast.AlterTableSpec, marked map[*ast.AlterTableSpec]bool) {
	marked = map[*ast.AlterTableSpec]bool{}
	for _, x := range specs {
		c := *x // the statement can run again
		spec := &c
		own = append(own, spec)
		names := []*string{&spec.Name, &spec.FromKey.O}
		if spec.Constraint != nil {
			k := *spec.Constraint
			spec.Constraint = &k
			names = append(names, &spec.Constraint.Name)
			marked[spec] = spec.Constraint.IfNotExists
		}
		if spec.OldColumnName != nil {
			c := *spec.OldColumnName
			spec.OldColumnName = &c
			names = append(names, &c.Name.O)
		}
		for _, n := range names {
			if rest, found := strings.CutPrefix(*n, optionalMark); found {
				*n, marked[spec] = rest, true
			}
		}
		if c := spec.OldColumnName; c != nil {
			c.Name = ast.NewCIStr(c.Name.O)
		}
		spec.FromKey = ast.NewCIStr(spec.FromKey.O)
	}
	return own, marked
}

// skips reports whether there is nothing to do for a part of ALTER TABLE with IF
// [NOT] EXISTS, and what to say about it.
func (a *alteration) skips(spec *ast.AlterTableSpec) error {
	missing := func(name string) error { return mysql.NewDefaultError(mysql.ER_CANT_DROP_FIELD_OR_KEY, name) }
	switch spec.Tp {
	case ast.AlterTableDropForeignKey:
		if !a.hasForeign(spec.Name) {
			return missing(spec.Name)
		}
	case ast.AlterTableDropCheck:
		if !a.hasConstraint(spec.Constraint.Name) {
			return missing(spec.Constraint.Name)
		}
	case ast.AlterTableRenameColumn:
		if name := spec.OldColumnName.Name.O; a.find(name) == nil {
			return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, name, a.old.Name)
		}
	case ast.AlterTableRenameIndex:
		if a.index(spec.FromKey.O) == nil {
			return mysql.NewDefaultError(mysql.ER_KEY_DOES_NOT_EXITS, spec.FromKey.O, a.old.Name)
		}
	case ast.AlterTableAddConstraint:
		k := spec.Constraint
		name := k.Name
		if name == "" && len(k.Keys) > 0 && k.Keys[0].Column != nil {
			name = k.Keys[0].Column.Name.O
		}
		switch k.Tp {
		case ast.ConstraintPrimaryKey:
			if a.index("PRIMARY") != nil || a.primary != nil && !a.primary[0].Hidden {
				return mysql.NewDefaultError(mysql.ER_MULTIPLE_PRI_KEY)
			}
		case ast.ConstraintForeignKey, ast.ConstraintCheck:
			if a.hasConstraint(name) {
				return mysql.NewError(1826, "Duplicate foreign key constraint name '"+name+"'")
			}
		default:
			if a.index(name) != nil || slices.ContainsFunc(a.keys, func(k keyDef) bool { return strings.EqualFold(k.name, name) }) {
				return mysql.NewDefaultError(mysql.ER_DUP_KEYNAME, name)
			}
		}
	}
	return nil
}

// hasConstraint reports whether DROP CONSTRAINT would find name.
func (a *alteration) hasConstraint(name string) bool {
	if ix := a.index(name); ix != nil && ix.Unique || a.hasForeign(name) {
		return true
	}
	for _, k := range a.checks {
		if strings.EqualFold(k.Name, name) {
			return true
		}
	}
	return strings.EqualFold(name, "PRIMARY") && a.primary != nil && !a.primary[0].Hidden
}
