package sql

import (
	"cmp"
	"encoding/hex"
	"math"
	"slices"
	"strings"
	"sync/atomic"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// System-versioned tables, see also store.Versioning. The parser knows nothing of them, so
// the text of a statement is changed before it: what belongs to a definition becomes an
// attribute that begins with versionMark, and the time that a query asks for the argument of
// a function after AS OF TIMESTAMP, which TiDB has for the same purpose.

const versionMark = "\x07"

// Errors of MariaDB.
const (
	erVersFieldWrong    = 4110
	erVersNoTransaction = 4111
	erVersBadRange      = 4112
	erVersAlterRefused  = 4119
	erVersNoColumns     = 4123
	erVersNot           = 4124
	erVersMissing       = 4125
	erVersPeriod        = 4126
	erVersAlready       = 4135
	erVersNoOperation   = 4137
	erVersReadOnly      = 1906
)

// systemTime is the function that stands for FOR SYSTEM_TIME.
const systemTime = "fundb_system_time"

const (
	alterHistory  = "system_versioning_alter_history"
	insertHistory = "system_versioning_insert_history"
	asOfSetting   = "system_versioning_asof"
)

func init() {
	sysVars[alterHistory] = &sysVar{value: store.StringValue("ERROR")}
	sysVars[insertHistory] = &sysVar{value: store.IntValue(0), kind: 'b'}
	sysVars[asOfSetting] = &sysVar{value: store.StringValue("DEFAULT")}
}

// versioningSetting checks what is set for one of the variables above.
func (s *Session) versioningSetting(name string, v store.Value) (store.Value, error) {
	wrong := mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, cmp.Or(v.String(), "NULL"))
	switch name {
	case alterHistory:
		switch strings.ToUpper(v.String()) {
		case "ERROR", "0":
			return store.StringValue("ERROR"), nil
		case "KEEP", "1":
			return store.StringValue("KEEP"), nil
		}
		return v, wrong
	case asOfSetting:
		if v.IsInteger() || v.K == store.Decimal || v.K == store.Float {
			return v, mysql.NewDefaultError(mysql.ER_WRONG_TYPE_FOR_VAR, name)
		}
		if v.IsNull() {
			return v, wrong
		}
		if strings.EqualFold(v.String(), "DEFAULT") {
			return store.StringValue("DEFAULT"), nil
		}
		at, valid := v, v.IsTime()
		if !valid {
			at, valid = store.ParseDatetime(cutFraction(v, 6).String(), 6)
		}
		if !valid || !at.IsRealDate() {
			return v, wrong
		}
		return store.DatetimeValue(at.Time(), 6), nil
	}
	return v, nil
}

// expressionEnd returns the token after the simple expression that begins at token i. It
// goes on as long as operators follow, since a name behind it is an alias.
func (t tokens) expressionEnd(i int) int {
	word := func(j int, words ...string) bool { return j < len(t.list) && t.list[j].isOne(words...) }
	symbol := func(j int, symbols ...string) bool {
		return j < len(t.list) && slices.Contains(symbols, t.list[j].text)
	}
	for i < len(t.list) {
		for symbol(i, "-", "+", "~", "!") || word(i, "BINARY") {
			i++
		}
		switch {
		case word(i, "INTERVAL"):
			if i = t.expressionEnd(i + 1); i < len(t.list) {
				i++ // the unit
			}
		case word(i, "CASE"):
			for depth := 0; i < len(t.list); i++ {
				if word(i, "CASE") {
					depth++
				} else if word(i, "END") {
					if depth--; depth == 0 {
						i++
						break
					}
				}
			}
		case symbol(i, "("):
			i = min(t.closing(i)+1, len(t.list))
		default:
			i++
			for {
				if symbol(i, ".") {
					i += 2
				} else if symbol(i, "(") {
					i = min(t.closing(i)+1, len(t.list))
				} else if i < len(t.list) && t.list[i].kind == 's' && t.list[i-1].kind != 'c' {
					i++ // TIMESTAMP '...', or parts of one text
				} else {
					break
				}
			}
		}
		if symbol(i, "+", "-", "*", "/", "%", "^", "&", "|", "<<", ">>") || word(i, "DIV", "MOD", "COLLATE") {
			i++
			continue
		}
		if symbol(i, "<") && symbol(i+1, "<") || symbol(i, ">") && symbol(i+1, ">") || symbol(i, "|") && symbol(i+1, "|") {
			i += 2
			continue
		}
		break
	}
	return min(i, len(t.list))
}

