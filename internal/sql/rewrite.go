package sql

import (
	"encoding/hex"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
)

// ownErrors are errors that the parser finds but which MySQL reports with their
// own code, not as an error in the syntax.
var ownErrors = []uint16{mysql.ER_WRONG_FIELD_TERMINATORS, mysql.ER_TOO_BIG_PRECISION, 1367, mysql.ER_WRONG_ARGUMENTS, mysql.ER_WRONG_USAGE, mysql.ER_TOO_BIG_SCALE, 1427, 1439, 1800, 1801, 1059, 1103, 1102, 1480, 1492, 1500, 1504, 1653, 1657}

var hexadecimal = regexp.MustCompile(`^0x[0-9a-fA-F]+$`)

var coded = regexp.MustCompile(`^\[[a-z]+:(\d+)\]`)

func parseError(query string, err error) error {
	text := err.Error()
	if m := coded.FindStringSubmatch(text); m != nil {
		message := text[len(m[0]):]
		n, _ := strconv.Atoi(m[1])
		switch code := uint16(n); {
		case code == mysql.ER_UNKNOWN_CHARACTER_SET:
			return unsupported("the character set in: " + message)
		case code == 1818:
			return mysql.NewError(1818, "Invalid display width. Use YEAR instead.")
		case code == 1653 && !tooManyValues(query):
		case code == 1800 || code == 1801: // the parser names the wrong word
			word := map[uint16]string{1800: "ALGORITHM", 1801: "LOCK"}[code]
			if m := regexp.MustCompile(`(?i)\b` + word + `\s*=?\s*(\w+)`).FindStringSubmatch(query); m != nil {
				message = "Unknown " + word + " '" + m[1] + "'"
				if code == 1801 {
					message = "Unknown LOCK type '" + m[1] + "'"
				}
			}
			return mysql.NewError(code, message)
		case slices.Contains(ownErrors, code):
			return mysql.NewError(code, message)
		}
	}
	if misplacedInto(query) {
		return errMisplacedInto
	}
	return mysql.NewError(mysql.ER_PARSE_ERROR, "You have an error in your SQL syntax; "+text)
}

// misplacedInto reports whether there is an INTO @variable inside parentheses.
func misplacedInto(query string) bool {
	l := &lexer{text: query}
	depth, selects := 0, false
	for t := l.next(); t.kind != 0; {
		next := l.next()
		switch {
		case t.kind == 'c' && t.text == "(":
			depth++
		case t.kind == 'c' && t.text == ")":
			depth--
		case t.is("SELECT") && depth > 0:
			selects = true
		case t.is("INTO") && depth > 0 && selects && (next.kind == 'v' || strings.HasPrefix(next.text, "@")):
			return true
		}
		t = next
	}
	return false
}

// atOnce finds that in START TRANSACTION. Along with READ ONLY, the parser knows
// it only as a comment.
var atOnce = regexp.MustCompile(`(?i)\bWITH\s+CONSISTENT\s+SNAPSHOT\b`)

