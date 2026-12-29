package sql

import (
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
)

// ownErrors are errors that the parser finds but which MySQL reports with their
// own code, not as an error in the syntax.
var ownErrors = []uint16{mysql.ER_TOO_BIG_PRECISION, 1367, mysql.ER_WRONG_ARGUMENTS, mysql.ER_WRONG_USAGE, mysql.ER_TOO_BIG_SCALE, 1427, 1439, 1800, 1801, 1059, 1103, 1102}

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
		case slices.Contains(ownErrors, code):
			return mysql.NewError(code, message)
		}
	}
	if misplacedInto(query) {
		return mysql.NewError(3954, "Misplaced INTO clause, INTO is not allowed inside subqueries, and must be placed at end of UNION clauses.")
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

// rewrite changes what the parser does not know into something it does. It
// returns the text as it is if there is nothing to change.
func rewrite(query string) (string, error) {
	var toks []token
	l := &lexer{text: query}
	for t := l.next(); t.kind != 0; t = l.next() {
		toks = append(toks, t)
	}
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
	type cut struct {
		from, to int
		text     string
	}
	var cuts []cut
	switch {
	case at(0, "START", "TRANSACTION"):
		only, write := false, false
		for i := 2; ; i++ {
			switch {
			case at(i, "READ", "ONLY"):
				only, i = true, i+2
			case at(i, "READ", "WRITE"):
				write, i = true, i+2
			case at(i, "WITH", "CONSISTENT", "SNAPSHOT"):
				i += 3
			default:
				return query, nil
			}
			if i == len(toks) || at(i, ";") {
				break
			}
			if !at(i, ",") || only && write {
				return query, nil
			}
		}
		if only && write {
			return query, nil
		}
		if only {
			return "START TRANSACTION READ ONLY", nil
		}
		return "START TRANSACTION", nil
	case at(0, "SHOW", "LOCAL"):
		cuts = append(cuts, cut{toks[1].at, end(2), "SESSION "})
	case at(0, "CREATE"), at(0, "ALTER"):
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
				return query, mysql.NewError(3981, "Storage engine 'InnoDB' does not support ENGINE_ATTRIBUTE.")
			}
			from, to := toks[i].at, end(j+1)
			if i > 0 && at(i-1, ",") { // an item of ALTER TABLE
				from = toks[i-1].at
			}
			cuts = append(cuts, cut{from, to, " "})
		}
	}
	for _, c := range slices.Backward(cuts) {
		query = query[:c.from] + c.text + query[c.to:]
	}
	return query, nil
}