// systemTimeAt reads FOR SYSTEM_TIME at token i and returns the call that stands for it.
func (t tokens) systemTimeAt(i int) (call string, end int, found bool) {
	if !t.at(i, "FOR", "SYSTEM_TIME") {
		return "", i, false
	}
	text := func(from, to int) string {
		if from >= to {
			return ""
		}
		return t.text[t.start(from):t.after(to-1)]
	}
	two := func(kind, between string) (string, int, bool) {
		from := i + 3
		units := func(at int) (string, int) {
			unit := ""
			if t.at(at, "TRANSACTION") && !t.at(at+1, "(") {
				unit, at = "transaction ", at+1
			} else if t.at(at, "TIMESTAMP") && at+1 < len(t.list) && t.list[at+1].kind != 's' && !t.at(at+1, "(") {
				at++
			}
			return unit, at
		}
		unit, from := units(from)
		mid := t.expressionEnd(from)
		if !t.at(mid, between) {
			return "", i, false
		}
		other, to := units(mid + 1)
		end := t.expressionEnd(to)
		return systemTime + "('" + cmp.Or(unit, other) + kind + "'," + text(from, mid) + "," + text(to, end) + ")", end, to < end
	}
	switch {
	case t.at(i+2, "ALL"):
		return systemTime + "('all')", i + 3, true
	case t.at(i+2, "AS", "OF"):
		from, unit := i+4, ""
		if t.at(from, "TRANSACTION") && !t.at(from+1, "(") {
			from, unit = from+1, "transaction "
		} else if t.at(from, "TIMESTAMP") && from+1 < len(t.list) && t.list[from+1].kind != 's' && !t.at(from+1, "(") {
			from++
		}
		end = t.expressionEnd(from)
		return systemTime + "('" + unit + "as of'," + text(from, end) + ")", end, from < end
	case t.at(i+2, "FROM"):
		return two("from", "TO")
	case t.at(i+2, "BETWEEN"):
		return two("between", "AND")
	}
	return "", i, false
}

// versionCuts returns the changes for clauses about system-versioned tables and periods.
func (t tokens) versionCuts() (cuts []cut) {
	replace := func(i, j int, text string) { cuts = append(cuts, cut{t.start(i), t.after(j - 1), text}) }
	insert := func(at int, text string) { cuts = append(cuts, cut{at, at, text}) }
	last := func(i int) int { // the end of the text before token i
		if i == 0 {
			return 0
		}
		return t.after(i - 1)
	}
	for i := range t.list {
		call, end, found := t.systemTimeAt(i)
		if !found || t.at(i-1, "PERIOD") {
			continue
		}
		if t.at(i-1, ")") { // a subquery, for whose text there is no place but its name
			name := end
			if t.at(name, "AS") {
				name++
			}
			replace(i, end, "")
			if name < len(t.list) && (t.list[name].kind == 'w' || t.list[name].kind == 'q') {
				replace(name, name+1, "`"+versionMark+hex.EncodeToString([]byte(call))+" "+strings.ReplaceAll(t.list[name].name(), "`", "``")+"`")
			}
			continue
		}
		replace(i, end, "")
		at := end
		if t.at(at, "AS") {
			at += 2
		} else if at < len(t.list) && (t.list[at].kind == 'q' || t.list[at].kind == 'w' && !slices.Contains(afterTable, strings.ToUpper(t.list[at].text)) &&
			!t.list[at].isOne("USE", "IGNORE", "FORCE", "PROCEDURE", "RETURNING", "LOCK", "FETCH", "OFFSET", "FULL", "CROSS")) {
			at++
		}
		insert(last(min(at, len(t.list))), " AS OF TIMESTAMP "+call+" ")
	}
	cuts = append(cuts, t.portionCuts()...)
	if t.at(0, "DELETE", "HISTORY", "FROM") {
		for i := 3; i < len(t.list); i++ {
			if t.at(i, "BEFORE", "SYSTEM_TIME") {
				from, kind := i+2, "before"
				if t.at(from, "TRANSACTION") {
					from, kind = from+1, "transaction before"
				}
				if t.at(from, "TIMESTAMP") && from+1 < len(t.list) && t.list[from+1].kind != 's' && !t.at(from+1, "(") {
					from++
				}
				replace(1, 2, "")
				replace(i, len(t.list), "WHERE "+systemTime+"('"+kind+"',"+strings.TrimRight(t.text[t.start(min(from, len(t.list)-1)):], "; \n\t")+")")
				break
			}
		}
	}
	if len(t.list) == 0 || !t.list[0].isOne("CREATE", "ALTER") {
		return cuts
	}
	depth := 0
	for i := range t.list {
		switch {
		case t.at(i, "("):
			depth++
		case t.at(i, ")"):
			depth--
		case t.at(i, "ADD", "SYSTEM", "VERSIONING"), t.at(i, "DROP", "SYSTEM", "VERSIONING"):
			replace(i, i+3, "SECONDARY_ENGINE_ATTRIBUTE='"+versionMark+strings.ToUpper(t.list[i].text)+"'")
		case t.at(i, "WITH", "SYSTEM", "VERSIONING"), t.at(i, "WITHOUT", "SYSTEM", "VERSIONING"):
			equals := ""
			if depth == 0 && !t.at(0, "ALTER") {
				equals = "="
			}
			replace(i, i+3, "SECONDARY_ENGINE_ATTRIBUTE"+equals+" '"+versionMark+strings.ToUpper(t.list[i].text)+"'")
		case t.at(i, "AS", "ROW", "START"), t.at(i, "AS", "ROW", "END"):
			from := i
			if t.at(i-2, "GENERATED", "ALWAYS") {
				from -= 2
			}
			replace(from, i+3, "SECONDARY_ENGINE_ATTRIBUTE '"+versionMark+strings.ToUpper(t.list[i+2].text)+"'")
		case t.at(i, "PERIOD") && (t.at(i+1, "FOR") || t.at(i+1, "IF")) && !t.at(i-1, "."):
			mark, name := versionMark, i+2
			for name < len(t.list) && !t.at(name-1, "FOR") {
				name++
			}
			if name >= len(t.list) {
				continue
			}
			if t.at(i+1, "IF") {
				mark += optionalMark
			}
			quoted := "`" + mark + strings.ReplaceAll(t.list[name].name(), "`", "``") + "`"
			if t.at(i-1, "DROP") {
				replace(i, name+1, "CONSTRAINT "+quoted)
			} else if t.at(name+1, "(") && t.at(name+3, ",") && t.at(name+5, ")") {
				replace(i, name+6, "CONSTRAINT "+quoted+" CHECK ("+quoteName(t.list[name+2].name())+" < "+quoteName(t.list[name+4].name())+")")
			}
		case t.at(i, "WITHOUT", "OVERLAPS") && i > 0 && !t.at(i-1, "(") && !t.at(i-2, "("):
			replace(i-1, i+2, "`"+versionMark+strings.ReplaceAll(t.list[i-1].name(), "`", "``")+"`")
		}
	}
	return cuts
}