// rewrite changes what the parser does not know into something it does. It
// returns the text as it is if there is nothing to change.
func rewrite(query string, mode pmysql.SQLMode) (string, []cut, error) {
	toks := tokensOf(query, mode).list
	at := func(i int, words ...string) bool {
		for j, w := range words {
			if i+j >= len(toks) || !toks[i+j].is(w) && toks[i+j].text != w {
				return false
			}
		}
		return true
	}
	end := func(i int) int { // of the text before token i
		if i < len(toks) {
			return toks[i].at
		}
		return len(query)
	}
	closing := func(i int) int { // of the parenthesis at i
		for depth := 0; i < len(toks); i++ {
			if at(i, "(") {
				depth++
			} else if at(i, ")") {
				if depth--; depth == 0 {
					break
				}
			}
		}
		return i
	}
	t := tokens{toks, query}
	cuts := append(mariaCuts(t), partitionCuts(t)...)
	if mode&pmysql.ModeOracle != 0 {
		cuts = append(cuts, t.oracleCuts()...)
	} else {
		cuts = append(cuts, t.columnTypes(false)...)
	}
	switch {
	case at(0, "START", "TRANSACTION"):
		only, write, snapshot := false, false, ""
		for i := 2; ; i++ {
			switch {
			case at(i, "READ", "ONLY"):
				only, i = true, i+2
			case at(i, "READ", "WRITE"):
				write, i = true, i+2
			case at(i, "WITH", "CONSISTENT", "SNAPSHOT"):
				i, snapshot = i+3, " /* WITH CONSISTENT SNAPSHOT */"
			default:
				return query, nil, nil
			}
			if i == len(toks) || at(i, ";") {
				break
			}
			if !at(i, ",") || only && write {
				return query, nil, nil
			}
		}
		if only && write {
			return query, nil, nil
		}
		if only {
			return "START TRANSACTION" + snapshot + " READ ONLY", nil, nil
		}
		return "START TRANSACTION" + snapshot, nil, nil
	case at(0, "BEGIN", "WORK"), at(0, "COMMIT", "WORK"), at(0, "ROLLBACK", "WORK"):
		cuts = append(cuts, cut{toks[1].at, end(2), ""})
	case at(0, "SHOW", "STORAGE", "ENGINES"):
		cuts = append(cuts, cut{toks[1].at, toks[2].at, ""})
	case at(0, "SHOW", "LOCAL"):
		cuts = append(cuts, cut{toks[1].at, end(2), "SESSION "})
	case at(0, "CREATE"), at(0, "ALTER"):
		for i := 2; at(0, "CREATE") && (at(1, "TABLE") || at(1, "TEMPORARY")) && i < len(toks); i++ {
			if at(i, "(") { // CREATE TABLE t (SELECT ...) UNION ... needs AS
				for j := i; j < len(toks) && at(j, "("); j++ {
					if at(j+1, "SELECT") {
						cuts = append(cuts, cut{toks[i].at, toks[i].at, " AS "})
					}
				}
				break
			}
		}
		for i := range toks {
			if !at(i, "ENGINE_ATTRIBUTE") && !at(i, "SECONDARY_ENGINE_ATTRIBUTE") {
				continue
			}
			j := i + 1
			if at(j, "=") {
				j++
			}
			if j >= len(toks) || toks[j].kind != 's' {
				continue
			}
			if at(i, "ENGINE_ATTRIBUTE") && len(toks[j].text) > 2 {
				return query, nil, mysql.NewError(3981, "Storage engine 'InnoDB' does not support ENGINE_ATTRIBUTE.")
			}
			from, to := toks[i].at, end(j+1)
			if i > 0 && at(i-1, ",") { // an item of ALTER TABLE
				from = toks[i-1].at
			}
			cuts = append(cuts, cut{from, to, " "})
		}
	}
	for i := range toks {
		switch {
		case at(i, "AS", "DOUBLE", "PRECISION", ")"):
			cuts = append(cuts, cut{toks[i+2].at, end(i + 3), ""})
		case at(i, "SOUNDS", "LIKE") && i > 0 && i+2 < len(toks):
			cuts = append(cuts, cut{toks[i-1].at, toks[i-1].at, "SOUNDEX("}, cut{toks[i].at, toks[i+2].at, ") = SOUNDEX("}, cut{end(i + 3), end(i + 3), ") "})
		case at(i, "AS", "REAL", ")"):
			cuts = append(cuts, cut{toks[i+1].at, end(i + 2), "DOUBLE"})
		}
	}
	hide := func(from, to int, left, right string) { // an expression from the parser, with the changes inside it
		var inside []cut
		cuts = slices.DeleteFunc(cuts, func(c cut) bool {
			in := c.from >= from && c.to <= to
			if in {
				inside = append(inside, c)
			}
			return in
		})
		slices.SortStableFunc(inside, func(a, b cut) int { return a.from - b.from })
		text, done := left, from
		for _, c := range inside {
			text += query[done:c.from] + c.text
			done = c.to
		}
		text += query[done:to] + right
		cuts = append(cuts, cut{from, to, " '" + expressionMark + hex.EncodeToString([]byte(text)) + "'"})
	}
	if at(0, "CREATE") || at(0, "ALTER") {
		for i := 1; i < len(toks); i++ { // the parser knows only some expressions here
			if at(i, "DEFAULT") && at(i+2, "(") && (isGeoFunction(strings.ToLower(toks[i+1].text)) || at(i+1, "SRID")) { // in MariaDB
				if last := closing(i + 2); last < len(toks) {
					hide(toks[i+1].at, toks[last].at+1, "(", ")")
					i = last
				}
				continue
			}
			if !at(i, "DEFAULT", "(") || toks[i-1].kind == 'c' && toks[i-1].text != ")" || slices.Contains(afterOperator, strings.ToUpper(toks[i-1].text)) {
				continue // or the function
			}
			if j := closing(i + 1); j < len(toks) {
				hide(toks[i+1].at, toks[j].at+1, "", "")
				i = j
			}
		}
		for i := range toks {
			if !at(i, "INVISIBLE") && !at(i, "VISIBLE") || !ofColumn(toks, i) {
				continue
			}
			mark := visibilityMark + strings.ToUpper(toks[i].text)
			if at(i-1, "SET") {
				cuts = append(cuts, cut{toks[i].at, toks[i].at + len(toks[i].text), "DEFAULT '" + mark + "'"})
			} else {
				cuts = append(cuts, cut{toks[i].at, toks[i].at + len(toks[i].text), "SECONDARY_ENGINE_ATTRIBUTE '" + mark + "'"})
			}
		}
	}
	for i := 0; i+1 < len(toks); i++ { // LIKE '...' ESCAPE 0x21 or CHAR(33)
		if !at(i, "ESCAPE") {
			continue
		}
		code, last := "", i+1
		if hexadecimal.MatchString(toks[i+1].text) {
			code = toks[i+1].text[2:]
		} else if at(i+1, "x") && i+2 < len(toks) && toks[i+2].kind == 's' {
			code, last = strings.Trim(toks[i+2].text, `'"`), i+2
		}
		if b, err := hex.DecodeString(code); err == nil && len(b) == 1 && b[0] < 0x80 {
			cuts = append(cuts, cut{toks[i+1].at, toks[last].at + len(toks[last].text), quoted(string(b))})
		}
	}
	for i := 1; i < len(toks); i++ { // (SELECT ...) AS t (a, b)
		if !at(i, "(") || !slices.ContainsFunc([]string{"FROM", "JOIN", "STRAIGHT_JOIN", "LATERAL", ",", "("}, func(w string) bool { return at(i-1, w) }) ||
			!slices.ContainsFunc([]string{"SELECT", "VALUES", "WITH", "TABLE", "("}, func(w string) bool { return at(i+1, w) }) {
			continue
		}
		j, depth := i+1, 1
		for ; j < len(toks) && depth > 0; j++ {
			if at(j, "(") {
				depth++
			} else if at(j, ")") {
				depth--
			}
		}
		k := j
		if at(k, "AS") {
			k++
		}
		if depth > 0 || k+1 >= len(toks) || toks[k].kind != 'w' && toks[k].kind != 'q' || !at(k+1, "(") {
			continue
		}
		last := k + 2
		for last < len(toks) && (toks[last].kind == 'w' || toks[last].kind == 'q') && at(last+1, ",") {
			last += 2
		}
		if !at(last+1, ")") {
			continue
		}
		cuts = append(cuts, cut{toks[i+1].at, toks[i+1].at, "WITH `columns named` " + query[toks[k+1].at:toks[last+1].at+1] + " AS ("},
			cut{toks[j-1].at, toks[j-1].at, ") SELECT * FROM `columns named`"}, cut{toks[k+1].at, toks[last+1].at + 1, ""})
	}
	if at(0, "LOAD", "DATA") {
		more, err := loadCuts(tokens{toks, query})
		if err != nil {
			return query, nil, err
		}
		cuts = append(cuts, more...)
	}
	if at(0, "CREATE") || at(0, "ALTER") {
		more, err := vectorKeys(tokens{toks, query})
		if err != nil {
			return query, nil, err
		}
		cuts = append(cuts, more...)
	}
	for i := range toks { // FULLTEXT KEY (a(10)), whose length means nothing
		if !at(i, "FULLTEXT") {
			continue
		}
		for i < len(toks) && !at(i, "(") {
			i++
		}
		for i += 2; i+2 < len(toks) && !at(i, ")"); i++ {
			if at(i, "(") && at(i+2, ")") {
				cuts = append(cuts, cut{toks[i].at, toks[i+2].at + 1, ""})
				i += 2
			}
		}
	}
	for i := range toks { // MATCH (columns) AGAINST (text), which the parser only takes alone
		if !at(i, "MATCH") || at(i+1, ".") || i > 0 && at(i-1, ".") {
			continue
		}
		columns := i + 1
		if at(columns, "(") {
			columns++
		}
		j := columns
		for j < len(toks) && (toks[j].kind == 'w' && !at(j, "AGAINST") || toks[j].kind == 'q' || at(j, ".") || at(j, ",")) {
			j++
		}
		against := j
		if columns == i+2 {
			if !at(j, ")") {
				continue
			}
			against++
		}
		if j == columns || !at(against, "AGAINST", "(") {
			continue
		}
		depth, k := 1, against+2
		for ; k < len(toks) && depth > 0; k++ {
			switch {
			case at(k, "("):
				depth++
			case at(k, ")"):
				depth--
			}
		}
		if depth > 0 {
			continue
		}
		cuts = append(cuts, cut{toks[i].at, toks[i].at, "("})
		if columns == i+1 { // the brackets around the columns can be left out
			cuts = append(cuts, cut{toks[columns].at, toks[columns].at, "("}, cut{toks[against].at, toks[against].at, ") "})
		}
		cuts = append(cuts, cut{toks[k-1].at + 1, toks[k-1].at + 1, ")"})
	}
	for i := 1; i < len(toks); i++ { // JSON_TABLE(document, 'path' COLUMNS (...)) AS t
		if !at(i, "JSON_TABLE", "(") || at(i-1, ".") {
			continue
		}
		comma, j, depth := 0, i+2, 1
		for ; j < len(toks) && depth > 0; j++ {
			switch {
			case at(j, "("):
				depth++
			case at(j, ")"):
				depth--
			case at(j, ",") && depth == 1:
				k := j + 1
				if at(k, "_utf8mb4") {
					k++
				}
				if k < len(toks) && toks[k].kind == 's' && at(k+1, "COLUMNS", "(") {
					comma = j
				}
			}
		}
		if depth > 0 || comma == 0 {
			continue
		}
		if j == len(toks) || !at(j, "AS") && toks[j].kind != 'q' && (toks[j].kind != 'w' || slices.Contains(afterTable, strings.ToUpper(toks[j].text))) {
			return query, nil, mysql.NewError(erTableFunctionAlias, "Every table function must have an alias")
		}
		name := j
		if at(j, "AS") {
			name++
		}
		if at(name+1, "(") {
			return query, nil, syntaxError(query[toks[name+1].at:])
		}
		spec := query[toks[comma+1].at:toks[j-1].at]
		cuts = append(cuts, cut{toks[i].at, toks[i+1].at, "LATERAL (SELECT " + jsonTableName},
			cut{toks[comma].at, toks[j-1].at + 1, ", '" + hex.EncodeToString([]byte(spec)) + "'))"})
	}
	slices.SortStableFunc(cuts, func(a, b cut) int { return a.from - b.from })
	done := 0
	cuts = slices.DeleteFunc(cuts, func(c cut) bool { // those within a part that is replaced
		inside := c.from < done
		done = max(done, c.to)
		return inside
	})
	return applied(query, cuts), cuts, nil
}

