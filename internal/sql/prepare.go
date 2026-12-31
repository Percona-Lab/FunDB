package sql

import (
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// compute evaluates expressions, which may have subqueries.
func (s *Session) compute(list []ast.ExprNode, fn func([]store.Value)) error {
	x := &ast.SelectStmt{SelectStmtOpts: &ast.SelectStmtOpts{}, Fields: &ast.FieldList{}}
	for _, e := range list {
		x.Fields.Fields = append(x.Fields.Fields, &ast.SelectField{Expr: e})
	}
	st := &statement{node: x, schema: s.schema, names: s.names}
	_, st.tables = inspect(x)
	return s.computeWith(st, nil, fn)
}

// withoutSelectLimit turns sql_select_limit off until the function it returns is
// called.
func (s *Session) withoutSelectLimit() func() {
	limit, limited := s.settings["sql_select_limit"]
	delete(s.settings, "sql_select_limit")
	return func() {
		if limited {
			s.settings["sql_select_limit"] = limit
		}
	}
}

// computeWith does the same for a SELECT without tables.
func (s *Session) computeWith(st *statement, args []store.Value, fn func([]store.Value)) error {
	st.into = func(rows [][]store.Value) error {
		if len(rows) > 0 {
			fn(rows[0])
		}
		return nil
	}
	defer s.withoutSelectLimit()()
	found := s.foundRows
	_, err := s.dml(st, args, false)
	s.foundRows = found
	return err
}

func (s *Session) prepare(x *ast.PrepareStmt) error {
	name := strings.ToLower(x.Name)
	delete(s.named, name)
	text := x.SQLText
	if x.SQLVar != nil {
		v := s.userVar(x.SQLVar.Name)
		if text = v.String(); v.IsNull() {
			text = "NULL"
		}
	}
	st, err := s.parseWithin(nil, text)
	if err != nil {
		return err
	}
	switch st.node.(type) {
	case *ast.LoadDataStmt:
		if !s.maria() {
			return mysql.NewDefaultError(mysql.ER_UNSUPPORTED_PS)
		}
	case *ast.PrepareStmt, *ast.ExecuteStmt, *ast.DeallocateStmt, *custom:
		return mysql.NewDefaultError(mysql.ER_UNSUPPORTED_PS)
	}
	if isDML(st.node) {
		if _, err := s.describe(st); err != nil {
			return err
		}
	}
	s.named[name] = st
	return nil
}

func unknownStatement(name, what string) error {
	return mysql.NewDefaultError(mysql.ER_UNKNOWN_STMT_HANDLER, len(name), name, what)
}

func (s *Session) executeNamed(x *ast.ExecuteStmt, binary bool) (*mysql.Result, error) {
	st := s.named[strings.ToLower(x.Name)]
	if st == nil {
		return nil, unknownStatement(x.Name, "EXECUTE")
	}
	if len(x.UsingVars) != st.params {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "EXECUTE")
	}
	args := make([]store.Value, len(x.UsingVars))
	for i, u := range x.UsingVars {
		args[i] = s.userVar(u.(*ast.VariableExpr).Name)
	}
	return s.run(st, args, binary)
}

// splitInto takes "INTO @a, @b" or, inside a stored program, the names of
// variables out of a SELECT, as the parser does not know that clause.
func splitInto(query string, mode pmysql.SQLMode) (rest string, targets []string, found bool) {
	l := &lexer{text: query, mode: mode}
	depth := 0
	first := l.next()
	for first.text == "(" {
		first = l.next()
	}
	changes := first.isOne("INSERT", "REPLACE", "UPDATE", "DELETE") // these have INTO only after RETURNING
	if !changes && !first.isOne("SELECT", "WITH", "TABLE", "VALUES") {
		return query, nil, false
	}
	for t := l.next(); t.kind != 0; t = l.next() {
		switch {
		case t.is("RETURNING") && depth <= 0:
			changes = false
		case changes:
		case t.text == "(":
			depth++
		case t.text == ")":
			depth--
		case t.is("INTO") && depth <= 0:
			start := t.at
			for {
				v := l.next()
				if v.kind != 'v' && v.kind != 'w' && v.kind != 'q' || v.is("OUTFILE") || v.is("DUMPFILE") {
					return query, nil, false
				}
				name := v.text
				if v.kind == 'q' {
					name = v.name()
				}
				end := l.at
				next := l.next()
				if next.text == "." && v.kind != 'v' { // a field of a row
					field := l.next()
					if field.kind != 'w' && field.kind != 'q' {
						return query, nil, false
					}
					name += inPackage + field.name()
					end = l.at
					next = l.next()
				}
				targets = append(targets, name)
				if next.text != "," {
					return query[:start] + " " + query[end:], targets, true
				}
			}
		}
	}
	return query, nil, false
}

// token is a word ('w'), a quoted name ('q'), a text ('s'), a variable ('v') or
// a single other character ('c'). Kind 0 is the end.
type token struct {
	kind byte
	text string
	at   int
}