// timeRange is the part of the history that a query asks for: the versions that began
// before until, or then if closed is set, and ended after since.
type timeRange struct {
	all          bool
	since, until ast.ExprNode
	kind         string
	transaction  bool
	used         bool // there is a versioned table
}

// timesOf reads the call that systemTimeAt has made.
func timesOf(n ast.ExprNode) (*timeRange, error) {
	f, isCall := n.(*ast.FuncCallExpr)
	if !isCall || f.FnName.L != systemTime {
		return nil, syntaxError("AS OF TIMESTAMP")
	}
	r := &timeRange{kind: f.Args[0].(ast.ValueExpr).GetString()}
	r.kind, r.transaction = strings.CutPrefix(r.kind, "transaction ")
	switch r.kind {
	case "all":
		r.all = true
	case "as of":
		r.since, r.until = f.Args[1], f.Args[1]
	default:
		r.since, r.until = f.Args[1], f.Args[2]
	}
	return r, nil
}

// aliasTimes takes the clause for a subquery out of its alias.
func aliasTimes(alias string) (name string, r *timeRange, err error) {
	rest, isMark := strings.CutPrefix(alias, versionMark)
	if !isMark {
		return alias, nil, nil
	}
	call, name, _ := strings.Cut(rest, " ")
	text, err := hex.DecodeString(call)
	if err != nil {
		return "", nil, syntaxError(alias)
	}
	if strings.Contains(string(text), "?") {
		return "", nil, unsupported("a parameter in FOR SYSTEM_TIME of a subquery")
	}
	n, err := parseExpression(string(text))
	if err != nil {
		return "", nil, syntaxError(string(text))
	}
	r, err = timesOf(n)
	return name, r, err
}

// notVersioned is the error for a table without versions.
func notVersioned(name string) error {
	return mysql.NewError(erVersNot, "Table `"+name+"` is not system-versioned")
}

// notLocked is the error for an attempt to change or lock past rows.
func notLocked(name string) error {
	return mysql.NewDefaultError(mysql.ER_TABLE_NOT_LOCKED_FOR_WRITE, name)
}

// addPastCTE adds a WITH expression that is read as of another time than elsewhere.
func (s *scope) addPastCTE(src *source, c *cte) error {
	if c.open {
		return unsupported("FOR SYSTEM_TIME for a recursive reference")
	}
	p := *s.planner
	p.ctes = p.ctes[:slices.Index(p.ctes, c)]
	again := &cte{name: c.name, names: c.names, query: c.query}
	if err := p.define(again, s.outer, c.recursive()); err != nil {
		return err
	}
	s.uses, s.calls, s.volatile = p.uses, s.calls || p.calls, s.volatile || p.volatile
	src.derived, src.outside = again.block, again.block.correlated
	s.contains(again.block)
	src.cols = slices.Clone(again.cols)
	return s.append(src)
}

// wantsPast returns which past rows of table t the source reads, nil for none.
func (s *scope) wantsPast(t *store.Table, own *timeRange, alias string) (*timeRange, error) {
	if t.Past() != nil && s.times != nil {
		s.times.used = true
	}
	switch {
	case own != nil && t.Past() == nil:
		return nil, notVersioned(alias)
	case own != nil && s.changing == "" && s.block.lock:
		return nil, notLocked(alias)
	case own != nil:
		return own, nil
	case t.Past() == nil:
		return nil, nil
	case s.times != nil:
		return s.times, nil
	case s.changing != "" || s.present:
		return nil, nil
	}
	v, err := s.session.systemVar(asOfSetting, false)
	if err != nil || v.IsText() { // DEFAULT
		return nil, err
	}
	s.volatile = true
	return &timeRange{kind: "as of", since: timeLiteral(v), until: timeLiteral(v)}, nil
}

