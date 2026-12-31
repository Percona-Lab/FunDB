package sql

import (
	"cmp"
	"errors"
	"regexp"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/js"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// jsPrivilege is what Percona Server requires for creating routines in JavaScript, besides
// CREATE ROUTINE.
const jsPrivilege = "CREATE_JS_ROUTINE"

// dollars returns the length of the tag such as $$ or $js$ that s begins with, 0 if there is
// none.
func dollars(s string) int {
	if s == "" || s[0] != '$' {
		return 0
	}
	for i := 1; i < len(s); i++ {
		if s[i] == '$' {
			return i + 1
		}
		if !isWord(s[i]) {
			break
		}
	}
	return 0
}

// dollarQuoted fails if a string between dollar signs begins in query, which can be only
// after AS in statements that are parsed elsewhere. Clients try SELECT $$ to find out whether
// the server knows such strings.
func (s *Session) dollarQuoted(query string) error {
	if s.compat != store.MySQL97 || !strings.Contains(query, "$") {
		return nil
	}
	before := ""
	for l := (&lexer{text: query, mode: s.modes.parser}); ; {
		t := l.plain()
		if t.kind == 0 {
			return nil
		}
		if t.kind == 'w' && before != "." && dollars(t.text) > 0 {
			return syntaxError(query[t.at:])
		}
		before = t.text
	}
}

// undollared returns what a string between such tags says.
func undollared(text string) (string, bool) {
	if n := dollars(text); n > 0 && len(text) >= 2*n && text[len(text)-n:] == text[:n] {
		return text[n : len(text)-n], true
	}
	return "", false
}

// dollared puts tags around a body.
func dollared(language, body string) string {
	tag := "$$"
	for i := 0; strings.Contains(body+"$", tag) && (i > 0 || strings.Contains(body, tag) || strings.HasSuffix(body, "$")); i++ {
		if tag = "$" + language + "$"; i > 0 {
			tag = "$" + language + itoa(i) + "$"
		}
	}
	return tag + body + tag
}

// language reads the name of a language, and returns "" for SQL.
func (p *spParser) language() string {
	t := p.next()
	if t.kind != 'w' && t.kind != 'q' {
		p.i--
		p.syntax()
	}
	if name := strings.ToUpper(t.name()); name != "SQL" {
		return name
	}
	return ""
}

// supported fails unless there is an engine for the language.
func supported(language string) error {
	if language == "" || language == perconaScript || language == mysqlScript {
		return nil
	}
	return mysql.NewError(erLanguage, "Language component: Unsupported language '"+strings.ToLower(language)+"'")
}

// using reads the libraries after USING.
func (p *spParser) using(empty bool) (list []store.LibraryUse) {
	p.expect("(")
	if list = []store.LibraryUse{}; empty && p.accept(")") {
		return list
	}
	for ; ; p.expect(",") {
		schema, name := p.qualified()
		l := store.LibraryUse{Schema: schema, Name: name}
		if p.accept("AS") || p.peek().kind != 'c' {
			l.Alias = p.shortName()
		}
		if list = append(list, l); p.accept(")") {
			return list
		}
	}
}

func usingText(list []store.LibraryUse) string {
	var names []string
	for _, l := range list {
		n := quoteName(l.Schema) + "." + quoteName(l.Name)
		if l.Alias != "" {
			n += " AS " + quoteName(l.Alias)
		}
		names = append(names, n)
	}
	return "USING (" + strings.Join(names, ", ") + ")"
}

// scriptBody reads AS and the text of a routine or library.
func (p *spParser) scriptBody() string {
	p.expect("AS")
	body := p.quoted()
	p.end()
	return body
}

// createScript goes on with createRoutine for one that is not in SQL.
func (p *spParser) createScript(def store.Routine, quiet bool) *custom {
	if err := supported(def.Language); err != nil {
		p.fail(err)
	}
	def.Body = p.scriptBody()
	params := p.prog.params
	c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		a, err := s.rights()
		if err == nil {
			err = cmp.Or(a.needSchema(store.CreateRoutine, def.Schema), s.mayDefine(def.Definer))
		}
		if err == nil {
			err = s.mayScript(a, &def)
		}
		if err == nil {
			err = s.checkRoutine(&def, params)
		}
		if err != nil {
			return nil, err
		}
		def.Mode = s.modeText()
		def.Created = s.now().UTC().Truncate(time.Second)
		def.Altered = def.Created
		r, err := s.putRoutine(def, quiet)
		if _, taken := scriptFunctions[strings.ToLower(def.Name)]; taken && err == nil && def.Kind == store.Function {
			s.note("Note", 4084, "This function '"+def.Name+"' has the same name as a loadable function (UDF). To invoke the stored function, it is necessary to qualify it with the schema name.")
		}
		return r, err
	})
	c.kind, c.create, c.ddl = def.Kind, true, true
	return c
}

