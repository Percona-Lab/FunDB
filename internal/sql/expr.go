package sql

import (
	"errors"
	"fmt"
	"math"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
	"github.com/pingcap/tidb/pkg/parser/opcode"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// execution is the state of one run of a statement.
type execution struct {
	id      uint64 // see keep
	session *Session
	tx      *store.Txn
	args    []store.Value
	now     time.Time
	// newInsertID is what LAST_INSERT_ID(x) was called with.
	newInsertID uint64
	random      map[*expr]*[2]uint64        // states of RAND(seed)
	found       uint64                      // for FOUND_ROWS()
	into        func([][]store.Value) error // takes the rows instead of the client
	export      *exporting                  // the same, for a file
	stream      bool                        // rows do not stay in memory, so few of them should be read ahead
	direct      bool                        // rows go to the client, see deliver
	catalog     *store.Catalog              // with which the plan was made
	locking     bool                        // SERIALIZABLE: every read conflicts with concurrent writes
	// subqueries holds the results of subqueries that do not depend on the
	// row being processed.
	subqueries map[*block]*onceResult
	searches   map[*search]*searched
	looks      map[*area]*looked // for geometries, see gisindex.go
	levels     map[*store.Index]levels
	frame      *spFrame       // variables of the stored program the statement is in
	uses       []*store.Table // by the statement and those that called it
	serial     bool           // expressions must not be evaluated at the same time
	changing   bool           // the statement stores what it computes
	unfit      string         // why JSON_SCHEMA_VALID last was false
	trial      bool           // conditions are tried on a sample
	warned     map[*expr]bool // constants that were reported, see first
	inPieces   atomic.Int64   // blocks that run in pieces, one inside another
	measure    *measure       // for EXPLAIN ANALYZE, else nil
	kept       atomic.Int64   // bytes since the last look at the heap, see grow
	mu         sync.Mutex     // guards the maps, and the session's diagnostics
}

type onceResult struct {
	sync.Once
	rows    [][]store.Value
	byKey   map[string][]store.Value // of an unnested subquery
	matches map[string][][]store.Row // of an unnested EXISTS
	set     map[string]bool          // the rows as hash keys, for IN
	nulls   bool                     // there are NULLs in rows
	runs    atomic.Int64             // for single rows, before that
	mu      sync.Mutex
	known   map[outerValues]*onceResult // of a correlated subquery, by the values it was run with
	asked   int
	found   int
	err     error
}

// outerValues are the values that a correlated subquery reads outside.
type outerValues [3]store.Value

// env is what expressions are evaluated against: the current row of each
// source of a query block, and the enclosing block's env.
type env struct {
	*execution
	rows  []store.Row // nil: no row yet, or the missing side of a LEFT JOIN
	aggs  []store.Value
	wins  []store.Value
	level int // of a row with totals: the number of group columns it has, plus one
	outer *env
	old   []store.Row // of UPDATE ... RETURNING: the rows before
	round *cteRound   // of the recursive WITH that is being computed
	// stack has the arguments of the functions being evaluated, one after the
	// other, so that these do not need memory for every row.
	stack []store.Value
	// awaited tells whether others wait for the piece of work that this belongs to, and
	// passing is what its last long value takes of the memory for these.
	awaited func() bool
	passing int64
	script  *script // the context that the last function in JavaScript had
	number  uint64  // of the row for ROWNUM
}

// expr is a compiled expression.
type expr struct {
	typ
	eval func(*env) (store.Value, error)
	deps uint64 // sources of its query block that it reads, as a bit set
	src  int    // for a plain column of its block: the source, else -1
	col  int
	name string // of that column
	// param is set for a parameter, whose value need not have the type it had
	// when the statement was planned.
	param bool
	// called is the name of the function that it is a call of.
	called string
	// listed is set for one of several values of an IN.
	listed bool
	// variable is set for a user variable.
	variable bool
	// known is the value of a constant.
	known  *store.Value
	number *expr // the same as a date, for calculations
	// equal are two columns that are the same if the expression is true.
	equal []*expr
	// up is, for a column of the enclosing block, what it is there.
	up *expr
	// search is set for a MATCH.
	search *search
	// distance is set for the distance between vectors.
	distance *distance
	// within is set for a limit on it.
	within *within
	// areas tell where geometries are if the expression is true, and span is set for the
	// distance between two of them.
	areas []*area
	span  *span
	// semi is set for a subquery that can become a join.
	semi *semi
	// node is what it was compiled from, for EXPLAIN.
	node ast.ExprNode
	// late tells that it must not be evaluated while planning.
	late bool
	// sides are the two operands of a comparison with =, as they are compared.
	sides *[2]*expr
}

// perRow is set in expr.deps if the expression contains a subquery that has to
// run again for every row, outerRef if it reads a column of an enclosing block.
// The other bits stand for sources.
const (
	perRow     = 1 << 63
	outerRef   = 1 << 62
	maxSources = 61
)

// sourcesOnly drops the flag that does not matter for the order of a block's
// own sources.
func sourcesOnly(deps uint64) uint64 { return deps &^ outerRef }

func constant(v store.Value) *expr {
	return &expr{typ: typeOf(v), src: -1, known: &v, eval: func(*env) (store.Value, error) { return v, nil }}
}

// planner turns a parsed statement into a plan for one catalog version and
// set of parameter types.
type planner struct {
	session *Session
	catalog *store.Catalog
	access  *rights // whose rights count; nil if no tables can be named
	schema  string  // current database
	params  []typ   // empty while a statement is being prepared
	// volatile tells that the plan depends on variables, so that it cannot be
	// used again.
	volatile  bool
	ctes      []*cte // those visible, innermost last
	viewDepth int
	oldValues int            // calls of VALUES(column)
	names     *spScope       // of a stored program
	uses      []*store.Table // all that were resolved
	calls     bool           // stored functions are called
	exclusive bool           // FOR UPDATE is used on stored tables
	args      []store.Value  // the parameters' values, for estimates
	blind     bool           // do without statistics
	stats     map[*store.Table]*store.Statistics
	deferJoin bool       // the next SELECT gets more conditions, see block.pending
	times     *timeRange // of FOR SYSTEM_TIME, for the tables of a view or subquery
	present   bool       // the statement changes something: system_versioning_asof does not apply
	existence bool       // the next SELECT only has to tell whether there are rows
	// origin collects what the column names of a view's query stand for.
	origin map[*ast.ColumnName]sourceColumn
	blocks map[*ast.SelectStmt]*block // the plans of its parts
}

// scope resolves the names in one query block.
type scope struct {
	*planner
	block *block
	outer *scope
	// around is the expression that has the one being compiled as an operand.
	around ast.ExprNode
	// implying is set while conditions are compiled a second time.
	implying bool
	late     int    // counts what has to wait until the statement runs
	clause   string // for error messages

	aliases    []*output // select list, visible in HAVING, ORDER BY, GROUP BY
	aliasFirst bool
	aggregates bool // whether aggregate functions may appear here
	inside     bool // compiling an aggregate's argument
	loose      []looseColumn
	visible    []place // where names without a table are found; nil: everywhere
	low        int     // the first source that can be seen
	bottom     int     // the first source of the view that is being taken apart
	windows    bool    // whether window functions may appear here
	named      []ast.WindowSpec
	global     bool               // of a UNION, whose ORDER BY cannot name tables
	fields     []*ast.SelectField // of the select list
	changing   string             // the statement if its target tables are being resolved
	returns    string             // the statement if this is its RETURNING clause
	viewConds  []*cond            // of the views among them
	groupTexts []string           // of the expressions in GROUP BY
	groupings  []func() error     // checks of GROUPING() once GROUP BY is known
	found      int                // what nearest was for the aggregate function compiled last
	members    int                // of the select list that an IN compares, while its subquery is compiled as matches
	nearest    int                // the number of blocks between an aggregate function and the closest column in its argument, or -1
}

// looseColumn is a column used outside aggregate functions.
type looseColumn struct {
	src, col int
	name     string
	clause   string // where it is, for messages
	nested   bool   // in a subquery
}

// outerAlias looks up a name in the select list of an enclosing block, which a
// subquery there may use. inner is the clause of the subquery.
func (s *scope) outerAlias(n *ast.ColumnName, depth int, inner string) (*expr, error) {
	if n.Table.O != "" || s.clause == "where clause" || s.clause == "on clause" {
		return nil, nil
	}
	for _, o := range s.block.out {
		if !strings.EqualFold(o.name, n.Name.O) {
			continue
		}
		if o.window {
			return nil, mysql.NewError(3594, "You cannot use the alias '"+o.name+"' of an expression containing a window function in this context.'")
		}
		if o.aggregates && inner != "having clause" {
			return nil, mysql.NewError(mysql.ER_ILLEGAL_REFERENCE, "Reference '"+o.name+"' not supported (reference to group function)")
		}
		return &expr{typ: o.typ, src: -1, deps: outerRef, eval: func(e *env) (store.Value, error) {
			for range depth {
				e = e.outer
			}
			return o.eval(e)
		}}, nil
	}
	return nil, nil
}

// shows reports whether a column is in the select list or in GROUP BY.
func (s *scope) shows(src, col int) bool {
	is := func(e *expr) bool { return e.src == src && e.col == col }
	return slices.ContainsFunc(s.block.group, is) || slices.ContainsFunc(s.block.out, func(o *output) bool { return is(o.expr) })
}

func (s *scope) unknown(name string) error {
	table, _, qualified := strings.Cut(name, ".")
	if s.global && qualified {
		return mysql.NewError(1250, "Table '"+table+"' from one of the SELECTs cannot be used in global ORDER clause")
	}
	for out := s.outer; out != nil && !qualified; out = out.outer {
		if slices.ContainsFunc(out.fields, func(f *ast.SelectField) bool { return strings.EqualFold(f.AsName.O, name) }) {
			return mysql.NewError(mysql.ER_ILLEGAL_REFERENCE, "Reference '"+name+"' not supported (forward reference in item list)")
		}
	}
	return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, name, s.clause)
}