// readPast has src read past rows too and returns the conditions for them.
func (s *scope) readPast(src *source, t *store.Table, r *timeRange) (conds []*cond, err error) {
	if r.transaction {
		return nil, mysql.NewError(erVersNoTransaction, "Transaction-precise system versioning for `"+t.Name+"` is not supported")
	}
	src.table = t.Past()
	if r.all {
		return nil, nil
	}
	start, end := t.RowTimes()
	n := len(s.block.sources) - 1
	outside := &scope{planner: s.planner, block: &block{}, clause: "FOR SYSTEM_TIME"}
	visible, low := s.visible, s.low
	defer func() { s.visible, s.low = visible, low }()
	compiled := func(value ast.ExprNode) (*expr, error) {
		e, err := outside.compile(precise(value))
		if err != nil {
			return nil, err
		}
		return parsedTime(e)
	}
	add := func(op opcode.Op, col int, value ast.ExprNode) error {
		e, err := compiled(value)
		if err != nil {
			return err
		}
		c, err := equality(op, s.use(place{n, col}), e)
		if err == nil {
			c.node = value
			conds = append(conds, c)
		}
		return err
	}
	begin := opcode.LE
	if r.kind == "from" {
		begin = opcode.LT
	}
	if err := add(begin, start, r.until); err != nil {
		return nil, err
	}
	if err := add(opcode.GT, end, r.since); err != nil {
		return nil, err
	}
	if r.kind != "as of" { // nothing if they are the wrong way round
		since, err := compiled(r.since)
		if err != nil {
			return nil, err
		}
		until, err := compiled(r.until)
		if err != nil {
			return nil, err
		}
		c, err := equality(begin, since, until)
		if err != nil {
			return nil, err
		}
		c.node = r.since
		conds = append(conds, c)
	}
	return conds, nil
}

// parsedTime converts a text to a time, and what is none to one before all others. It does
// so once in a statement.
func parsedTime(e *expr) (*expr, error) {
	if e.kind == store.Float || e.kind == store.Decimal || e.kind == store.Time {
		return nil, mysql.NewError(4079, "Illegal parameter data type "+wordFor(e.typ)+" for operation 'FOR SYSTEM_TIME'")
	}
	if e.isTime() {
		return e, nil
	}
	type known struct {
		x *execution
		v store.Value
	}
	var last atomic.Pointer[known]
	return &expr{typ: typ{kind: store.Datetime, scale: 6}, deps: e.deps, src: -1, eval: func(x *env) (store.Value, error) {
		if k := last.Load(); k != nil && k.x == x.execution && k.x != nil {
			return k.v, nil
		}
		v, err := e.eval(x)
		if err != nil || v.IsNull() {
			return store.Value{}, err
		}
		at, isTime := asTime(v)
		if !isTime {
			if at = (store.Value{K: store.Datetime, Scale: 6}); x.execution != nil {
				x.warn("Warning", mysql.ER_TRUNCATED_WRONG_VALUE, "Truncated incorrect datetime value: '"+v.String()+"'")
			}
		}
		last.Store(&known{x.execution, at})
		return at, nil
	}}, nil
}

func wordFor(t typ) string {
	switch t.kind {
	case store.Float:
		return "double"
	case store.Decimal:
		return "decimal"
	}
	return "time"
}

func isZero(n ast.ExprNode) bool {
	v, isValue := n.(ast.ValueExpr)
	return isValue && v.GetValue() == int64(0)
}

// precise gives NOW() all digits, as the times of versions have them.
func precise(n ast.ExprNode) ast.ExprNode {
	switch x := n.(type) {
	case *ast.ParenthesesExpr:
		return precise(x.Expr)
	case *ast.FuncCallExpr:
		if (len(x.Args) == 0 || len(x.Args) == 1 && isZero(x.Args[0])) && (x.FnName.L == "now" || x.FnName.L == "current_timestamp") {
			own := *x
			own.Args = []ast.ExprNode{ast.NewValueExpr(6, "", "")}
			return &own
		}
	}
	return n
}

// timeLiteral is an expression for a time.
func timeLiteral(v store.Value) ast.ExprNode {
	n, err := parseExpression("timestamp'" + v.String() + "'")
	if err != nil {
		return ast.NewValueExpr(nil, "", "")
	}
	return n
}

// rowTime applies the attribute of a column, without versionMark.
func (d *design) rowTime(c *store.Column, what string) {
	switch what {
	case "START", "END":
		c.RowTime, c.NotNull = strings.ToLower(what), true
	case "WITHOUT":
		c.Unversioned = true
	case "WITH":
		c.Unversioned = false
		d.versioned = append(d.versioned, c.Name)
	}
}

// noVersions refuses what cannot be done with a versioned table.
func noVersions(what string) error {
	return mysql.NewError(erVersNoOperation, "System-versioned tables do not support "+what)
}