func (t token) is(word string) bool { return t.kind == 'w' && strings.EqualFold(t.text, word) }

// lexer splits a statement roughly, enough to find clauses in it.
type lexer struct {
	text string
	at   int
	mode pmysql.SQLMode // for quotes
	own  bool           // see what is in comments for FunDB
}

func isWord(c byte) bool {
	return c >= '0' && c <= '9' || c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c == '_' || c == '$' || c >= 0x80
}

func (l *lexer) quoted(q byte) {
	for l.at++; l.at < len(l.text); l.at++ {
		switch c := l.text[l.at]; {
		case c == '\\' && q != '`' && !l.mode.HasNoBackslashEscapesMode() && !(q == '"' && l.mode.HasANSIQuotesMode()):
			l.at++
		case c == q:
			if l.at+1 < len(l.text) && l.text[l.at+1] == q {
				l.at++
				continue
			}
			l.at++
			return
		}
	}
	l.at = min(l.at, len(l.text))
}

func (l *lexer) next() token {
	s := l.text
	for l.at < len(s) {
		c := s[l.at]
		rest := s[l.at:]
		start := l.at
		switch {
		case c == ' ' || c == '\t' || c == '\n' || c == '\r':
			l.at++
		case c == '#' || strings.HasPrefix(rest, "--") && (len(rest) == 2 || rest[2] <= ' '):
			if i := strings.IndexByte(rest, '\n'); i >= 0 {
				l.at += i + 1
			} else {
				l.at = len(s)
			}
		case strings.HasPrefix(rest, "/*!"):
			for l.at += 3; l.at < len(s) && s[l.at] >= '0' && s[l.at] <= '9'; l.at++ {
			}
		case l.own && strings.HasPrefix(rest, ownComment):
			l.at += len(ownComment)
		case strings.HasPrefix(rest, "*/"):
			l.at += 2
		case strings.HasPrefix(rest, "/*"):
			if i := strings.Index(rest, "*/"); i >= 0 {
				l.at += i + 2
			} else {
				l.at = len(s)
			}
		case c == '`', c == '"' && l.mode.HasANSIQuotesMode():
			l.quoted(c)
			return token{'q', s[start:l.at], start}
		case c == '\'' || c == '"':
			l.quoted(c)
			return token{'s', s[start:l.at], start}
		case c == '@':
			for l.at++; l.at < len(s) && (isWord(s[l.at]) || s[l.at] == '.' || s[l.at] == '@'); l.at++ {
			}
			if l.at < len(s) && l.at == start+1 && (s[l.at] == '`' || s[l.at] == '\'' || s[l.at] == '"') {
				l.quoted(s[l.at])
			}
			return token{'v', s[start:l.at], start}
		case isWord(c):
			for l.at < len(s) && isWord(s[l.at]) {
				l.at++
			}
			return token{'w', s[start:l.at], start}
		default:
			l.at++
			return token{'c', s[start:l.at], start}
		}
	}
	return token{at: len(s)}
}

// storeInto returns what puts the only row of a SELECT ... INTO in variables.
func (s *Session) storeInto(targets []string) (func([][]store.Value) error, error) {
	if len(targets) == 1 {
		if r := s.names.record(targets[0]); r != nil {
			targets = make([]string, len(r.slots))
			return s.storeIn(targets, r.slots), nil
		}
	}
	slots := make([]int, len(targets))
	for i, name := range targets {
		if slots[i] = -1; name[0] == '@' {
			continue
		}
		if row, field, isField := strings.Cut(name, inPackage); isField {
			slot, known, err := s.names.field(row, field)
			if err != nil {
				return nil, err
			}
			if !known {
				return nil, mysql.NewError(1327, "Undeclared variable: "+row)
			}
			slots[i] = slot
			continue
		}
		slot, found := s.names.slot(name)
		if s.names.record(name) != nil {
			return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1)
		}
		if !found {
			return nil, mysql.NewError(1327, "Undeclared variable: "+name)
		}
		slots[i] = slot
	}
	return s.storeIn(targets, slots), nil
}

func (s *Session) storeIn(targets []string, slots []int) func([][]store.Value) error {
	return func(rows [][]store.Value) error {
		switch {
		case len(rows) > 1:
			return mysql.NewDefaultError(mysql.ER_TOO_MANY_ROWS)
		case len(rows) == 0:
			s.note("Warning", mysql.ER_SP_FETCH_NO_DATA, noData)
			return nil
		case len(rows[0]) != len(targets):
			return mysql.NewDefaultError(mysql.ER_WRONG_NUMBER_OF_COLUMNS_IN_SELECT)
		}
		for i, name := range targets {
			if slots[i] < 0 {
				s.setUserVar(userName(name), rows[0][i])
			} else if err := (&spRun{s, s.frame}).assign(slots[i], rows[0][i]); err != nil {
				return err
			}
		}
		return nil
	}
}