func (s *scope) alias(name string) (*expr, error) {
	var found *expr
	for _, o := range s.aliases {
		if !strings.EqualFold(o.name, name) {
			continue
		}
		if found != nil && (found.src != o.src || found.col != o.col || o.src < 0) {
			return nil, mysql.NewDefaultError(mysql.ER_NON_UNIQ_ERROR, name, s.clause)
		}
		found = o.expr
		if o.window && s.clause != "order clause" {
			return nil, mysql.NewError(3594, "You cannot use the alias '"+name+"' of an expression containing a window function in this context.'")
		}
		if o.aggregates && s.clause == "group statement" {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_GROUP_FIELD, name)
		}
		if o.aggregates && s.inside {
			return nil, mysql.NewError(mysql.ER_ILLEGAL_REFERENCE, "Reference '"+name+"' not supported (reference to group function)")
		}
	}
	return found, nil
}

// ofProgram returns the value of a variable of the program.
func (s *scope) ofProgram(slot int) *expr {
	return &expr{typ: variableType(s.names.column(slot)), src: -1, eval: inProgram(func(e *env) (store.Value, error) { return *e.frame.value(slot), nil })}
}

// local looks up a variable of the stored program that the statement is in, or
// a column of the row that a trigger is about.
func (s *scope) local(n *ast.ColumnName) (*expr, error) {
	if n.Table.O == "" {
		slot, found := s.names.slot(n.Name.O)
		if !found {
			return s.lastCondition(n.Name.O), nil
		}
		if s.names.arrayType(slot) != nil {
			return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1)
		}
		return s.ofProgram(slot), nil
	}
	if n.Schema.O == "" {
		if slot, t := s.names.array(n.Table.O); t != nil {
			return s.arrayMethod(n.Table.O, n.Name.O, nil, slot, t)
		}
		if slot, known, err := s.names.field(n.Table.O, n.Name.O); err != nil {
			return nil, err
		} else if known {
			return s.ofProgram(slot), nil
		}
	}
	isNew := strings.EqualFold(n.Table.O, "NEW")
	if s.names.table == nil || n.Schema.O != "" || !isNew && !strings.EqualFold(n.Table.O, "OLD") {
		return nil, nil
	}
	col := s.names.table.Column(n.Name.O)
	if col < 0 {
		return nil, mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, n.Name.O, strings.ToUpper(n.Table.O))
	}
	t := columnType(s.names.table.Columns[col])
	stamp := s.names.table.Columns[col].Type == store.TimestampType
	t.notNull = false
	return &expr{typ: t, src: -1, eval: inProgram(func(e *env) (store.Value, error) {
		row := e.frame.old
		if isNew {
			row = e.frame.new
		}
		if stamp {
			return e.session.local(row[col]), nil
		}
		return row[col], nil
	})}, nil
}

func (s *scope) column(n *ast.ColumnName) (*expr, error) {
	bare := n.Table.O == ""
	if s.names != nil {
		if e, err := s.local(n); e != nil || err != nil {
			return e, err
		}
	}
	if bare && s.aliasFirst {
		if e, err := s.alias(n.Name.O); e != nil || err != nil {
			return e, err
		}
	}
	for at, depth := s, 0; at != nil; at, depth = at.outer, depth+1 {
		src, col, err := at.find(n)
		if err != nil {
			if bare && at == s && s.clause == "group statement" {
				if e, aliasErr := s.alias(n.Name.O); e != nil && aliasErr == nil {
					return e, nil
				}
			}
			return nil, err
		}
		if src >= 0 && at == s && s.clause == "having clause" && !s.inside && !s.shows(src, col) {
			src = -1 // MySQL looks in the select list, GROUP BY and enclosing blocks only
		}
		if src < 0 && bare && at == s && s.clause == "group statement" {
			if e, err := s.alias(n.Name.O); e != nil || err != nil {
				return e, err
			}
		}
		if src < 0 {
			if e, err := at.outerAlias(n, depth, s.clause); depth > 0 && (e != nil || err != nil) {
				for in := s; in != at; in = in.outer {
					in.block.correlated, in.block.deep = true, true
					in.block.outerDeps |= outerRef
				}
				return e, err
			}
			continue
		}
		if err := at.block.sources[src].cols[col].secret; err != nil {
			return nil, err
		}
		if s.inside && (s.nearest < 0 || depth < s.nearest) {
			s.nearest = depth
		}
		if s.origin != nil && !at.block.sources[src].joined {
			s.origin[n] = sourceColumn{name: at.block.sources[src].cols[col].name, alias: at.block.sources[src].alias}
		}
		e := at.use(place{src, col})
		if depth > 0 {
			for in := s; in != at; in = in.outer {
				in.block.correlated = true
				if in.outer == at {
					in.block.outerDeps |= 1 << src
					in.block.refs = append(in.block.refs, e)
				} else {
					in.block.deep = true
					in.block.outerDeps |= outerRef // seen from in.outer
				}
			}
			if !at.inside {
				at.loose = append(at.loose, looseColumn{src: src, col: col, name: n.OrigColName(), nested: true})
			}
			var up *expr
			if depth == 1 {
				up = e
			}
			return &expr{typ: e.typ, src: -1, deps: outerRef, up: up, eval: func(e *env) (store.Value, error) {
				for range depth {
					e = e.outer
				}
				if r := e.rows[src]; r != nil {
					return r[col], nil
				}
				return store.Value{}, nil
			}}, nil
		}
		if !s.inside {
			s.loose = append(s.loose, looseColumn{src: src, col: col, name: n.OrigColName()})
		}
		return e, nil
	}
	if bare && !s.aliasFirst {
		if e, err := s.alias(n.Name.O); e != nil || err != nil {
			return e, err
		}
	}
	return nil, s.unknown(n.OrigColName())
}

func (s *scope) compileAll(list []ast.ExprNode) ([]*expr, error) {
	out := make([]*expr, len(list))
	for i, x := range list {
		var err error
		if out[i], err = s.compile(x); err != nil {
			return nil, err
		}
	}
	return out, nil
}

func (s *scope) compile(n ast.ExprNode) (*expr, error) {
	if x, isParentheses := n.(*ast.ParenthesesExpr); isParentheses {
		return s.compile(x.Expr)
	}
	outer, late := s.around, s.late
	s.around = n
	e, err := s.compileOne(n)
	s.around = outer
	if s.late += lateness(n); s.late > late && err == nil {
		e.late = true
	}
	if err == nil && outer != nil && e.isVector() {
		err = s.checkVector(outer, e)
	} else if err == nil && outer != nil && e.isGeometry() {
		err = s.checkGeometry(outer, e)
	}
	if err == nil && e.node == nil {
		e.node = n
	}
	if err == nil {
		e.keep(n)
	}
	return e, err
}

// kept is the value of a constant in one execution of a statement.
type kept struct {
	execution uint64
	v         store.Value
}

var executions atomic.Uint64

// keep has a time that is the same for the whole statement, like now() - INTERVAL 7 DAY, computed only
// once and not for every row, nor for each row of the sample that the planner tries it on.
func (e *expr) keep(n ast.ExprNode) {
	if _, calls := n.(*ast.FuncCallExpr); !calls || e.deps != 0 || e.late || e.param || e.known != nil || !e.isTime() || !isUnchanging(n) {
		return
	}
	var last atomic.Pointer[kept]
	eval := e.eval
	e.eval = func(v *env) (store.Value, error) {
		if v == nil || v.execution == nil || v.execution.id == 0 {
			return eval(v)
		}
		if k := last.Load(); k != nil && k.execution == v.execution.id {
			return k.v, nil
		}
		value, err := eval(v)
		if err == nil {
			last.Store(&kept{v.execution.id, value})
		}
		return value, err
	}
}

// isUnchanging tells whether n has the same value as long as a statement runs.
func isUnchanging(n ast.Node) bool {
	v := &unchangingVisitor{harmlessVisitor{ok: true}}
	n.Accept(v)
	return v.ok
}

type unchangingVisitor struct{ harmlessVisitor }

func (v *unchangingVisitor) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.ColumnNameExpr: // or a variable of a stored program
		v.ok = false
	case *ast.FuncCallExpr:
		v.ok = v.ok && x.FnName.L != "sysdate"
	}
	return v.harmlessVisitor.Enter(n)
}