// versioningOf is what a statement says about the versioning of a table.
type versioningOf struct {
	table      bool   // WITH SYSTEM VERSIONING for the table
	start, end string // of PERIOD FOR SYSTEM_TIME
	period     bool
	add, drop  bool // of ALTER TABLE
	altered    bool // it is one
}

// finishVersioning completes a new definition: with the columns for the times, or with
// an error if something is missing.
func (d *design) finishVersioning(v *versioningOf) error {
	var start, end *store.Column
	unversioned := 0
	for _, c := range d.columns {
		switch c.RowTime {
		case store.RowStart, store.RowEnd:
			at := &start
			if c.RowTime == store.RowEnd {
				at = &end
			}
			if *at != nil {
				return mysql.NewError(4134, "Duplicate ROW "+strings.ToUpper(c.RowTime)+" column `"+c.Name+"`")
			}
			*at = c
		default:
			if c.Unversioned {
				unversioned++
			}
		}
	}
	wrong := func(missing string) error {
		return mysql.NewError(erVersMissing, "Wrong parameters for `"+d.name+"`: missing '"+missing+"'")
	}
	enabled := v.table || v.add || d.versioning != nil
	if !enabled && len(d.versioned) > 0 && !v.drop {
		// Only the columns that say so have versions.
		enabled = true
		for _, c := range d.columns {
			if c.RowTime == "" && !c.Unversioned && !slices.ContainsFunc(d.versioned, func(n string) bool { return strings.EqualFold(n, c.Name) }) {
				c.Unversioned = true
				unversioned++
			}
		}
	}
	if !enabled {
		if (start != nil || end != nil || v.period) && v.altered {
			return notVersioned(d.name)
		}
		if start != nil || end != nil || v.period {
			return wrong("WITH SYSTEM VERSIONING")
		}
		return nil
	}
	shown := 0
	for _, c := range d.columns {
		if !c.Hidden && c.RowTime == "" {
			shown++
		}
	}
	none := mysql.NewError(erVersNoColumns, "Table `"+d.name+"` must have at least one versioned column")
	if d.versioning != nil && !v.add {
		switch {
		case v.period:
			return mysql.NewError(erVersAlready, "Table `"+d.name+"` is already system-versioned")
		case unversioned >= shown:
			return none
		case start == nil:
			return wrong("AS ROW START")
		case end == nil:
			return wrong("AS ROW END")
		}
		return nil
	}
	implicit := start == nil && end == nil && !v.period
	if implicit {
		for _, x := range []struct{ name, time string }{{"row_start", store.RowStart}, {"row_end", store.RowEnd}} {
			c := &store.Column{Name: x.name, Type: store.TimestampType, Scale: 6, NotNull: true, RowTime: x.time, Implicit: true, Invisible: true}
			if err := d.add(c, nil); err != nil {
				return err
			}
			if x.time == store.RowStart {
				start = c
			}
		}
	} else {
		switch {
		case start == nil:
			return wrong("AS ROW START")
		case end == nil:
			return wrong("AS ROW END")
		case !v.period:
			return wrong("PERIOD FOR SYSTEM_TIME")
		case !strings.EqualFold(v.start, start.Name) || !strings.EqualFold(v.end, end.Name):
			return mysql.NewError(erVersPeriod, "PERIOD FOR SYSTEM_TIME must use columns `"+start.Name+"` and `"+end.Name+"`")
		}
		for _, c := range []*store.Column{start, end} {
			if c.Type == store.BigInt && c.Unsigned {
				return unsupported("transaction-precise system versioning")
			}
			if c.Type != store.TimestampType || c.Scale != 6 {
				return mysql.NewError(erVersFieldWrong, "`"+c.Name+"` must be of type TIMESTAMP(6) for system-versioned table `"+d.name+"`")
			}
			c.Default, c.DefaultNow, c.DefaultExpr, c.UpdateNow = nil, false, "", false
		}
	}
	if unversioned >= shown {
		return none
	}
	d.versioning = &store.Versioning{Implicit: implicit}
	if v.add {
		now := store.DatetimeValue(d.now, 6)
		start.Initial = &now
	}
	return nil
}

// dropVersioning takes the versions out of a definition.
func (a *alteration) dropVersioning(specs []*ast.AlterTableSpec) error {
	if a.versioning == nil {
		return notVersioned(a.old.Name)
	}
	if a.versioning.Implicit {
		a.columns = slices.DeleteFunc(a.columns, func(c *store.Column) bool { return c.Implicit })
	} else {
		var missing []string
		for _, c := range a.columns {
			if c.RowTime != "" && !slices.ContainsFunc(specs, func(x *ast.AlterTableSpec) bool {
				return x.Tp == ast.AlterTableDropColumn && strings.EqualFold(x.OldColumnName.Name.O, c.Name)
			}) {
				missing = append(missing, "DROP COLUMN `"+c.Name+"`")
			}
			c.RowTime = ""
		}
		if missing != nil {
			return mysql.NewError(erVersMissing, "Wrong parameters for `"+a.old.Name+"`: missing '"+missing[0]+"'")
		}
	}
	a.versioning = nil
	return nil
}