// mayScript checks what is needed for creating or changing a routine that is not in SQL.
func (s *Session) mayScript(a *rights, r *store.Routine) error {
	if err := supported(r.Language); err != nil {
		return err
	}
	if !a.all && !a.dynamic(jsPrivilege) && a.global()&store.Super == 0 {
		return mysql.NewDefaultError(mysql.ER_SPECIFIC_ACCESS_DENIED_ERROR, "SUPER or "+jsPrivilege)
	}
	return s.mayUse(a, r.Libraries)
}

func (s *Session) mayUse(a *rights, list []store.LibraryUse) error {
	c, err := s.catalog()
	if err != nil {
		return err
	}
	for _, l := range list {
		if err := a.needRoutine(store.Execute, l.Schema, store.Library, l.Name); err != nil {
			return err
		}
		if c.Routine(l.Schema, store.Library, l.Name) == nil {
			return mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, store.Library, l.Name)
		}
	}
	return nil
}

// libraryStatement parses the statements about libraries. verb is their first word.
func (p *spParser) libraryStatement(verb string) *custom {
	statement := func(ddl bool, run func(s *Session, binary bool) (*mysql.Result, error)) *custom {
		c := customStatement(run)
		c.kind, c.ddl = store.Library, ddl
		return c
	}
	if verb == "CREATE" {
		quiet := p.accept("IF", "NOT", "EXISTS")
		schema, name := p.qualified()
		p.longName(name)
		def := store.Routine{Schema: schema, Kind: store.Library, Name: name, Definer: p.s.acting.name.String(), Collation: p.s.collation}
		comment := false
		for def.Language == "" || !comment {
			if !comment && p.accept("COMMENT") {
				def.Comment, comment = p.quoted(), true
			} else if def.Language == "" && p.accept("LANGUAGE") {
				if def.Language = p.language(); def.Language == "" {
					p.i--
					p.syntax()
				}
			} else {
				break
			}
		}
		if def.Language == "" {
			p.syntax()
		}
		def.Body = p.scriptBody()
		return statement(true, func(s *Session, _ bool) (*mysql.Result, error) {
			a, err := s.rights()
			if err == nil {
				err = a.needSchema(store.CreateRoutine, schema)
			}
			if err != nil {
				return nil, err
			}
			if strings.EqualFold(def.Language, "WASM") {
				return nil, unsupported("libraries in WebAssembly")
			}
			if err := supported(def.Language); err != nil {
				return nil, err
			}
			if err := s.checkScript(def.Language, func(i *js.Instance) error { return i.Check(modulePath(schema, name), def.Body, true) }); err != nil {
				return nil, err
			}
			def.Mode = s.modeText()
			def.Created = s.now().UTC().Truncate(time.Microsecond)
			def.Altered = def.Created
			return s.putRoutine(def, quiet)
		})
	}
	quiet := verb == "DROP" && p.accept("IF", "EXISTS")
	schema, name := p.qualified()
	switch verb {
	case "DROP":
		p.end()
		return statement(true, func(s *Session, _ bool) (*mysql.Result, error) {
			return s.dropProgram(store.Library, schema, name, quiet)
		})
	case "SHOW":
		p.end()
		return statement(false, func(s *Session, binary bool) (*mysql.Result, error) {
			return s.showProgram(store.Library, schema, name, binary)
		})
	}
	p.expect("COMMENT")
	comment := p.quoted()
	p.end()
	return statement(true, func(s *Session, _ bool) (*mysql.Result, error) {
		c, err := s.catalog()
		if err != nil {
			return nil, err
		}
		if err := s.accessIn(c).needRoutine(store.AlterRoutine, schema, store.Library, name); err != nil {
			return nil, err
		}
		old := c.Routine(schema, store.Library, name)
		if old == nil {
			return nil, mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, store.Library, schema+"."+name)
		}
		if err := s.mayAlter(old); err != nil {
			return nil, err
		}
		def := *old
		def.Comment, def.Altered = comment, s.now().UTC().Truncate(time.Microsecond)
		return ok(0, 0), toMySQL(s.db.PutRoutine(def, true, false, s.acting.name))
	})
}

// mayAlter keeps the routines and libraries of accounts with SYSTEM_USER from those without.
func (s *Session) mayAlter(r *store.Routine) error {
	a, err := s.rights()
	if err != nil {
		return err
	}
	c, err := s.current()
	if err != nil {
		return err
	}
	if other := definerAccount(c, store.ParseAccountName(r.Definer)); other != nil && other.Name != a.name {
		if _, system := other.Dynamic["SYSTEM_USER"]; system {
			return a.needGlobal("SYSTEM_USER", 0, "SYSTEM_USER")
		}
	}
	return nil
}