func (s *scope) compileOne(n ast.ExprNode) (*expr, error) {
	switch x := n.(type) {
	case *ast.ColumnNameExpr:
		return s.column(x.Name)
	case *driver.ParamMarkerExpr:
		e := &expr{src: -1, param: true, eval: func(e *env) (store.Value, error) {
			if len(e.args) == 0 {
				if x.Order >= len(e.session.bound) { // while planning PREPARE
					return store.Value{}, errUnknown
				}
				return e.session.bound[x.Order], nil
			}
			return e.args[x.Order], nil
		}}
		if x.Order < len(s.params) {
			e.typ = s.params[x.Order]
		} else if x.Order < len(s.session.bound) {
			e.typ = typeOf(s.session.bound[x.Order])
		}
		return e, nil
	case *driver.ValueExpr:
		v, err := literal(x)
		if v.K == store.String {
			if v = v.Collated(s.session.text); s.session.collation == binaryName {
				v = store.BytesValue(v.S)
			}
		}
		e := constant(v)
		e.truth = pmysql.HasIsBooleanFlag(x.GetType().GetFlag())
		return e, err
	case *ast.DefaultExpr:
		return s.columnDefault(x)
	case *ast.CompareSubqueryExpr:
		return s.quantified(x)
	case *ast.VariableExpr:
		return s.variable(x)
	case *ast.UnaryOperationExpr:
		return s.unary(x)
	case *ast.BinaryOperationExpr:
		return s.binary(x)
	case *ast.BetweenExpr:
		v, err := s.compileAll([]ast.ExprNode{x.Expr, x.Left, x.Right})
		if err != nil {
			return nil, err
		}
		betweenTimes(v)
		if v, err = betweenAddresses(v); err != nil {
			return nil, err
		}
		withoutJSON(v, true)
		if v[0].json == extractedDoc {
			whole := *v[0]
			whole.json, v[0] = asDocument, &whole
		}
		low, err := comparison(opcode.GE, v[0], v[1])
		if err != nil {
			return nil, err
		}
		high, err := comparison(opcode.LE, v[0], v[2])
		if err != nil {
			return nil, err
		}
		if v[0].isTime() {
			low, high = lenient(low), lenient(high)
		}
		e := and(low, high)
		if x.Not {
			e = not(e)
		}
		return e, nil
	case *ast.IsNullExpr:
		v, err := s.compile(x.Expr)
		if err != nil {
			return nil, err
		}
		// MySQL finds zero dates this way, for ODBC programs.
		zeros := v.src >= 0 && v.isTime() && v.notNull && !x.Not && (s.clause == "where clause" || s.clause == "on clause")
		return predicate([]*expr{v}, true, func(a []store.Value) (store.Value, error) {
			return boolean((a[0].IsNull() || zeros && a[0].IsZeroDate()) != x.Not), nil
		}), nil
	case *ast.IsTruthExpr:
		v, err := s.compile(x.Expr)
		if err != nil {
			return nil, err
		}
		return predicate([]*expr{v}, true, func(a []store.Value) (store.Value, error) {
			is := !a[0].IsNull() && truth(a[0]) == (x.True != 0)
			return boolean(is != x.Not), nil
		}), nil
	case *ast.PatternInExpr:
		return s.in(x)
	case *ast.ExistsSubqueryExpr:
		return s.exists(x)
	case *ast.SubqueryExpr:
		return s.scalarSubquery(x)
	case *ast.CaseExpr:
		return s.caseExpr(x)
	case *ast.GetFormatSelectorExpr:
		return constant(store.StringValue(x.Selector.String())), nil
	case *ast.AggregateFuncExpr:
		return s.aggregate(x)
	case *ast.WindowFuncExpr:
		return s.window(x)
	case *compiled:
		return x.e, nil
	case *ast.FuncCallExpr:
		return s.function(x)
	case *ast.PatternLikeOrIlikeExpr:
		return s.like(x)
	case *ast.PatternRegexpExpr:
		return s.regexp(x)
	case *ast.MatchAgainst:
		return s.match(x)
	case *ast.FuncCastExpr:
		return s.cast(x)
	case *ast.SetCollationExpr:
		return s.collate(x)
	case *ast.ValuesExpr:
		return s.newValue(x)
	case *ast.RowExpr:
		return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1)
	}
	return nil, unsupported("this expression")
}

func literal(x *driver.ValueExpr) (store.Value, error) {
	switch x.Kind() {
	case driver.KindNull:
		return store.Value{}, nil
	case driver.KindInt64:
		return store.IntValue(x.GetInt64()), nil
	case driver.KindUint64:
		return store.UintValue(x.GetUint64()), nil
	case driver.KindString:
		if strings.EqualFold(x.GetType().GetCharset(), "binary") {
			return store.BytesValue(x.GetString()), nil
		}
		return store.StringValue(x.GetString()), nil
	case driver.KindBinaryLiteral, driver.KindMysqlBit:
		if strings.HasPrefix(x.GetType().GetCharset(), "utf8") {
			return store.StringValue(string(x.GetBinaryLiteral())), nil
		}
		return store.Value{K: store.Bytes, Scale: 1, S: string(x.GetBinaryLiteral())}, nil
	case driver.KindFloat64:
		return store.FloatValue(x.GetFloat64()), nil
	case driver.KindMysqlDecimal:
		if d, ok := store.ParseDecimal(x.GetMysqlDecimal().String()); ok {
			return d, nil
		}
	}
	return store.Value{}, unsupported("this kind of literal")
}

func depsOf(args []*expr) (d uint64) {
	for _, a := range args {
		d |= a.deps
	}
	return d
}

// apply returns an expression that evaluates args and passes them to f. With
// strict set, any NULL argument makes the result NULL. f must not keep the slice.
func apply(t typ, strict bool, args []*expr, f func([]store.Value) (store.Value, error)) *expr {
	return applyIn(t, strict, args, func(_ *env, a []store.Value) (store.Value, error) { return f(a) })
}

// applyIn is apply for functions that depend on the session.
func applyIn(t typ, strict bool, args []*expr, f func(*env, []store.Value) (store.Value, error)) *expr {
	// Quotients have more digits than their type tells, which count until they
	// are shown.
	round := t.kind == store.String || t.kind == store.Bytes || t.kind == store.JSON
	out := &expr{typ: t, src: -1, deps: depsOf(args)}
	out.eval = func(e *env) (store.Value, error) {
		if e == nil {
			e = &env{}
		}
		base, size := len(e.stack), 0
		for _, a := range args {
			v, err := a.eval(e)
			if err != nil || strict && v.IsNull() {
				e.stack = e.stack[:base]
				return store.Value{}, err
			}
			if round && v.K == store.Decimal && a.kind == store.Decimal && int(v.Scale) > a.scale {
				v = v.Rescale(a.scale)
			}
			e.stack = append(e.stack, v)
			size += len(v.S)
		}
		// No text is longer than a client could get. Otherwise a few functions
		// within each other could need all of the server's memory.
		if round && size > 4*MaxAllowedPacket {
			e.stack = e.stack[:base]
			return e.tooLong(out.called), nil
		}
		if len(e.stack) > base {
			size = max(size, resultSize(out.called, e.stack[base:]))
		}
		if round && size >= longValue && size <= 4*MaxAllowedPacket {
			if err := e.pass(size); err != nil {
				e.stack = e.stack[:base]
				return store.Value{}, err
			}
		}
		v, err := f(e, e.stack[base:len(e.stack):len(e.stack)])
		e.stack = e.stack[:base]
		if err == errDivision {
			return store.Value{}, e.byZero()
		}
		if len(v.S) > MaxAllowedPacket && round {
			return e.tooLong(out.called), err
		}
		if len(v.S) >= longValue && err == nil {
			err = e.pass(len(v.S))
		}
		if v.K == store.String {
			if t.kind == store.Bytes {
				v = store.BytesValue(v.S)
			} else if v.Scale = 0; t.coll != 0 {
				v = v.Collated(t.coll)
			}
		}
		return v, err
	}
	return out
}

// resultSize returns about how long the result of a function gets whose arguments do not
// have to be long for that, else 0.
func resultSize(name string, args []store.Value) int {
	var times store.Value
	each := 1
	switch name {
	case "repeat":
		times, each = args[len(args)-1], len(args[0].S)
	case "space":
		times = args[0]
	case "lpad", "rpad":
		if len(args) > 1 {
			times = args[1]
		}
	default:
		return 0
	}
	if n := whole(times); n > 0 && n <= MaxAllowedPacket && each <= MaxAllowedPacket {
		return int(min(n*int64(each), 4*MaxAllowedPacket+1))
	}
	return 0
}

var errDivision = mysql.NewError(1365, "Division by 0")

// byZero is called for divisions by zero, whose result is NULL.
func (x *execution) byZero() error { return x.undefined(errDivision) }

var errLogarithm = mysql.NewError(3020, "Invalid argument for logarithm")

// undefined reports why the result of an operation is NULL.
func (x *execution) undefined(why *mysql.MyError) error {
	if x == nil || !x.session.modes.divide {
		return nil
	}
	if x.changing && x.session.modes.strict {
		return why
	}
	x.warn("Warning", why.Code, why.Message)
	return nil
}

var (
	intType   = typ{kind: store.Int, notNull: true}
	truthType = typ{kind: store.Int, notNull: true, truth: true, length: 1}
)