func tokensOf(text string, mode pmysql.SQLMode) tokens {
	t := tokens{text: text}
	l := &lexer{text: text, mode: mode, own: true}
	for x := l.next(); x.kind != 0; x = l.next() {
		t.list = append(t.list, x)
	}
	return t
}

// applied returns the text with the changes, which are in order.
func applied(text string, cuts []cut) string {
	for _, c := range slices.Backward(cuts) {
		text = text[:c.from] + c.text + text[c.to:]
	}
	return text
}

// visibilityMark begins the text that stands for INVISIBLE or VISIBLE of a
// column, which the parser does not know.
const visibilityMark = "\x01"

// afterTable has words that can follow a table without an alias.
var afterTable = []string{"WHERE", "JOIN", "INNER", "LEFT", "RIGHT", "CROSS", "NATURAL", "STRAIGHT_JOIN", "ON", "USING", "GROUP", "HAVING", "ORDER", "LIMIT", "UNION", "EXCEPT", "INTERSECT", "WINDOW", "FOR", "INTO", "SET"}

// afterOperator has the words after which DEFAULT(column) can follow.
var afterOperator = []string{"AND", "OR", "XOR", "NOT", "WHEN", "THEN", "ELSE", "CASE", "BETWEEN", "LIKE", "DIV", "MOD"}