// versionedAlter tells why the parts of ALTER TABLE are not allowed for a versioned table,
// unless the history may change with it.
func (a *alteration) versionedAlter(specs []*ast.AlterTableSpec, v *versioningOf) error {
	if a.old.Versioning == nil {
		for _, spec := range specs {
			if k := spec.Constraint; k != nil && spec.Tp != ast.AlterTableAddConstraint && strings.HasPrefix(k.Name, versionMark) {
				if name, _, _, _ := periodOf(k); strings.EqualFold(name, "SYSTEM_TIME") {
					return notVersioned(a.old.Name)
				}
			}
		}
		return nil
	}
	if mode, err := a.session.systemVar(alterHistory, false); err != nil || strings.EqualFold(mode.String(), "KEEP") {
		return err
	}
	for _, spec := range specs {
		switch spec.Tp {
		case ast.AlterTableDropIndex, ast.AlterTableAlterColumn, ast.AlterTableRenameColumn, ast.AlterTableIndexInvisible, ast.AlterTableRenameIndex, ast.AlterTableDropForeignKey,
			ast.AlterTableDropCheck, ast.AlterTableAlterCheck, ast.AlterTableDropPrimaryKey:
			continue
		case ast.AlterTableAddConstraint:
			if !slices.Contains([]ast.ConstraintType{ast.ConstraintPrimaryKey, ast.ConstraintUniq, ast.ConstraintUniqKey, ast.ConstraintUniqIndex}, spec.Constraint.Tp) {
				continue
			}
		}
		return mysql.NewError(erVersAlterRefused, "Not allowed for system-versioned `"+a.old.Schema+"`.`"+a.old.Name+"`. Change @@system_versioning_alter_history to proceed with ALTER.")
	}
	return nil
}

// takePeriods removes the constraints that stand for PERIOD FOR and returns them.
func takePeriods(list []*ast.Constraint) (rest []*ast.Constraint, periods []*ast.Constraint) {
	for _, k := range list {
		if strings.HasPrefix(k.Name, versionMark) && k.Tp == ast.ConstraintCheck {
			periods = append(periods, k)
		} else {
			rest = append(rest, k)
		}
	}
	return rest, periods
}

// periodOf reads such a constraint.
func periodOf(k *ast.Constraint) (name, start, end string, optional bool) {
	name = strings.TrimPrefix(k.Name, versionMark)
	name, optional = strings.CutPrefix(name, optionalMark)
	if x, isComparison := k.Expr.(*ast.BinaryOperationExpr); isComparison {
		l, isColumn := x.L.(*ast.ColumnNameExpr)
		r, isOther := x.R.(*ast.ColumnNameExpr)
		if isColumn && isOther {
			start, end = l.Name.Name.O, r.Name.Name.O
		}
	}
	return name, start, end, optional
}

// generatedGiven is for a value for a generated column.
func (s *Session) generatedGiven(c *store.Column, t *store.Table) error {
	if !s.maria() {
		return givenGenerated(c, t)
	}
	if s.modes.strict {
		return rowTimeGiven(t, c)
	}
	s.noteError("Warning", rowTimeGiven(t, c))
	return nil
}

func rowTimeGiven(t *store.Table, c *store.Column) error {
	return mysql.NewError(erVersReadOnly, "The value specified for generated column '"+c.Name+"' in table '"+t.Name+"' has been ignored")
}

// refuseRowTime is for a value for a column with the time of a version, which only
// system_versioning_insert_history allows.
func (x *execution) refuseRowTime(t *store.Table, c *store.Column) error {
	if x.session.filling != nil {
		return nil
	}
	err := rowTimeGiven(t, c)
	if x.session.modes.strict {
		return err
	}
	x.warn("Warning", erVersReadOnly, err.(*mysql.MyError).Message)
	return nil
}

// rowsChanged is how many rows change if one of t gets other values.
func rowsChanged(t *store.Table) uint64 {
	if t.Versioning != nil {
		return 2
	}
	return 1
}

// storePast stores those of the rows that say that they have ended and returns the others.
func storePast(x *execution, b *store.Batch, t *store.Table, rows []store.Row, ignore bool) (rest []store.Row, n uint64, err error) {
	for _, row := range rows {
		past, err := givenTimes(t, row, x.tx.Now)
		if err != nil {
			return nil, n, err
		}
		if !past {
			rest = append(rest, row)
			continue
		}
		if err := b.InsertPast(t, row); err != nil {
			if !ignore || !x.warnError(toMySQL(err)) {
				return nil, n, err
			}
			continue
		}
		n++
	}
	return rest, n, nil
}