// counting is a function returning an integer, or NULL if an argument is.
func counting(args []*expr, f func([]store.Value) (store.Value, error)) *expr {
	e := predicate(args, false, f)
	e.truth, e.length = false, 0
	return e
}

// predicate is a function returning 1, 0 or, unless never is set, NULL.
func predicate(args []*expr, never bool, f func([]store.Value) (store.Value, error)) *expr {
	t := truthType
	for _, a := range args {
		t.notNull = t.notNull && (never || a.notNull)
	}
	return apply(t, !never, args, f)
}

func holds(op opcode.Op, c int) bool {
	switch op {
	case opcode.EQ, opcode.NullEQ:
		return c == 0
	case opcode.NE:
		return c != 0
	case opcode.LT:
		return c < 0
	case opcode.LE:
		return c <= 0
	case opcode.GT:
		return c > 0
	}
	return c >= 0
}

var comparisonNames = map[opcode.Op]string{opcode.EQ: "=", opcode.NullEQ: "<=>", opcode.NE: "<>", opcode.LT: "<", opcode.LE: "<=", opcode.GT: ">", opcode.GE: ">="}

func comparison(op opcode.Op, l, r *expr) (*expr, error) {
	return comparedAs(comparisonNames[op], op, l, r)
}

// comparedAs is comparison where errors call it name.
func comparedAs(name string, op opcode.Op, l, r *expr) (*expr, error) {
	l, r, err := addressed(name, l, r)
	if err != nil {
		return nil, err
	}
	l, r, err = aligned(name, asYear(l, r), asYear(r, l))
	if err != nil {
		return nil, err
	}
	e := compared(op, l, r)
	e.within, e.areas = withinOf(op, l, r), areasIn(op, l, r)
	return e, nil
}

// compared compares two operands of the same collation.
func compared(op opcode.Op, l, r *expr) *expr {
	if op == opcode.EQ && l.src >= 0 && r.src >= 0 {
		e := compares(op, l, r)
		e.equal = []*expr{l, r}
		return e
	}
	return compares(op, l, r)
}

func compares(op opcode.Op, l, r *expr) *expr {
	l, r = asCompared(l, r), asCompared(r, l)
	l, r = besideJSON(l, r), besideJSON(r, l)
	l, r = timed(l, r), timed(r, l)
	l, r = numbered(l, r), numbered(r, l)
	if op == opcode.NullEQ {
		return predicate([]*expr{l, r}, true, func(a []store.Value) (store.Value, error) {
			if a[0].IsNull() || a[1].IsNull() {
				return boolean(a[0].IsNull() && a[1].IsNull()), nil
			}
			c, err := compare(a[0], a[1])
			return boolean(c == 0), err
		})
	}
	e := predicate([]*expr{l, r}, false, func(a []store.Value) (store.Value, error) {
		c, err := compare(a[0], a[1])
		return boolean(holds(op, c)), err
	})
	if op == opcode.EQ {
		e.sides = &[2]*expr{l, r}
	}
	return e
}

// betweenTimes converts texts of x BETWEEN y AND z if one of them is a date but
// x is not.
func betweenTimes(v []*expr) {
	i := slices.IndexFunc(v, func(e *expr) bool { return e.isTime() })
	if i <= 0 || !v[0].isText() {
		return
	}
	when := v[i]
	for i := range v {
		v[i] = timed(v[i], when)
	}
}

// asYear converts a number like 20 that is compared with a YEAR column to 2020.
func asYear(e, other *expr) *expr {
	if other.width != store.YearType || other.src < 0 || e.known == nil && !e.param && !e.variable {
		return e
	}
	out := *e
	convert := func(v store.Value) store.Value {
		if n := toNumber(v); !v.IsNull() && n.Float() == math.Trunc(n.Float()) {
			switch f := n.Float(); {
			case f > 0 && f < 70:
				return store.IntValue(int64(f) + 2000)
			case f >= 70 && f < 100:
				return store.IntValue(int64(f) + 1900)
			}
		}
		return v
	}
	if e.known != nil {
		return constant(convert(*e.known))
	}
	out.eval = func(x *env) (store.Value, error) {
		v, err := e.eval(x)
		return convert(v), err
	}
	return &out
}

// timed converts a text that is compared with a date.
func timed(e, other *expr) *expr {
	if other.isTime() && e.isInteger() && e.width == store.YearType { // 2026 is 2026-00-00
		return apply(typ{kind: store.Datetime}, true, []*expr{e}, func(a []store.Value) (store.Value, error) {
			d, _, _ := store.ParseLooseDatetime(fmt.Sprintf("%04d-00-00", a[0].N), 0, true)
			return d, nil
		})
	}
	if other.isTime() && other.src >= 0 && e.known != nil && (e.isInteger() || e.kind == store.Decimal) { // like 20261228
		if d, ok := store.ParseExactDatetime(dateDigits(*e.known), 6); ok && !d.IsZeroDate() {
			return constant(d)
		}
	}
	if other.isTime() && other.src >= 0 && e.param && (e.isInteger() || e.kind == store.Decimal) {
		return &expr{typ: typ{kind: store.Datetime, scale: 6}, src: -1, deps: e.deps, eval: func(x *env) (store.Value, error) {
			v, err := e.eval(x)
			if err == nil && (v.IsInteger() || v.K == store.Decimal) {
				if d, ok := store.ParseExactDatetime(dateDigits(v), 6); ok && !d.IsZeroDate() {
					return d, nil
				}
			}
			return v, err
		}}
	}
	if other.kind != store.Date && other.kind != store.Datetime || e.kind != store.String && e.kind != store.Bytes {
		return e
	}
	kind := strings.ToUpper(kindName(other.kind))
	return &expr{typ: typ{kind: store.Datetime, scale: 6}, src: -1, deps: e.deps, eval: func(x *env) (store.Value, error) {
		v, err := e.eval(x)
		if err != nil || !v.IsText() {
			return v, err
		}
		m := x.session.modes
		t, rest, ok := store.ParseLooseDatetime(v.S, 6, m.invalid)
		if ok && !m.invalid && !t.IsRealDate() && !t.IsZeroDate() && m.noZeroIn {
			ok = false
		}
		if x.session.maria() && !ok {
			if e.deps != 0 || x.first(e) {
				err = x.truncated("datetime", v)
			}
			return store.Value{K: store.Datetime}, err
		} else if x.session.maria() && strings.TrimSpace(rest) != "" {
			if e.deps != 0 || x.first(e) {
				err = x.truncated(strings.ToLower(kind), v)
			}
			return t, err
		}
		switch {
		case !ok && e.param && !x.changing:
			x.noDate(kind, v.S)
			return store.Value{}, nil
		case (e.param || e.variable) && (!ok || strings.TrimSpace(rest) != "") && other.name != "":
			if !ok {
				t = store.Value{K: store.Datetime}
			}
			return t, x.conversion(wrongFor(kind, v.S, other.name))
		case !ok && e.deps == 0 && !e.variable:
			if other.name != "" {
				x.warn("Warning", mysql.ER_TRUNCATED_WRONG_VALUE, wrongFor(kind, v.S, other.name))
			}
			return t, wrongTime(kind, v.S)
		case strings.TrimSpace(rest) == "" && ok:
			return t, nil
		case e.deps == 0 && !x.first(e):
		case e.deps == 0 && e.listed && x.session.compat == store.MySQL97:
			return t, x.truncated(strings.ToLower(kind), v)
		case ok && e.deps == 0 && other.name != "":
			return t, x.conversion(wrongFor(kind, v.S, other.name))
		case !ok:
			x.noDate(kind, v.S)
			return store.Value{K: store.Datetime}, nil
		default:
			x.warn("Warning", mysql.ER_TRUNCATED_WRONG_VALUE, "Truncated incorrect "+strings.ToLower(kind)+" value: '"+printable(v.S)+"'")
		}
		return t, nil
	}}
}

// noDate warns about a text that is no date where one of a kind is needed.
func (x *execution) noDate(kind, text string) {
	message := "Incorrect datetime value: '"
	if kind == "DATE" && x != nil && x.session != nil && x.session.compat == store.MySQL97 {
		message = "Truncated incorrect date value: '"
	}
	x.warn("Warning", mysql.ER_TRUNCATED_WRONG_VALUE, message+printable(text)+"'")
}

func wrongFor(kind, text, column string) string {
	return "Incorrect " + strings.ToLower(kind) + " value: '" + printable(text) + "' for column '" + column + "' at row 1"
}

// numbered warns about a text that is compared with a number but is none.
func numbered(e, other *expr) *expr {
	if other.kind != store.Int && other.kind != store.Uint && other.kind != store.Decimal && other.kind != store.Float || !e.isText() || e.kind == store.Bytes && e.known != nil ||
		e.known != nil && entire(e.known.S, true) {
		return e
	}
	out := *e
	out.known = nil
	out.eval = func(x *env) (store.Value, error) {
		v, err := e.eval(x)
		if err != nil || !v.IsText() || e.deps == 0 && !x.first(e) {
			return v, err
		}
		return v, x.numeric(v)
	}
	return &out
}

func and(l, r *expr) *expr { return logic(l, r, false) }
func or(l, r *expr) *expr  { return logic(l, r, true) }