// expressionMark begins a text that stands for DEFAULT (expression), which it
// holds in hexadecimal digits.
const expressionMark = "\x02"

// ofColumn reports whether VISIBLE or INVISIBLE at token i is about a column,
// not an index.
func ofColumn(toks []token, i int) bool {
	depth := 0
	first := i
	for first > 0 {
		t := toks[first-1]
		if t.kind == 'c' && t.text == ")" {
			depth++
		} else if t.kind == 'c' && (t.text == "(" || t.text == ",") && depth == 0 {
			break
		} else if t.kind == 'c' && t.text == "(" {
			depth--
		}
		first--
	}
	item := toks[first:i]
	if first == 0 { // ALTER TABLE t ...
		at := slices.IndexFunc(item[1:], func(t token) bool { return t.isOne("ADD", "MODIFY", "CHANGE", "ALTER") })
		if at < 0 || !toks[1].is("TABLE") {
			return false
		}
		item = item[at+1:]
	}
	if len(item) > 0 && item[0].isOne("ADD", "ALTER") {
		item = item[1:]
	}
	return len(item) > 0 && !item[0].isOne("INDEX", "KEY", "UNIQUE", "PRIMARY", "FULLTEXT", "SPATIAL", "CONSTRAINT", "FOREIGN", "CHECK")
}

// oldNames gives the fields of a changed query the text that they had, which
// names the columns of the result.
type oldNames struct {
	query string
	cuts  []cut
}

func (o oldNames) Enter(n ast.Node) (ast.Node, bool) {
	f, isField := n.(*ast.SelectField)
	if !isField || f.Expr == nil {
		return n, false
	}
	text := f.OriginalText()
	from, to, moved, touched := f.Offset, f.Offset+len(text), 0, false
	at := func(i int, c cut) bool { return i >= c.from+moved+len(c.text) }
	start, end := from, to
	for _, c := range o.cuts {
		if from < c.from+moved+len(c.text) && to > c.from+moved {
			touched = true
		}
		longer := len(c.text) - (c.to - c.from)
		if at(from, c) {
			start -= longer
		}
		if at(to, c) {
			end -= longer
		}
		moved += longer
	}
	if touched && start >= 0 && start < end && end <= len(o.query) {
		f.SetText(nil, o.query[start:end])
	}
	return n, false
}

func (oldNames) Leave(n ast.Node) (ast.Node, bool) { return n, true }
