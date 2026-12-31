package sql

import (
	"slices"
	"strconv"
	"strings"

	"github.com/Percona-Lab/FunDB/internal/geo"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// Definitions are stored as MySQL writes them. This is how MariaDB does.

// displayWidths are those of MariaDB's integer types, signed and unsigned.
var displayWidths = map[store.ColumnType][2]int{"tinyint": {4, 3}, "smallint": {6, 5}, "mediumint": {9, 8}, "int": {11, 10}, "bigint": {20, 20}}

// typeName returns the type of a column as the session's database shows it.
func (s *Session) typeName(c *store.Column) string {
	if !s.maria() {
		return columnTypeName(c)
	}
	switch widths, isInteger := displayWidths[c.Type]; {
	case c.Type == store.YearType:
		return "year(4)"
	case isInteger && c.Display == 0:
		own := *c
		if own.Display = widths[0]; c.Unsigned {
			own.Display = widths[1]
		}
		return fullTypeName(&own)
	}
	return fullTypeName(c)
}

func (s *Session) nowText(c *store.Column) string {
	switch {
	case !s.maria():
		return currentTimestampText(c)
	case c.Scale > 0:
		return "current_timestamp(" + strconv.Itoa(c.Scale) + ")"
	}
	return "current_timestamp()"
}

// expression returns a stored expression as it is shown.
func (s *Session) expression(text string) string {
	text = shownCasts(showCollect(text))
	if s.logging {
		return calledInMySQL(oracleInMySQL(text))
	}
	if s.maria() {
		return fewerParentheses(text)
	}
	return text
}

// defaultExpression is expression for a DEFAULT, in which MariaDB puts what is
// neither a function nor a constant in parentheses.
func (s *Session) defaultExpression(text string) string {
	if text = shownCasts(text); s.logging {
		text = oracleInMySQL(text)
	}
	if !s.maria() {
		if s.logging {
			text = calledInMySQL(text)
		}
		return "(" + text + ")"
	}
	if strings.HasPrefix(text, "(") {
		return "(" + fewerParentheses(text) + ")"
	}
	return fewerParentheses(text)
}

// Operators bind more tightly the higher their number is.
const (
	bindsOr = iota + 1
	bindsXor
	bindsAnd
	bindsNot
	bindsComparison
	bindsBitOr
	bindsBitAnd
	bindsShift
	bindsSum
	bindsProduct
	bindsPower
	bindsUnary
	bindsCollate
	bindsAll
)

var operatorWords = map[string]int{"or": bindsOr, "xor": bindsXor, "and": bindsAnd, "not": bindsNot, "is": bindsComparison, "in": bindsComparison, "like": bindsComparison,
	"regexp": bindsComparison, "rlike": bindsComparison, "between": bindsComparison, "escape": bindsComparison, "div": bindsProduct, "mod": bindsProduct, "collate": bindsCollate}

var operatorSigns = map[string]int{"|": bindsBitOr, "&": bindsBitAnd, "<<": bindsShift, ">>": bindsShift, "+": bindsSum, "-": bindsSum, "*": bindsProduct, "/": bindsProduct, "%": bindsProduct,
	"^": bindsPower, "~": bindsUnary, "!": bindsUnary, "=": bindsComparison, "<": bindsComparison, ">": bindsComparison, "<=": bindsComparison, ">=": bindsComparison, "<>": bindsComparison, "<=>": bindsComparison, "||": bindsOr, "&&": bindsAnd}

// beforeOperand are the words after which a parenthesis begins an expression.
var beforeOperand = []string{"where", "having", "select", "distinct", "when", "then", "else", "case", "by", "return"}

// mariaNames are functions that MariaDB shows under another name.
var mariaNames = map[string]string{"length": "octet_length", "upper": "ucase", "lower": "lcase", "now": "current_timestamp"}

func init() {
	for name := range strings.FieldsSeq("x y area astext boundary buffer centroid contains convexhull crosses dimension endpoint envelope equals exteriorring geometryn geometrytype " +
		"interiorringn isclosed isempty isring issimple numgeometries numinteriorrings numpoints pointn pointonsurface startpoint touches within") {
		mariaNames[name] = "st_" + name
	}
	for name := range mariaGeoFunctions {
		if strings.HasSuffix(name, "fromtext") {
			mariaNames[name] = "st_geometryfromtext"
		} else if strings.HasSuffix(name, "fromwkb") {
			mariaNames[name] = "st_geometryfromwkb"
		}
	}
	for name, shown := range map[string]string{"aswkt": "st_astext", "st_aswkt": "st_astext", "asbinary": "st_aswkb", "aswkb": "st_aswkb", "st_asbinary": "st_aswkb",
		"st_srid": "srid", "glength": "st_length", "disjoint": "mbrdisjoint", "intersects": "mbrintersects", "overlaps": "mbroverlaps", "mbrequal": "mbrequals", "mbrtouches": "st_touches"} {
		mariaNames[name] = shown
	}
	mariaNames["srid"] = "st_srid" // for the loop only
	for name := range mariaGeoFunctions {
		if _, known := geoFunctions[name]; known {
			continue
		}
		if shown := mariaNames[name]; shown != "" {
			namesInMySQL[name] = shown
		}
	}
	delete(mariaNames, "srid")
}

// namesInMySQL are the names of MariaDB's spatial functions that MySQL has under others.
var namesInMySQL = map[string]string{}

// calledInMySQL returns an expression or a query with those names.
func calledInMySQL(text string) string {
	var cuts []cut
	l := &lexer{text: text}
	var last, before token
	for t := l.next(); t.kind != 0; before, last, t = last, t, l.next() {
		if t.kind == 'c' && t.text == "(" && last.kind == 'w' && before.text != "." && !before.isOne("FUNCTION", "PROCEDURE", "CALL", "INTO", "TABLE", "EXISTS", "KEY", "INDEX") {
			if name := namesInMySQL[strings.ToLower(last.text)]; name != "" {
				cuts = append(cuts, cut{last.at, last.at + len(last.text), name})
			}
		}
	}
	for _, c := range slices.Backward(cuts) {
		text = text[:c.from] + c.text + text[c.to:]
	}
	return text
}

// parenthesized is a part of an expression between tokens: what binds least in it.
type parenthesized struct {
	open, close int
	binds       int
	needed      bool
}

// fewerParentheses removes those that make no difference from an expression or a
// query.
func fewerParentheses(text string) string {
	type part struct {
		token
		binds  int // of an operator
		prefix bool
		drop   bool
	}
	var toks []part
	l := &lexer{text: text}
	for t := l.next(); t.kind != 0; t = l.next() {
		if n := len(toks); t.kind == 'c' && n > 0 && toks[n-1].kind == 'c' && toks[n-1].at+len(toks[n-1].text) == t.at {
			if _, isSign := operatorSigns[toks[n-1].text+t.text]; isSign {
				toks[n-1].text += t.text
				continue
			}
		}
		toks = append(toks, part{token: t})
	}
	// ended tells whether an operand ends before i
	ended := func(i int) bool {
		if i == 0 {
			return false
		}
		switch p := toks[i-1]; p.kind {
		case 'c':
			return p.text == ")"
		case 'w':
			return operatorWords[strings.ToLower(p.text)] == 0 && !slices.Contains(beforeOperand, strings.ToLower(p.text))
		}
		return true
	}
	for i := range toks {
		t := &toks[i]
		switch t.kind {
		case 'c':
			if t.binds = operatorSigns[t.text]; t.binds > 0 && !ended(i) {
				t.binds, t.prefix = bindsUnary, true
			}
		case 'w':
			if t.binds = operatorWords[strings.ToLower(t.text)]; t.binds == bindsNot && ended(i) { // a NOT IN (b)
				t.binds = bindsComparison
			}
		}
	}
	// scan returns what binds least from i to the end of the parentheses or CASE.
	var scan func(i int) (end, least int)
	scan = func(i int) (int, int) {
		least, between := bindsAll, 0
		for ; i < len(toks); i++ {
			t := &toks[i]
			switch {
			case t.is("between"):
				between++
			case t.is("and") && between > 0:
				between--
				t.binds = bindsComparison
			case t.is("case"):
				i, _ = scan(i + 1)
				continue
			case t.is("end") || t.kind == 'c' && t.text == ")":
				return i, least
			case t.kind == 'c' && t.text == "(":
				left, starts := 0, i == 0 || toks[i-1].binds > 0 || slices.Contains(beforeOperand, strings.ToLower(toks[i-1].text)) ||
					toks[i-1].kind == 'c' && (toks[i-1].text == "(" || toks[i-1].text == ",")
				keep := i > 0 && (toks[i-1].is("in") || toks[i-1].is("not")) || i+1 < len(toks) && (toks[i+1].is("select") || toks[i+1].is("with"))
				if i > 0 {
					left = toks[i-1].binds
				}
				end, inside := scan(i + 1)
				right := 0
				if end+1 < len(toks) {
					right = toks[end+1].binds
					if next := toks[end+1]; next.is("over") || next.kind == 'c' && next.text == "." {
						keep = true
					}
				}
				list := false
				for depth, j := 0, i+1; j < end; j++ {
					if toks[j].kind != 'c' {
						continue
					}
					switch toks[j].text {
					case "(":
						depth++
					case ")":
						depth--
					case ",":
						list = list || depth == 0
					}
				}
				same := inside == left && (left == bindsOr || left == bindsAnd)
				if starts && !keep && !list && end < len(toks) && (inside > left || same) && inside >= right {
					t.drop, toks[end].drop = true, true
					least = min(least, inside)
				}
				i = end
				continue
			}
			if t.binds > 0 && !t.prefix {
				least = min(least, t.binds)
			} else if t.prefix {
				least = min(least, bindsUnary)
			}
		}
		return i, least
	}
	for i := 0; i < len(toks); i++ {
		i, _ = scan(i)
	}
	var b strings.Builder
	at := 0
	for i, t := range toks {
		b.WriteString(text[at:t.at])
		at = t.at + len(t.text)
		name := ""
		if t.kind == 'w' && i+1 < len(toks) && toks[i+1].text == "(" {
			name = mariaNames[strings.ToLower(t.text)]
		} else if t.kind == 'w' && i+1 < len(toks) && toks[i+1].kind == 's' && strings.EqualFold(t.text, "_utf8mb4") {
			continue // the character set of a text
		}
		switch {
		case t.drop:
		case name != "":
			b.WriteString(name)
		case t.text == "%":
			b.WriteString("MOD")
		default:
			b.WriteString(t.text)
		}
	}
	return b.String() + text[at:]
}

// constraintPrefix begins the names that MariaDB makes up for checks.
const constraintPrefix = "CONSTRAINT_"

// nameCheck returns the name for the i-th check without one.
func (d *design) nameCheck(i int) string {
	if d.maria {
		return constraintPrefix + strconv.Itoa(i)
	}
	return d.name + "_chk_" + strconv.Itoa(i)
}

func (d *design) foreignPrefix() string {
	if d.maria {
		return ""
	}
	return d.name + "_ibfk_"
}

// forMySQL returns t with names of constraints that are unique in a schema, as
// MySQL needs them. MariaDB's are unique in a table. Columns of types that MySQL
// lacks are text there. What is computed from them could differ, so MySQL gets the
// values of such columns and no checks and indexes of this kind.
func forMySQL(t *store.Table) *store.Table {
	if t.Partitioning != nil && slices.ContainsFunc(t.Partitioning.Parts, func(x *store.Partition) bool { return x.Rest }) {
		own := *t
		own.Partitioning, t = nil, &own // MySQL has no DEFAULT partitions
	}
	ofVectors := func(ix *store.Index) bool { return ix.Vector != nil }
	lacking := func(c *store.Column) bool {
		return c.Exact || c.Unversioned || c.Type.IsAddress() || c.RowTime != "" || onlyHere(t, c.Generated) || onlyHere(t, c.DefaultExpr)
	}
	if t.Period == nil && len(t.Checks) == 0 && len(t.ForeignKeys) == 0 && !slices.ContainsFunc(t.FullText, ofVectors) && !slices.ContainsFunc(t.Columns, lacking) {
		return t
	}
	out := *t
	out.Checks, out.ForeignKeys, out.Versioning, out.Period, out.KeyPeriod = nil, nil, nil, nil, false
	out.FullText = slices.DeleteFunc(slices.Clone(t.FullText), ofVectors) // MySQL has none
	out.Columns = slices.Clone(t.Columns)
	var gone []int // hidden columns for indexes that MySQL cannot have
	for i, c := range t.Columns {
		if !lacking(c) && !c.Exact {
			continue
		}
		own := *c.InMySQL()
		own.Hidden, own.Unversioned = own.Hidden || c.Implicit, false
		if c.Exact {
			own.Default = nil // rows in the log have all values
			own.SRID = nil    // it means nothing in MariaDB
			if own.Shape == geo.Collection {
				own.Shape = geo.Any
			}
		}
		if onlyHere(t, c.DefaultExpr) {
			own.DefaultExpr = ""
		}
		if c.Generated != "" && (c.Type.IsAddress() || onlyHere(t, c.Generated)) {
			if own.Generated, own.Stored = "", false; c.Hidden {
				gone = append(gone, i)
			}
		}
		out.Columns[i] = &own
	}
	out.Indexes = slices.DeleteFunc(slices.Clone(t.Indexes), func(ix *store.Index) bool {
		return slices.ContainsFunc(ix.Columns, func(c int) bool {
			return slices.Contains(gone, c) || ix.Name != "PRIMARY" && t.Columns[c].Type == store.GeometryType
		})
	})
	for _, k := range t.Checks {
		if onlyHere(t, k.Expr) {
			continue
		}
		own := *k
		if n, isNumbered := strings.CutPrefix(k.Name, constraintPrefix); isNumbered {
			own.Name = t.Name + "_chk_" + n
		} else if k.Column != "" || k.Period {
			own.Name = t.Name + "_chk_" + k.Name
		}
		out.Checks = append(out.Checks, &own)
	}
	for _, k := range t.ForeignKeys {
		own := *k
		if _, err := strconv.Atoi(k.Name); err == nil {
			own.Name = t.Name + "_ibfk_" + k.Name
		}
		out.ForeignKeys = append(out.ForeignKeys, &own)
	}
	return &out
}

// keyText describes a foreign key. RESTRICT is what MariaDB does anyway.
func (s *Session) keyText(k *store.ForeignKey, columns []*store.Column, schema string) string {
	if s.maria() {
		own := *k
		for _, action := range []*string{&own.OnDelete, &own.OnUpdate} {
			if *action == "RESTRICT" {
				*action = ""
			}
		}
		k = &own
	}
	return foreignKeyText(k, columns, schema)
}

// renamedIn returns a stored expression with another name for a column.
func renamedIn(text, old, name string) string {
	l := &lexer{text: text}
	var b strings.Builder
	at := 0
	for t := l.next(); t.kind != 0; t = l.next() {
		if t.kind == 'q' && strings.EqualFold(t.text, quoteName(old)) {
			b.WriteString(text[at:t.at] + quoteName(name))
			at = t.at + len(t.text)
		}
	}
	return b.String() + text[at:]
}