// logic is OR if short is true and AND otherwise: short is the value of an
// operand that decides the result alone.
func logic(l, r *expr, short bool) *expr {
	t := truthType
	t.notNull = l.notNull && r.notNull
	l, r = condition(l), condition(r)
	return &expr{typ: t, src: -1, deps: l.deps | r.deps, eval: func(e *env) (store.Value, error) {
		null := false
		for _, x := range [2]*expr{l, r} {
			v, err := x.eval(e)
			if err != nil {
				return v, err
			}
			if v.IsNull() {
				null = true
			} else if truth(v) == short {
				return boolean(short), nil
			}
		}
		if null {
			return store.Value{}, nil
		}
		return boolean(!short), nil
	}}
}

func not(x *expr) *expr {
	x = condition(x)
	return predicate([]*expr{x}, false, func(a []store.Value) (store.Value, error) { return boolean(!truth(a[0])), nil })
}

// condition warns if a text is used as a condition and is no number.
func condition(e *expr) *expr {
	if !e.isText() {
		return e
	}
	return numbered(e, &expr{typ: typ{kind: store.Int}})
}

// choosing is condition for IF and CASE, where documents count as numbers.
func choosing(e *expr) *expr {
	v := []*expr{e, {typ: typ{kind: store.Int}}}
	withoutJSON(v, true)
	return condition(v[0])
}

// lenient treats an invalid date in a comparison as one that is different.
func lenient(e *expr) *expr {
	out := *e
	out.eval = func(x *env) (store.Value, error) {
		v, err := e.eval(x)
		var my *mysql.MyError
		if errors.As(err, &my) && my.Code == mysql.ER_WRONG_VALUE {
			return boolean(false), nil
		}
		return v, err
	}
	return &out
}

func (s *scope) unary(x *ast.UnaryOperationExpr) (*expr, error) {
	v, err := s.compile(x.V)
	if err != nil {
		return nil, err
	}
	if err := s.operands(x.Op, []*expr{v}); err != nil {
		return nil, err
	}
	switch x.Op {
	case opcode.Not, opcode.Not2:
		return not(v), nil
	case opcode.Plus:
		return v, nil
	case opcode.BitNeg:
		if isBinary(v) {
			return apply(v.typ, true, []*expr{v}, func(a []store.Value) (store.Value, error) {
				out := []byte(a[0].S)
				for i := range out {
					out[i] = ^out[i]
				}
				return store.BytesValue(string(out)), nil
			}), nil
		}
		return apply(typ{kind: store.Uint, notNull: v.notNull}, true, []*expr{v}, func(a []store.Value) (store.Value, error) {
			return store.UintValue(^bits(a[0])), nil
		}), nil
	case opcode.Minus:
		if lit, isLiteral := x.V.(*driver.ValueExpr); isLiteral {
			if n, err := literal(lit); err == nil && n.K == store.Uint && n.N == 1<<63 {
				return constant(store.IntValue(math.MinInt64)), nil
			} else if err == nil && n.K == store.Uint && n.N > 1<<63 {
				d := n.Unscaled()
				return constant(store.DecimalValue(d.Neg(d), 0)), nil
			}
		}
		t := v.typ
		if t.isInteger() {
			t = typ{kind: store.Int, length: t.digits(), notNull: t.notNull}
		} else if t.kind != store.Decimal {
			t = arithmeticType('-', typ{kind: store.Int, notNull: true}, v.typ)
		}
		return apply(t, true, []*expr{v}, func(a []store.Value) (store.Value, error) {
			if a[0].K == store.Uint {
				if a[0].N > 1<<63 {
					return store.Value{}, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "BIGINT", "expression")
				}
				return store.IntValue(-int64(a[0].N)), nil
			}
			return arithmetic('-', store.IntValue(0), a[0])
		}), nil
	}
	return nil, unsupported("this operator")
}

var arithmeticOps = map[opcode.Op]byte{
	opcode.Plus: '+', opcode.Minus: '-', opcode.Mul: '*', opcode.Div: '/', opcode.Mod: '%',
}

func (s *scope) binary(x *ast.BinaryOperationExpr) (*expr, error) {
	switch x.Op {
	case opcode.EQ, opcode.NE, opcode.LT, opcode.LE, opcode.GT, opcode.GE, opcode.NullEQ:
		if kind, found := isJSONKind(x.R); found {
			return s.isJSON(x, kind)
		}
		l, err := s.row(x.L)
		if err != nil {
			return nil, err
		}
		r, err := s.row(x.R)
		if err != nil {
			return nil, err
		}
		if len(l) != len(r) {
			return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(l))
		}
		for i := range l {
			if err := s.checkCompared(x.Op, l[i], r[i]); err != nil {
				return nil, err
			}
		}
		return compareRows(x.Op, l, r)
	}
	v, err := s.compileAll([]ast.ExprNode{x.L, x.R})
	if err != nil {
		return nil, err
	}
	if err := s.operands(x.Op, v); err != nil {
		return nil, err
	}
	switch x.Op {
	case opcode.LogicAnd:
		return and(v[0], v[1]), nil
	case opcode.LogicOr:
		return or(v[0], v[1]), nil
	case opcode.LogicXor:
		return predicate(v, false, func(a []store.Value) (store.Value, error) {
			return boolean(truth(a[0]) != truth(a[1])), nil
		}), nil
	case opcode.And, opcode.Or, opcode.Xor, opcode.LeftShift, opcode.RightShift:
		return s.bitOperation(x.Op, v), nil
	case opcode.IntDiv:
		t := typ{kind: store.Int}
		if v[0].isInteger() {
			t.length = v[0].digits()
		}
		if v[0].kind == store.Uint || v[1].kind == store.Uint {
			t.kind = store.Uint
		}
		return apply(t, true, v, func(a []store.Value) (store.Value, error) {
			d, err := integerDivision(a[0], a[1])
			if err == nil && d.IsNull() {
				err = errDivision
			}
			return d, err
		}), nil
	}
	if op, known := arithmeticOps[x.Op]; known {
		v[0], v[1] = numeric(v[0]), numeric(v[1])
		if op == '-' && s.session.modes.signed && v[0].isInteger() && v[1].isInteger() {
			return apply(typ{kind: store.Int, length: 21}, true, v, func(a []store.Value) (store.Value, error) {
				d := a[0].Unscaled()
				if d.Sub(d, a[1].Unscaled()); !d.IsInt64() {
					return store.Value{}, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "BIGINT", "expression")
				}
				return store.IntValue(d.Int64()), nil
			}), nil
		}
		return s.precise(op, binaryArithmetic(op, v[0], v[1])), nil
	}
	return nil, unsupported("the operator " + x.Op.String())
}

// precise gives a quotient as many more digits as div_precision_increment asks for.
func (s *scope) precise(op byte, e *expr) *expr {
	if more := s.increment() - 4; op == '/' && more != 0 && (e.kind == store.Decimal || e.scale > 0) {
		out := *e
		out.scale = min(e.scale+more, store.MaxDecimalScale)
		out.length = min(e.length+out.scale-e.scale, store.MaxDecimalDigits)
		e = &out
	}
	if s.session.compat == store.MySQL97 && op == '/' && e.kind == store.Decimal {
		return rounded(e)
	}
	return e
}

// rounded cuts a quotient to the digits it has as a result. Before MySQL 9, more of
// them took part in what was computed with it.
func rounded(e *expr) *expr {
	out := *e
	out.eval = func(x *env) (store.Value, error) {
		v, err := e.eval(x)
		if v.K == store.Decimal && int(v.Scale) > e.scale {
			v = v.Rescale(e.scale)
		}
		return v, err
	}
	return &out
}

// increment returns the value of div_precision_increment.
func (p *planner) increment() int {
	n, _ := p.session.number("div_precision_increment")
	if n != 4 {
		p.volatile = true
	}
	return int(n)
}

func binaryArithmetic(op byte, l, r *expr) *expr {
	return applyIn(arithmeticType(op, l.typ, r.typ), true, []*expr{l, r}, func(e *env, a []store.Value) (store.Value, error) {
		if e != nil && (l.isText() || r.isText() || l.kind == store.JSON || r.kind == store.JSON) {
			for i, x := range a {
				if err := e.numericOf(x, []*expr{l, r}[i]); err != nil {
					return store.Value{}, err
				}
			}
		}
		v, err := arithmetic(op, a[0], a[1])
		if err == nil && v.IsNull() && (op == '/' || op == '%') {
			err = errDivision
		}
		return v, err
	})
}

func equalRows(l, r []*expr) (*expr, error) { return compareRows(opcode.EQ, l, r) }

// compareRows compares rows by their first members, then the second and so on.
func compareRows(op opcode.Op, l, r []*expr) (*expr, error) {
	last := len(l) - 1
	e, err := comparison(op, l[last], r[last])
	for i := last - 1; i >= 0 && err == nil; i-- {
		var this, same *expr
		switch op {
		case opcode.EQ, opcode.NullEQ:
			if this, err = comparison(op, l[i], r[i]); err == nil {
				e = and(this, e)
			}
			continue
		case opcode.NE:
			if this, err = comparison(op, l[i], r[i]); err == nil {
				e = or(this, e)
			}
			continue
		}
		strict := map[opcode.Op]opcode.Op{opcode.LE: opcode.LT, opcode.GE: opcode.GT, opcode.LT: opcode.LT, opcode.GT: opcode.GT}[op]
		if this, err = comparison(strict, l[i], r[i]); err != nil {
			break
		}
		if same, err = comparison(opcode.EQ, l[i], r[i]); err == nil {
			e = or(this, and(same, e))
		}
	}
	return e, err
}