// showLibraries parses SHOW LIBRARY STATUS.
func (p *spParser) showLibraries() *custom {
	p.expect("STATUS")
	filter := strings.TrimSpace(p.until())
	return customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
		// The filter is parsed as that of a statement with the same columns in front.
		n, err := s.parser.ParseOneStmt("SHOW FUNCTION STATUS " + filter)
		if err != nil {
			return nil, parseError(filter, err)
		}
		x, isShow := n.(*ast.ShowStmt)
		c, err := s.catalog()
		if err != nil || !isShow {
			return nil, cmp.Or(err, syntaxError(filter))
		}
		return s.list(libraryStatus(s.accessIn(c).visible(c)), x, nil, binary)
	})
}

// putRoutine stores a new routine or library.
func (s *Session) putRoutine(def store.Routine, quiet bool) (*mysql.Result, error) {
	err := s.db.PutRoutine(def, false, s.replacing, s.acting.name)
	switch {
	case errors.Is(err, store.ErrRoutineExists):
		exists := mysql.NewDefaultError(mysql.ER_SP_ALREADY_EXISTS, def.Kind, def.Name)
		if !quiet {
			return nil, exists
		}
		s.note("Note", exists.Code, exists.Message)
	case err != nil:
		return nil, ddlError(err, def.Schema, def.Name)
	}
	return ok(0, 0), nil
}

func libraryText(r *store.Routine) string {
	text := "CREATE LIBRARY " + quoteName(r.Name) + "\n"
	if r.Comment != "" {
		text += "    COMMENT " + quoteText(r.Comment) + "\n"
	}
	return text + "    LANGUAGE " + r.Language + "\nAS " + dollared(r.Language, r.Body)
}

func languageOf(r *store.Routine) string { return cmp.Or(r.Language, "SQL") }

const libraryColumns = "LIBRARY_CATALOG LIBRARY_SCHEMA LIBRARY_NAME LIBRARY_DEFINITION LANGUAGE CREATED LAST_ALTERED SQL_MODE LIBRARY_COMMENT CREATOR"

func libraryRows(c *store.Catalog, catalog string) (rows []store.Row) {
	for _, r := range routinesOf(c, store.Library) {
		rows = append(rows, listed(catalog, r.Schema, r.Name, routineBody(r), r.Language, timeOf(r.Created), timeOf(r.Altered), r.Mode, r.Comment, r.Definer))
	}
	return rows
}

const routineLibraryColumns = "ROUTINE_CATALOG ROUTINE_SCHEMA ROUTINE_NAME ROUTINE_TYPE LIBRARY_CATALOG LIBRARY_SCHEMA LIBRARY_NAME LIBRARY_VERSION"

func routineLibraryRows(c *store.Catalog, catalog string) (rows []store.Row) {
	for _, r := range routinesOf(c, "") {
		for _, l := range r.Libraries {
			rows = append(rows, listed(catalog, r.Schema, r.Name, r.Kind, catalog, l.Schema, l.Name, nil))
		}
	}
	return rows
}

func libraryStatus(c *store.Catalog) *listing {
	var rows []store.Row
	for _, r := range routinesOf(c, store.Library) {
		rows = append(rows, listed(r.Schema, r.Name, r.Language, r.Definer, timeOf(r.Altered), timeOf(r.Created), r.Comment))
	}
	return fixed("Db Name Language Creator Modified Created Comment", rows)
}

// scriptInLog is how the binary log has a routine in JavaScript or a library. A server
// without the language would stop at it, so unless fundb_binlog_javascript is set it is in
// a comment that only FunDB reads, after a statement that does nothing.
func (s *Session) scriptInLog(text string, r *store.Routine) string {
	if v := s.global.value(logScripts); v.Int() != 0 {
		return text
	}
	return hidden(strings.TrimSuffix(text, dollared(r.Language, r.Body)) + quoteText(r.Body))
}

func hidden(text string) string {
	return scriptComment + commentEnd.ReplaceAllString(text, `*\$1/`) + " */"
}

// commentEnd finds what would end a comment, and what already has backslashes there. The
// log has it with one more.
var (
	commentEnd = regexp.MustCompile(`\*(\\*)/`)
	escapedEnd = regexp.MustCompile(`\*\\(\\*)/`)
)

const scriptComment = "DO 0 " + ownComment + " "

// fromComment returns the statement that scriptInLog has hidden, or text.
func fromComment(text string) string {
	if t := strings.TrimSpace(text); strings.HasPrefix(t, scriptComment) && strings.HasSuffix(t, "*/") {
		return strings.TrimSpace(escapedEnd.ReplaceAllString(t[len(scriptComment):len(t)-2], "*$1/"))
	}
	return text
}