// givenTimes checks the times that a statement gives a row, and tells whether it is a past
// one.
func givenTimes(t *store.Table, row store.Row, now store.Value) (past bool, err error) {
	start, end := t.RowTimes()
	if row[start].IsNull() && row[end].IsNull() {
		return false, nil
	}
	if row[end].IsNull() || row[end].N == 0 {
		row[end] = store.EndOfTime
	}
	if row[start].IsNull() && row[end] != store.EndOfTime {
		row[start] = now
	}
	if !row[start].IsNull() && row[start].N >= row[end].N {
		return false, mysql.NewError(erVersBadRange, "Incorrect system-version range '"+t.Columns[start].Name+"' value: '"+row[start].String()+"' and '"+
			t.Columns[end].Name+"' value: '"+row[end].String()+"'")
	}
	return row[end].N < store.EndOfTime.N, nil
}

func (a *rights) mayDeleteHistory(schema, table string) error {
	have, _ := a.table(schema, table)
	if a.all || a.dynamic("DELETE_HISTORY") || have&store.DeleteHistory != 0 || have&store.TablePrivileges == store.TablePrivileges {
		return nil
	}
	return a.deniedTable("DELETE HISTORY", table)
}

// historyPlan is DELETE HISTORY.
type historyPlan struct {
	table  *store.Table
	before *expr // nil: all of it
}

// deleteHistory plans x if it is DELETE HISTORY, else it returns nil.
func (p *planner) deleteHistory(x *ast.DeleteStmt) (plan, error) {
	var before ast.ExprNode
	switch {
	case x.IsMultiTable && x.BeforeFrom && x.Where == nil && len(x.Tables.Tables) == 1 && x.Tables.Tables[0].Name.L == "history" && x.Tables.Tables[0].Schema.L == "":
	case x.Where != nil:
		f, isCall := x.Where.(*ast.FuncCallExpr)
		if !isCall || f.FnName.L != systemTime {
			return nil, nil
		}
		if before = f.Args[1]; strings.HasPrefix(f.Args[0].(ast.ValueExpr).GetString(), "transaction") {
			return nil, unsupported("transaction-precise system versioning")
		}
	default:
		return nil, nil
	}
	join := x.TableRefs.TableRefs
	from, isSource := join.Left.(*ast.TableSource)
	if !isSource || join.Right != nil || from.AsName.L != "" {
		return nil, nil
	}
	name, isTable := from.Source.(*ast.TableName)
	if !isTable || name.Name.L == "history" && before == nil {
		return nil, nil
	}
	t, err := p.resolve(name)
	if err != nil {
		return nil, cmp.Or(p.access.mayDeleteHistory(cmp.Or(name.Schema.O, p.schema), name.Name.O), err)
	}
	if err := p.access.mayDeleteHistory(t.Schema, t.Name); err != nil {
		return nil, err
	}
	if t.View != nil {
		return nil, mysql.NewError(erIsView, "'"+t.Name+"' is a view")
	}
	if t.Past() == nil {
		return nil, notVersioned(t.Name)
	}
	pl := &historyPlan{table: t}
	if before != nil {
		e, err := (&scope{planner: p, block: &block{}, clause: "FOR SYSTEM_TIME"}).compile(before)
		if err != nil {
			return nil, err
		}
		if pl.before, err = parsedTime(e); err != nil {
			return nil, err
		}
	}
	return pl, nil
}

func (p *historyPlan) run(x *execution, _ *autoIDs, _ bool) (*mysql.Result, *store.Batch, error) {
	var before store.Value
	if p.before != nil {
		v, err := p.before.eval(&env{execution: x})
		if err != nil {
			return nil, nil, err
		}
		if !v.IsTime() || !v.IsRealDate() {
			return ok(0, 0), nil, nil
		}
		before = x.session.utc(store.DatetimeValue(v.Time(), 6))
	}
	b := x.tx.NewBatch()
	if x.session.txn == nil && x.session.inner == nil {
		// Nothing else belongs to the statement, so it can take several transactions.
		n, err := x.session.db.ClearHistory(p.table.Schema, p.table.Name, p.table.ID, before, x.session.unlogged)
		return ok(uint64(n), 0), b, err
	}
	n, _, err := b.DeletePast(p.table, before, nil, math.MaxInt32)
	return ok(uint64(n), 0), b, err
}

// withRowEnd returns the columns of a key as MariaDB lists them: unique keys of a table with
// its own columns for the times of versions have the end.
func withRowEnd(t *store.Table, cols []int, unique bool) []int {
	_, end := t.RowTimes()
	if t.Versioning == nil || t.Versioning.Implicit || !unique || slices.Contains(cols, end) {
		return cols
	}
	return append(slices.Clone(cols), end)
}