// row compiles an operand that may be a row or a subquery that returns one.
func (s *scope) row(n ast.ExprNode) ([]*expr, error) {
	switch x := n.(type) {
	case *ast.RowExpr:
		return s.compileAll(x.Values)
	case *ast.ParenthesesExpr:
		return s.row(x.Expr)
	case *ast.SubqueryExpr:
		return s.rowSubquery(x)
	}
	e, err := s.compile(n)
	return []*expr{e}, err
}

// rowOf returns the members of a row, or the single expression n.
func rowOf(n ast.ExprNode) []ast.ExprNode {
	switch x := n.(type) {
	case *ast.RowExpr:
		return x.Values
	case *ast.ParenthesesExpr:
		return rowOf(x.Expr)
	}
	return []ast.ExprNode{n}
}

// inList compiles the operands of IN (list).
func (s *scope) inList(x *ast.PatternInExpr) (left []*expr, list [][]*expr, err error) {
	if left, err = s.compileAll(rowOf(x.Expr)); err != nil {
		return nil, nil, err
	}
	for _, item := range x.List {
		r, err := s.compileAll(rowOf(item))
		if err != nil {
			return nil, nil, err
		}
		if len(r) != len(left) {
			return nil, nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(left))
		}
		list = append(list, r)
	}
	for i, l := range left {
		types := []typ{l.typ}
		for _, r := range list {
			types = append(types, r[i].typ)
		}
		if err := mergeable("in", types...); err != nil && len(list) > 1 {
			return nil, nil, err
		}
	}
	for _, r := range list {
		for i := range r {
			if err := s.checkCompared(opcode.EQ, left[i], r[i]); err != nil {
				return nil, nil, err
			}
		}
	}
	return left, list, nil
}

func inExpr(left []*expr, list [][]*expr, negate bool) (*expr, error) {
	any := &expr{typ: truthType, src: -1}
	tests := make([]*expr, len(list))
	if len(list) > 1 && left[0].json == extractedDoc { // which MariaDB does not look into here
		whole := *left[0]
		whole.json = asDocument
		left = slices.Clone(left)
		left[0] = &whole
	}
	if len(list) > 1 { // MySQL takes 20 for 2020 only in a list of one
		left = slices.Clone(left)
		for i, l := range left {
			if l.width == store.YearType && l.src >= 0 {
				number := *l
				number.src, left[i] = -1, &number
			}
		}
	}
	for i, r := range list {
		var err error
		if len(list) > 1 && left[0].isTime() {
			r = slices.Clone(r)
			for i, e := range r {
				listed := *e
				listed.listed, r[i] = true, &listed
			}
		}
		if tests[i], err = equalRows(left, r); err != nil {
			return nil, err
		}
		if left[0].isTime() {
			tests[i] = lenient(tests[i])
		}
		any.deps |= tests[i].deps
		any.notNull = any.notNull && tests[i].notNull
	}
	left0, fast, rest := byWeight(tests)
	any.eval = func(e *env) (store.Value, error) {
		null, tests := false, tests
		if fast != nil {
			v, err := left0.eval(e)
			switch {
			case err != nil:
				return v, err
			case v.IsNull():
				return store.Value{}, nil
			}
			if class, ok := listClass(v); ok && class == fast.class {
				var space [64]byte
				if fast.has[string(appendWeight(space[:0], v, false))] {
					return boolean(!negate), nil
				}
				tests = rest
			}
		}
		for _, t := range tests {
			v, err := t.eval(e)
			switch {
			case err != nil:
				return v, err
			case v.IsNull():
				null = true
			case v.N != 0:
				return boolean(!negate), nil
			}
		}
		if null {
			return store.Value{}, nil
		}
		return boolean(negate), nil
	}
	return any, nil
}

// valueList has the constants of an IN list by their weights, so that a value does not
// have to be compared with each of them.
type valueList struct {
	class valueClass
	has   map[string]bool
}

// valueClass is what two values have in common that are equal exactly if their weights are.
type valueClass struct {
	kind store.Kind
	coll store.Collation
}

func listClass(v store.Value) (valueClass, bool) {
	switch v.K {
	case store.Int, store.Uint:
		return valueClass{kind: store.Int}, true
	case store.String:
		return valueClass{v.K, v.Collation()}, true
	case store.Bytes:
		return valueClass{kind: v.K}, true
	}
	return valueClass{}, false
}

// fewListed is up to how many values it is as fast to compare with each.
const fewListed = 8

// byWeight returns the left side of the tests of an IN, the constants of a longer list that
// can be looked up, and the tests that remain. Without such constants, the list is nil.
func byWeight(tests []*expr) (left *expr, list *valueList, rest []*expr) {
	if len(tests) <= fewListed {
		return nil, nil, tests
	}
	for _, t := range tests {
		if t.sides == nil || t.sides[1].known == nil || left != nil && t.sides[0] != left {
			rest = append(rest, t)
			continue
		}
		v := *t.sides[1].known
		class, ok := listClass(v)
		if !ok || list != nil && class != list.class {
			rest = append(rest, t)
			continue
		}
		if list == nil {
			left, list = t.sides[0], &valueList{class: class, has: make(map[string]bool, len(tests))}
		}
		list.has[string(appendWeight(nil, v, false))] = true
	}
	return left, list, rest
}

// unwrapped makes IN ((SELECT ...)) the same as IN (SELECT ...).
func unwrapped(x *ast.PatternInExpr) {
	if x.Sel != nil || len(x.List) != 1 {
		return
	}
	n := x.List[0]
	for {
		switch in := n.(type) {
		case *ast.ParenthesesExpr:
			n = in.Expr
			continue
		case *ast.SubqueryExpr:
			x.Sel, x.List = in, nil
		}
		return
	}
}

func (s *scope) in(x *ast.PatternInExpr) (*expr, error) {
	unwrapped(x)
	if x.Sel != nil {
		return s.inSubquery(x)
	}
	left, list, err := s.inList(x)
	if err != nil {
		return nil, err
	}
	return inExpr(left, list, x.Not)
}

func (e *expr) isTruthOrNull() bool { return e.truth || e.kind == store.Null }

func (s *scope) caseExpr(x *ast.CaseExpr) (*expr, error) {
	var value *expr
	var err error
	if x.Value != nil {
		if value, err = s.compile(x.Value); err != nil {
			return nil, err
		}
		if value.json == extractedDoc { // which MariaDB does not look into here
			whole := *value
			whole.json, value = asDocument, &whole
		}
	}
	otherwise := constant(store.Value{})
	if x.ElseClause != nil {
		if otherwise, err = s.compile(x.ElseClause); err != nil {
			return nil, err
		}
	}
	type arm struct{ when, then *expr }
	var arms []arm
	var types []typ
	r := &expr{typ: otherwise.typ, src: -1, deps: otherwise.deps}
	for _, w := range x.WhenClauses {
		v, err := s.compileAll([]ast.ExprNode{w.Expr, w.Result})
		if err != nil {
			return nil, err
		}
		if value != nil {
			pair := []*expr{value, v[0]}
			if !v[0].truth {
				withoutJSON(pair, true)
			}
			if v[0], err = comparedAs("case..when", opcode.EQ, pair[0], pair[1]); err != nil {
				return nil, err
			}
		} else if v[0].kind == store.JSON {
			v[0] = choosing(v[0])
		}
		arms = append(arms, arm{v[0], v[1]})
		r.typ = merge(v[1].typ, r.typ)
		r.deps |= depsOf(v)
		types = append(types, v[1].typ)
	}
	if err := mergeable("case", append(types, otherwise.typ)...); err != nil {
		return nil, err
	}
	if r.isAddress() {
		otherwise = asAddress(r.kind, otherwise)
		for i := range arms {
			arms[i].then = asAddress(r.kind, arms[i].then)
		}
	}
	r.truth = s.session.maria() && otherwise.isTruthOrNull() && !slices.ContainsFunc(arms, func(a arm) bool { return !a.then.isTruthOrNull() })
	r.eval = func(e *env) (store.Value, error) {
		pick := otherwise
		for _, a := range arms {
			v, err := a.when.eval(e)
			if err != nil {
				return v, err
			}
			if !v.IsNull() && truth(v) {
				pick = a.then
				break
			}
		}
		v, err := pick.eval(e)
		return r.give(e, v), err
	}
	return r, nil
}

// variable reads @@system and @user variables at execution time.
func (s *scope) variable(x *ast.VariableExpr) (*expr, error) {
	if x.Value != nil {
		v, err := s.compile(x.Value)
		if err != nil {
			return nil, err
		}
		s.volatile = true
		return &expr{typ: v.typ, src: -1, deps: v.deps, eval: func(e *env) (store.Value, error) {
			val, err := v.eval(e)
			if err == nil {
				e.session.setUserVar(x.Name, val)
			}
			return val, err
		}}, nil
	}
	read := func(on *Session) (store.Value, error) {
		if !x.IsSystem {
			return on.userVar(x.Name), nil
		}
		return on.systemVar(strings.ToLower(x.Name), x.IsGlobal)
	}
	now, err := read(s.session)
	if err != nil {
		return nil, err
	}
	t := typeOf(now)
	t.notNull = t.notNull && x.IsSystem
	if s.volatile = true; !x.IsSystem {
		if t.firm = implicit; t.kind == store.Null {
			t.kind, t.length = store.String, 64
		}
	}
	return &expr{typ: t, src: -1, variable: !x.IsSystem, eval: func(e *env) (store.Value, error) { return read(e.session) }}, nil
}

func (s *scope) function(x *ast.FuncCallExpr) (*expr, error) {
	name := x.FnName.L
	if s.names != nil && s.session.modes.oracle {
		if slot, t := s.names.array(x.FnName.O); t != nil && x.Schema.O == "" {
			return s.element(x, slot, t)
		}
		if slot, t := s.names.array(x.Schema.O); t != nil {
			return s.arrayMethod(x.Schema.O, x.FnName.O, x.Args, slot, t)
		}
	}
	if x.FnName.O == outerMark {
		return nil, syntaxError(")")
	}
	if slices.Contains(typeSchemas, strings.ToUpper(x.Schema.O)) && isFunction(name) {
		own := *x
		if own.Schema = ast.NewCIStr(""); x.Schema.L == "oracle_schema" && oracleFunctions[name] != "" {
			own.FnName = ast.NewCIStr(oracleFunctions[name])
		}
		return s.function(&own)
	}
	if name == "old_value" && s.returns == "UPDATE" && x.Schema.O == "" {
		return s.oldValue(x)
	}
	if x.Schema.O == "" && len(x.Args) > 0 && (name == "nextval" || name == "lastval" || name == "setval" || name == setValue) {
		return s.sequenceCall(name, x)
	}
	if len(s.catalog.Schemas) > 0 && (x.Schema.O != "" || !isFunction(name) || fromMariaDB[name] || onlyInMariaDB(name)) {
		if e, err := s.storedFunction(x); e != nil || err != nil {
			return e, err
		}
	}
	if e, known, err := s.special(name, x); known {
		if err == nil {
			e = narrowed(name, nil, e)
		}
		return e, err
	}
	args, err := s.compileAll(x.Args)
	if err == nil {
		if s.session.maria() && name == "regexp_substr" {
			name = "regexp_substr of mariadb"
		}
		if s.session.maria() && strings.HasPrefix(name, "is_ipv4_") && len(args) == 1 && args[0].convertible(store.Inet6) {
			args[0] = asAddress(store.Inet6, args[0]) // MySQL takes only the bytes
		}
		args, err = addressArguments(name, args)
	}
	if err != nil {
		return nil, err
	}
	if n := len(args); name == "json_value" && x.Schema.O == "" && (n == 2 || n == 3) {
		text := ""
		if n == 3 {
			var found bool
			if args[2].known != nil {
				text, found = shownValue(args[2].known.S)
			}
			if !found {
				return nil, mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, x.FnName.O)
			}
		}
		if !s.session.maria() {
			return s.jsonValueCall(args, text)
		} else if n == 3 {
			return s.valueCast(x, text)
		}
	}
	count := func(low, high int) error {
		if len(args) < low || len(args) > high || oddPairs(name, len(args)) {
			return mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, x.FnName.O)
		}
		return nil
	}
	// digits returns the value of an optional literal argument.
	digits := func(i int) (int, error) {
		if len(args) <= i {
			return 0, nil
		}
		arg, sign := x.Args[i], 1
		if u, isUnary := arg.(*ast.UnaryOperationExpr); isUnary && u.Op == opcode.Minus {
			arg, sign = u.V, -1
		}
		if v, isValue := arg.(*driver.ValueExpr); isValue && v.Kind() == driver.KindInt64 {
			return int(min(v.GetInt64(), 1000)) * sign, nil
		} else if isValue && v.Kind() == driver.KindUint64 {
			return 1000 * sign, nil
		}
		return 0, errNotConstant
	}
	info := func(t typ, f func(*Session) store.Value) (*expr, error) {
		return &expr{typ: t, src: -1, eval: func(e *env) (store.Value, error) { return f(e.session), nil }}, count(0, 0)
	}
	textType := typ{kind: store.String, length: 64, notNull: true}
	switch name {
	case "version":
		return info(textType, func(s *Session) store.Value { return store.StringValue(VersionOf(s.compat)) })
	case "database", "schema":
		t := textType
		t.notNull = false
		return info(t, func(s *Session) store.Value {
			if s.schema == "" {
				return store.Value{}
			}
			return store.StringValue(s.schema)
		})
	case "user", "session_user", "system_user":
		return info(textType, func(s *Session) store.Value { return store.StringValue(s.login.User + "@" + s.login.Host) })
	case "current_user":
		name := func(s *Session) store.AccountName { return s.acting.name }
		if s.access != nil { // of the definer of a view
			name = func(*Session) store.AccountName { return s.access.name }
		}
		return info(textType, func(s *Session) store.Value { return store.StringValue(name(s).String()) })
	case "current_role":
		return info(textType, func(s *Session) store.Value { return store.StringValue(s.currentRoles()) })
	case "connection_id":
		return info(typ{kind: store.Uint, notNull: true}, func(s *Session) store.Value {
			return store.UintValue(s.id())
		})
	case "last_insert_id":
		if len(args) == 1 { // LAST_INSERT_ID(x) remembers x
			return &expr{typ: typ{kind: store.Uint}, src: -1, deps: args[0].deps, eval: func(e *env) (store.Value, error) {
				v, err := args[0].eval(e)
				if err == nil && !v.IsNull() {
					v = store.UintValue(bits(v))
					e.session.lastInsertID, e.newInsertID = v.N, v.N
				}
				return v, err
			}}, nil
		}
		return info(typ{kind: store.Uint, notNull: true}, func(s *Session) store.Value { return store.UintValue(s.lastInsertID) })
	case "found_rows":
		return info(typ{kind: store.Int, notNull: true}, func(s *Session) store.Value { return store.IntValue(int64(s.foundRows)) })
	case "row_count":
		return info(typ{kind: store.Int, notNull: true}, func(s *Session) store.Value { return store.IntValue(s.rowCount) })

	case "now", "current_timestamp", "localtime", "localtimestamp", "utc_timestamp":
		scale, err := digits(0)
		if err != nil || scale < 0 || scale > 6 || len(args) > 1 {
			return nil, unsupported("these arguments of " + x.FnName.O + "()")
		}
		if name == "utc_timestamp" {
			return &expr{typ: typ{kind: store.Datetime, scale: scale, notNull: true}, src: -1, eval: func(e *env) (store.Value, error) {
				return store.DatetimeValue(e.now.UTC(), scale), nil
			}}, nil
		}
		return currentTimestamp(scale), nil

	case "coalesce", "ifnull":
		low, high := 1, math.MaxInt
		if name == "ifnull" {
			low, high = 2, 2
		}
		if err := count(low, high); err != nil {
			return nil, err
		}
		r := &expr{src: -1, deps: depsOf(args), typ: args[0].typ}
		notNull := false
		for _, a := range args {
			r.typ = merge(r.typ, a.typ)
			notNull = notNull || a.notNull
		}
		r.truth = r.truth || s.session.maria() && !slices.ContainsFunc(args, func(a *expr) bool { return !a.truth })
		if r.notNull = notNull; name == "ifnull" && r.isInteger() && r.width == "" {
			r.width = store.BigInt
		}
		r.eval = func(e *env) (store.Value, error) {
			for _, a := range args {
				if v, err := a.eval(e); err != nil || !v.IsNull() {
					return r.give(e, v), err
				}
			}
			return store.Value{}, nil
		}
		return r, nil
	case "if":
		if err := count(3, 3); err != nil {
			return nil, err
		}
		t := merge(args[1].typ, args[2].typ)
		t.truth = t.truth || s.session.maria() && args[1].truth && args[2].truth
		args[0] = choosing(args[0])
		return &expr{typ: t, src: -1, deps: depsOf(args), eval: func(e *env) (store.Value, error) {
			v, err := args[0].eval(e)
			if err != nil {
				return v, err
			}
			pick := args[2]
			if !v.IsNull() && truth(v) {
				pick = args[1]
			}
			v, err = pick.eval(e)
			return t.give(e, v), err
		}}, nil
	case "nullif":
		if err := count(2, 2); err != nil {
			return nil, err
		}
		if _, _, err := aligned("nullif", args[0], args[1]); err != nil {
			return nil, err
		}
		coll, _, _ := mixed(args[0].typ, args[1].typ)
		t := args[0].typ
		t.notNull, t.truth = false, t.truth && s.session.maria()
		if t.json == extractedDoc {
			equal, err := comparison(opcode.EQ, args[0], args[1])
			if err != nil {
				return nil, err
			}
			return apply(t, false, []*expr{args[0], equal}, func(a []store.Value) (store.Value, error) {
				if a[1].N == 1 {
					return store.Value{}, nil
				}
				return a[0], nil
			}), nil
		}
		return apply(t, false, args, func(a []store.Value) (store.Value, error) {
			if a[0].IsNull() || a[1].IsNull() {
				return a[0], nil
			}
			if y := a[1]; a[0].K == store.String && y.K == store.String {
				a[0], a[1] = a[0].Collated(coll), y.Collated(coll)
			}
			if c, err := compare(a[0], a[1]); err != nil || c == 0 {
				return store.Value{}, err
			}
			return a[0], nil
		}), nil

	case "abs":
		if err := count(1, 1); err != nil {
			return nil, err
		}
		t := args[0].typ
		if t.truth, t.fill = false, 0; !t.isInteger() && t.kind != store.Decimal && t.kind != store.Float {
			if t = arithmeticType('+', t, typ{kind: store.Int, notNull: true}); t.kind != store.Decimal {
				t.scale = 0
			}
		}
		return apply(t, true, args, func(a []store.Value) (store.Value, error) {
			v := toNumber(a[0])
			if v.Float() >= 0 {
				return v, nil
			}
			return arithmetic('-', store.IntValue(0), v)
		}), nil
	case "pow", "power":
		if err := count(2, 2); err != nil {
			return nil, err
		}
		return apply(typ{kind: store.Float}, true, args, func(a []store.Value) (store.Value, error) {
			f := math.Pow(a[0].Float(), a[1].Float())
			if math.IsInf(f, 0) || math.IsNaN(f) {
				return store.Value{}, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "DOUBLE", "pow()")
			}
			return store.FloatValue(f), nil
		}), nil
	case "mod":
		if err := count(2, 2); err != nil {
			return nil, err
		}
		return binaryArithmetic('%', args[0], args[1]), nil
	case "round", "truncate", "floor", "ceil", "ceiling":
		low, high := 1, 1
		switch name {
		case "round":
			high = 2
		case "truncate":
			low, high = 2, 2
		}
		if err := count(low, high); err != nil {
			return nil, err
		}
		places, err := digits(1)
		if err != nil {
			return rounding(name, args[0], 0, args[1])
		}
		return rounding(name, args[0], places, nil)

	case "concat":
		if err := count(1, math.MaxInt); err != nil {
			return nil, err
		}
		t := textOf(args)
		t.notNull = true
		for _, a := range args {
			t.length += a.chars()
			t.notNull = t.notNull && a.notNull
		}
		t = s.connected(&expr{typ: t}, args).typ
		joined := apply(t, true, args, func(a []store.Value) (store.Value, error) {
			var b strings.Builder
			for _, v := range a {
				b.WriteString(v.String())
			}
			return store.StringValue(b.String()), nil
		})
		joined.called = name
		return joined, nil
	case "length", "octet_length", "char_length", "character_length":
		if err := count(1, 1); err != nil {
			return nil, err
		}
		return narrowed(name, args, counting(args, func(a []store.Value) (store.Value, error) {
			if strings.HasPrefix(name, "char") && a[0].K != store.Bytes {
				return store.IntValue(int64(utf8.RuneCountInString(a[0].String()))), nil
			}
			return store.IntValue(int64(len(a[0].String()))), nil
		})), nil
	}
	if n, known := scriptFunctions[name]; known {
		if err := count(n[0], n[1]); err != nil {
			return nil, err
		}
		s.calls = true // one after the other
		t := typ{kind: store.String, coll: store.IgnoreCase, length: math.MaxUint32 / 4}
		if strings.HasPrefix(name, "js_clear") {
			t = typ{kind: store.Int}
		}
		return nameLock(t, args, func(e *env, a []store.Value) (store.Value, error) { return e.session.evaluateScriptFunction(name, a) }), nil
	}
	if _, locks := nameLockFunctions[name]; locks {
		s.calls = true // one after the other
	}
	if f, known := mariaJSON[name]; known && s.session.maria() {
		if err := count(f.low, f.high); err != nil {
			return nil, err
		}
		e := f.compile(args)
		if e.called == "" {
			e.called = name
		}
		if e.kind != store.String || e.coll == store.BinaryPad || slices.ContainsFunc(args, func(a *expr) bool { return a.comparesAsText() }) {
			return e, nil
		}
		return recollated(e, s.session.text), nil
	}
	if f, known := functions[name]; known {
		if err := count(f.low, f.high); err != nil {
			return nil, err
		}
		e := f.compile(args)
		if e.called == "" && e.known == nil && !slices.Contains(args, e) {
			e.called = name
		}
		if name == "sleep" && (s.clause == "where clause" || s.clause == "on clause") {
			e.deps |= perRow
			s.calls = true
		}
		return s.connected(narrowed(name, args, e), args), nil
	}
	if native(name) {
		return nil, unsupported("the function " + x.FnName.O + "()")
	}
	if s.schema == "" && s.session.maria() {
		return nil, mysql.NewError(mysql.ER_SP_DOES_NOT_EXIST, "FUNCTION "+x.FnName.O+" does not exist")
	}
	if s.schema == "" {
		return nil, mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
	}
	if tooLong(x.FnName.O) {
		return nil, mysql.NewDefaultError(mysql.ER_TOO_LONG_IDENT, x.FnName.O)
	}
	return nil, mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, store.Function, s.schema+"."+x.FnName.O)
}