// portionCuts returns the changes for FOR PORTION OF.
func (t tokens) portionCuts() (cuts []cut) {
	update := t.at(0, "UPDATE")
	if !update && !t.at(0, "DELETE") {
		return nil
	}
	for i := range t.list {
		if !t.at(i, "FOR", "PORTION", "OF") || i+5 >= len(t.list) || !t.at(i+4, "FROM") {
			continue
		}
		mid := t.expressionEnd(i + 5)
		if !t.at(mid, "TO") || mid == i+5 {
			return nil
		}
		end := t.expressionEnd(mid + 1)
		if end == mid+1 {
			return nil
		}
		text := t.text[t.start(i+5):t.after(mid-1)] + "," + t.text[t.start(mid+1):t.after(end-1)]
		call := portionCall + "('" + strings.ReplaceAll(t.list[i+3].name(), "'", "''") + "'," + text + ")"
		cuts = append(cuts, cut{t.start(i), t.after(end - 1), ""})
		// The call goes before all that has parameters: they must stay in order.
		at := end
		for at < len(t.list) && !t.at(at, "SET") && !t.at(at, "WHERE") && !t.at(at, "ORDER") && !t.at(at, "LIMIT") && !t.at(at, "RETURNING") {
			at++
		}
		switch {
		case update && t.at(at, "SET"):
			cuts = append(cuts, cut{t.after(at), t.after(at), " `" + versionMark + "`=" + call + ","})
		case update:
			return nil
		case t.at(at, "WHERE"):
			cuts = append(cuts, cut{t.after(at), t.after(at), " " + call + " AND ("})
			depth := 0
			for at++; at < len(t.list); at++ {
				if t.at(at, "(") {
					depth++
				} else if t.at(at, ")") {
					depth--
				} else if depth == 0 && (t.at(at, "ORDER") || t.at(at, "LIMIT") || t.at(at, "RETURNING") || t.at(at, ";")) {
					break
				}
			}
			cuts = append(cuts, cut{t.after(at - 1), t.after(at - 1), ")"})
		default:
			cuts = append(cuts, cut{t.after(at - 1), t.after(at - 1), " WHERE " + call})
		}
		break
	}
	return cuts
}

// systemTimeText shows what versionCuts has made of FOR SYSTEM_TIME that way again.
func systemTimeText(text string) string {
	if !strings.Contains(text, systemTime) && !strings.Contains(text, versionMark) {
		return text
	}
	t := tokensOf(text, 0)
	clause := func(call string) string {
		c := tokensOf(call, 0)
		var args []string
		for i, from, depth := 2, 2, 1; i < len(c.list); i++ {
			switch {
			case c.at(i, "("):
				depth++
			case c.at(i, ")"):
				depth--
			}
			if depth == 0 || depth == 1 && c.at(i, ",") {
				args = append(args, call[c.start(from):c.start(i)])
				from = i + 1
			}
		}
		kind, transaction := strings.CutPrefix(strings.Trim(args[0], "'"), "transaction ")
		for i, a := range args {
			if transaction {
				args[i] = "TRANSACTION " + a
			} else if a[0] != '\'' {
				args[i] = "TIMESTAMP " + a
			}
		}
		switch kind {
		case "as of":
			return "FOR SYSTEM_TIME AS OF " + args[1]
		case "from":
			return "FOR SYSTEM_TIME FROM " + args[1] + " TO " + args[2]
		case "between":
			return "FOR SYSTEM_TIME BETWEEN " + args[1] + " AND " + args[2]
		}
		return "FOR SYSTEM_TIME ALL"
	}
	var cuts []cut
	for i, x := range t.list {
		switch {
		case t.at(i, "AS", "OF", "TIMESTAMP", systemTime, "("):
			end := t.closing(i + 4)
			if end == len(t.list) {
				return text
			}
			before := i // the alias
			if t.at(i-2, "AS") {
				before = i - 2
			} else if i > 1 && t.list[i-1].kind == 'q' && (t.list[i-2].kind == 'q' || t.list[i-2].kind == 'w' && !t.list[i-2].isOne("FROM", "JOIN", "STRAIGHT_JOIN")) {
				before = i - 1
			}
			shown := clause(text[t.start(i+3):t.after(end)])
			if before == i {
				cuts = append(cuts, cut{t.start(i), t.after(end), shown})
				break
			}
			cuts = append(cuts, cut{t.start(before), t.start(before), shown + " "}, cut{t.after(i - 1), t.after(end), ""})
		case x.kind == 'q' && strings.HasPrefix(x.name(), versionMark):
			call, name, _ := strings.Cut(strings.TrimPrefix(x.name(), versionMark), " ")
			if b, err := hex.DecodeString(call); err == nil {
				at := i
				if t.at(i-1, "AS") {
					at--
				}
				cuts = append(cuts, cut{t.start(at), t.start(at), clause(string(b)) + " "}, cut{t.start(i), t.after(i), quoteName(name)})
			}
		}
	}
	return applied(text, cuts)
}

// withoutVersions removes what a temporary table that is made like another one does not have.
func (d *design) withoutVersions() error {
	if d.versioning == nil {
		return nil
	}
	isTime := func(c *store.Column) bool { return c.RowTime != "" }
	if slices.ContainsFunc(d.primary, isTime) {
		return unsupported("a temporary table like one with the time of versions in its primary key")
	}
	d.indexes = slices.DeleteFunc(d.indexes, func(ix *indexDesign) bool { return slices.ContainsFunc(ix.columns, isTime) })
	d.columns = slices.DeleteFunc(d.columns, isTime)
	for _, ix := range d.indexes {
		ix.Past = 0
	}
	d.versioning = nil
	return nil
}