var errNotConstant = errors.New("not a constant")

// rounding compiles ROUND, TRUNCATE, FLOOR and CEILING. digits is set if the
// number of places is not a constant.
func rounding(name string, x *expr, places int, digits *expr) (*expr, error) {
	t := x.typ
	if t.truth, t.fill = false, 0; !t.isInteger() && t.kind != store.Decimal && t.kind != store.Float {
		t = arithmeticType('+', t, typ{kind: store.Int, notNull: true})
	}
	if t.isInteger() && t.width != "" {
		t.width = store.BigInt
	}
	places = max(min(places, store.MaxDecimalScale), -store.MaxDecimalDigits)
	if t.kind == store.Decimal {
		if digits != nil {
		} else if name == "round" || name == "truncate" {
			if scale := min(t.scale, max(places, 0)); scale < t.scale {
				if t.length -= t.scale - scale; name == "round" {
					t.length++
				}
				t.scale = scale
			}
		} else {
			t = typ{kind: store.Int, notNull: t.notNull}
			if x.length-x.scale > 17 {
				t = typ{kind: store.Decimal, length: x.length, notNull: t.notNull}
			}
		}
	}
	if t.kind == store.Float && digits == nil && (name == "round" || name == "truncate") {
		if t.scale = 0; x.kind == store.Float {
			t.scale = min(max(places, 0), x.scale)
		}
	}
	args := []*expr{x}
	if digits != nil {
		args = append(args, digits)
	}
	return apply(t, true, args, func(a []store.Value) (store.Value, error) {
		v := toNumber(a[0])
		places := places
		if digits != nil {
			if n := toNumber(a[1]); n.K == store.Uint && n.N > 1000 {
				places = store.MaxDecimalScale
			} else {
				places = int(max(min(whole(n), store.MaxDecimalScale), -store.MaxDecimalDigits))
			}
			if t.kind == store.Decimal {
				d, _ := v.ToDecimal()
				return roundDecimal(d, places, name == "round").Rescale(t.scale), nil
			}
		}
		switch {
		case v.IsInteger() && places >= 0:
		case v.K == store.Float:
			f := v.Float()
			switch name {
			case "floor":
				f = math.Floor(f)
			case "round":
				unit := math.Pow(10, float64(places))
				if r := math.RoundToEven(f*unit) / unit; !math.IsInf(r, 0) && !math.IsNaN(r) {
					f = r
				}
			case "truncate":
				unit := math.Pow(10, float64(places))
				if r := math.Trunc(f*unit) / unit; !math.IsInf(r, 0) && !math.IsNaN(r) {
					f = r
				}
			default:
				f = math.Ceil(f)
			}
			v = store.FloatValue(f)
		case name == "round" || name == "truncate":
			d, _ := v.ToDecimal()
			v = roundDecimal(d, places, name == "round")
		default:
			whole, exact := floorDecimal(v, 0)
			if !exact && name != "floor" {
				whole = store.AddDecimal(whole, store.Value{K: store.Decimal, N: 1}, false)
			}
			v = whole
		}
		return t.coerce(v), nil
	}), nil
}

// connected gives a text that is made of anything but texts the collation of
// the connection.
func (s *scope) connected(e *expr, args []*expr) *expr {
	if e.kind != store.String || e.firm != pliable || e.coll == s.session.text || e.coll.ByCode() || slices.ContainsFunc(args, func(a *expr) bool { return a.comparesAsText() }) {
		return e
	}
	return recollated(e, s.session.text)
}

// oddPairs tells whether one of the arguments that belong together in twos is missing.
func oddPairs(name string, n int) bool {
	switch name {
	case "json_object":
		return n%2 != 0
	case "json_set", "json_insert", "json_replace", "json_array_append", "json_array_insert":
		return n%2 == 0
	}
	return false
}

// inProgram is for what reads the variables of a stored program. There are none while the
// program is parsed and the optimizer tries its conditions on sampled rows.
func inProgram(eval func(*env) (store.Value, error)) func(*env) (store.Value, error) {
	return func(e *env) (store.Value, error) {
		if e.frame == nil {
			return store.Value{}, errTrial
		}
		return eval(e)
	}
}
