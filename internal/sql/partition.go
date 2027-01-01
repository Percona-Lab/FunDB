package sql

import (
	"cmp"
	"encoding/hex"
	"errors"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has the definitions of partitions: PARTITION BY with the checks of MySQL, and
// how definitions are shown. See partitionalter.go for changing them, prune.go for how
// queries find the partitions they need, and internal/store/partition.go for the rest.

func init() { store.PartitionFunction = partitionFunction }

// partitionFunction compiles the expression of a division. It works in the time zone in
// which timestamps are stored, and does not depend on the session.
func partitionFunction(t *store.Table, text string) (func(store.Row) (store.Value, error), []int, error) {
	if c := t.Column(strings.Trim(text, "`")); c >= 0 && t.Columns[c].Type.IsInteger() {
		return func(row store.Row) (store.Value, error) { return row[c], nil }, []int{c}, nil
	}
	n, err := parseExpression(text)
	if err != nil {
		return nil, nil, err
	}
	none := &Session{modes: &modes{}, global: &Settings{}}
	s := &scope{planner: &planner{session: none, catalog: &store.Catalog{}}, block: rowBlock(t.Name, t.Columns), clause: "partition function"}
	e, err := s.compile(n)
	if err != nil {
		return nil, nil, err
	}
	names := &columnNames{}
	n.Accept(names)
	var cols []int
	for _, name := range names.names {
		if c := t.Column(name); !slices.Contains(cols, c) {
			cols = append(cols, c)
		}
	}
	x := none.execution(nil, nil)
	return func(row store.Row) (store.Value, error) {
		v, err := e.eval(&env{execution: x, rows: []store.Row{row}})
		if err != nil || v.IsNull() || v.IsInteger() {
			return v, err
		}
		d, ok := v.ToDecimal()
		if !ok || d.S != "" {
			return v, errors.New("the partitioning function has no integer as its result")
		}
		d, _ = floorDecimal(d, 0)
		return store.IntValue(d.Int()), nil
	}, cols, nil
}

var (
	errPartitionConstant = "Constant, random or timezone-dependent expressions in (sub)partitioning function are not allowed"
	errPartitionType     = func() error { return mysql.NewError(1654, "Partition column values of incorrect type") }
	errPartitionLists    = func() error { return mysql.NewError(1653, "Inconsistency in usage of column lists for partitioning") }
	errNotPartitioned    = func() error {
		return mysql.NewError(1505, "Partition management on a not partitioned table is not possible")
	}
	errManyPartitions = func() error {
		return mysql.NewError(1499, "Too many partitions (including subpartitions) were defined")
	}
	errPartitionList = func(verb string) error { return mysql.NewError(1507, "Error in list of partitions to "+verb) }
)

// partitioned returns what PARTITION BY defines for d. engine is the storage engine that the
// table itself has by name, and text is the statement.
func (s *Session) partitioned(x *ast.PartitionOptions, d *design, engine, text string) (*store.Partitioning, error) {
	switch {
	case x.Tp == ast.PartitionTypeSystemTime:
		return nil, unsupported("PARTITION BY SYSTEM_TIME")
	case x.Interval != nil, x.Limit > 0, x.UpdateIndexes != nil:
		return nil, unsupported("this form of PARTITION BY")
	}
	by, err := s.division(&x.PartitionMethod, d)
	if err != nil {
		return nil, err
	}
	p := &store.Partitioning{By: *by}
	subs := 0
	if x.Sub != nil {
		if by.Method != store.ByRange && by.Method != store.ByList {
			return nil, mysql.NewError(1500, "It is only possible to mix RANGE/LIST partitioning with HASH/KEY partitioning for subpartitioning")
		}
		if x.Sub.Tp == ast.PartitionTypeKey && len(x.Sub.ColumnNames) == 0 {
			return nil, syntaxError(") SUBPARTITIONS")
		}
		if p.Sub, err = s.division(x.Sub, d); err != nil {
			return nil, err
		}
		subs = max(int(min(x.Sub.Num, 1<<20)), 1)
		p.Sub.Counted, p.Sub.Named = x.Sub.Num > 0, false
	}
	number := int(min(x.Num, 1<<20))
	if len(x.Definitions) > 0 {
		number = len(x.Definitions)
	}
	if number*max(subs, 1) > store.MaxPartitions {
		return nil, errManyPartitions()
	}
	if len(x.Definitions) == 0 {
		p.By.Counted = x.Num != 1 || onePartition.MatchString(text)
		p.Parts = numberedPart(0, number)
		return p, nil
	}
	p.By.Named = true
	if p.Parts, err = s.partitions(x.Definitions, p, d, subs, mysql.NewError(mysql.ER_PARSE_ERROR, wrongSubpartitions)); err != nil {
		return nil, err
	}
	if err := checkEngines(x.Definitions, engine, s.maria()); err != nil {
		return nil, err
	}
	return p, checkPartitionNames(p)
}

func numberedPart(from, n int) (out []*store.Partition) {
	for i := range n {
		out = append(out, &store.Partition{Name: "p" + itoa(from+i)})
	}
	return out
}

// onePartition tells PARTITIONS 1 from the default, which is the same for the parser.
var onePartition = regexp.MustCompile(`(?i)\bpartitions\s+0*1\b`)

// division returns how one level of PARTITION BY divides rows.
func (s *Session) division(m *ast.PartitionMethod, d *design) (*store.Division, error) {
	by := &store.Division{Linear: m.Linear}
	switch m.Tp {
	case ast.PartitionTypeRange:
		by.Method = store.ByRange
	case ast.PartitionTypeList:
		by.Method = store.ByList
	case ast.PartitionTypeHash:
		by.Method = store.ByHash
	case ast.PartitionTypeKey:
		by.Method, by.MariaDB = store.ByKey, s.maria()
		if m.KeyAlgorithm != nil {
			by.Algorithm = int(m.KeyAlgorithm.Type)
		}
	default:
		return nil, unsupported("this kind of partitioning")
	}
	if m.Expr != nil {
		if err := partitionable(m.Expr, d, s.maria()); err != nil {
			return nil, err
		}
		inner := m.Expr
		for p, is := inner.(*ast.ParenthesesExpr); is; p, is = inner.(*ast.ParenthesesExpr) {
			inner = p.Expr
		}
		if c, isColumn := inner.(*ast.ColumnNameExpr); isColumn {
			by.Expr = quoteName(d.find(c.Name.Name.O).Name)
		} else {
			by.Expr = expressionText(m.Expr)
			if utf8.RuneCountInString(by.Expr) > 2048 {
				return nil, mysql.NewError(3622, "Partitioning expression is too long.")
			}
		}
		return by, nil
	}
	for _, n := range m.ColumnNames {
		c := d.find(n.Name.O)
		if c == nil {
			return nil, errPartitionField()
		}
		if slices.Contains(by.Columns, c.Name) {
			return nil, mysql.NewError(1652, "Duplicate partition field name '"+c.Name+"'")
		}
		by.Columns = append(by.Columns, c.Name)
	}
	return by, nil
}

func errPartitionField() error {
	return mysql.NewError(1488, "Field in list of fields for partition function not found in table")
}

// The functions that MySQL allows for partitioning, with the type of their arguments: a
// 'd'ate, a 't'ime, a time'z'one dependent one, an 'i'nteger, or any 'n'umber.
var partitionFunctions = map[string]byte{
	"to_days": 'd', "to_seconds": 'd', "day": 'd', "dayofmonth": 'd', "dayofweek": 'd', "dayofyear": 'd', "weekday": 'd', "yearweek": 'd',
	"quarter": 'd', "from_days": 'i', "month": 'd', "year": 'd', "datediff": 'd', "hour": 't', "minute": 't', "second": 't', "microsecond": 't', "time_to_sec": 't',
	"unix_timestamp": 'z', "abs": 'n', "floor": 'n', "ceiling": 'n', "ceil": 'n', "mod": 'n', "extract": 'e',
}

// partitionVisitor finds what is not allowed in the expression of a division or, with
// constant, in a VALUES clause.
type partitionVisitor struct {
	constant bool
	maria    bool
	d        *design
	alone    bool // the expression is only a column
	columns  int
	err      error
}

func (v *partitionVisitor) Enter(n ast.Node) (ast.Node, bool) {
	fail := func(err error) (ast.Node, bool) {
		v.err = cmp.Or(v.err, err)
		return n, true
	}
	varying := func() (ast.Node, bool) {
		return fail(mysql.NewError(mysql.ER_PARSE_ERROR, errPartitionConstant))
	}
	switch x := n.(type) {
	case *ast.VariableExpr:
		return varying()
	case *ast.SubqueryExpr, *ast.ExistsSubqueryExpr, *ast.PatternInExpr, *ast.BetweenExpr, *ast.PatternLikeOrIlikeExpr, *ast.PatternRegexpExpr, *ast.IsNullExpr, *ast.IsTruthExpr:
		if !v.constant {
			return fail(syntaxError(""))
		}
	case *ast.ColumnNameExpr:
		c := v.d.find(x.Name.Name.O)
		if v.columns++; c == nil || v.constant || x.Name.Table.O != "" && !strings.EqualFold(x.Name.Table.O, v.d.name) {
			return fail(v.unknown(x.Name.OrigColName()))
		}
		if c.Type == store.TimestampType && !v.alone {
			return fail(mysql.NewError(1486, errPartitionConstant))
		}
	case *ast.BinaryOperationExpr:
		switch x.Op {
		case opcode.Plus, opcode.Minus, opcode.Mul, opcode.IntDiv, opcode.Mod:
		case opcode.Div, opcode.And, opcode.Or, opcode.Xor, opcode.LeftShift, opcode.RightShift:
			if !v.constant {
				return fail(errPartitionFunction())
			}
		default:
			if !v.constant {
				return fail(syntaxError(""))
			}
		}
	case *ast.UnaryOperationExpr:
		if x.Op != opcode.Minus && x.Op != opcode.Plus && !v.constant {
			return fail(errPartitionFunction())
		}
	case *ast.CaseExpr, *ast.FuncCastExpr, *ast.AggregateFuncExpr, *ast.WindowFuncExpr:
		if !v.constant {
			return fail(errPartitionFunction())
		}
	case *ast.DefaultExpr:
		return fail(mysql.NewError(1486, errPartitionConstant))
	case *ast.FuncCallExpr:
		name := x.FnName.L
		plain := cmp.Or(otherNames[name], name)
		if name == "convert_tz" && !v.constant {
			return fail(errPartitionFunction())
		}
		if x.Schema.O != "" || !isFunction(name) && !native(name) || slices.Contains(unstable, plain) && !(name == "unix_timestamp" && len(x.Args) > 0) ||
			slices.Contains(neverStored, plain) || plain == "sysdate" || plain == "random_bytes" {
			return varying()
		}
		if v.constant {
			break
		}
		kind, allowed := partitionFunctions[name]
		if !allowed {
			return fail(errPartitionFunction())
		}
		if kind == 'e' {
			kind = 'd'
			if u, is := x.Args[0].(*ast.TimeUnitExpr); is {
				switch u.Unit {
				case ast.TimeUnitWeek:
					kind = 0
				case ast.TimeUnitYear, ast.TimeUnitQuarter, ast.TimeUnitMonth, ast.TimeUnitDay, ast.TimeUnitYearMonth:
				case ast.TimeUnitDayHour, ast.TimeUnitDayMinute, ast.TimeUnitDaySecond, ast.TimeUnitDayMicrosecond:
					kind = 'b'
				default:
					kind = 't'
				}
			}
		}
		for _, a := range x.Args {
			c, isColumn := a.(*ast.ColumnNameExpr)
			if _, isUnit := a.(*ast.TimeUnitExpr); isUnit || kind == 'n' {
				continue
			}
			if !isColumn {
				inner := &partitionVisitor{d: v.d, maria: v.maria}
				a.Accept(inner)
				var e *mysql.MyError
				if errors.As(inner.err, &e) && (e.Code == mysql.ER_PARSE_ERROR || e.Code == 1564) {
					return fail(inner.err)
				}
				return fail(mysql.NewError(1486, errPartitionConstant))
			}
			col := v.d.find(c.Name.Name.O)
			if col == nil {
				return fail(v.unknown(c.Name.Name.O))
			}
			ok := false
			switch kind {
			case 'd':
				ok = col.Type == store.DateType || col.Type == store.DatetimeType
			case 't':
				ok = col.Type == store.TimeType || col.Type == store.DatetimeType
			case 'b':
				ok = col.Type == store.DatetimeType
			case 'z':
				ok = col.Type == store.TimestampType
			case 'i':
				ok = !col.Type.IsTime() && col.Type != store.TimeType
			}
			if !ok {
				return fail(mysql.NewError(1486, errPartitionConstant))
			}
		}
		if kind == 'z' {
			v.columns += len(x.Args)
			return n, true
		}
	}
	return n, false
}

func (v *partitionVisitor) Leave(n ast.Node) (ast.Node, bool) { return n, v.err == nil }

func (v *partitionVisitor) unknown(name string) error {
	return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, name, map[bool]string{true: "PARTITION BY", false: "partition function"}[v.maria])
}

func errPartitionFunction() error {
	return mysql.NewError(1564, "This partition function is not allowed")
}

// partitionable checks the expression of RANGE, LIST or HASH.
func partitionable(n ast.ExprNode, d *design, maria bool) error {
	v := &partitionVisitor{d: d, maria: maria, alone: isColumnName(n)}
	n.Accept(v)
	if v.err == nil && v.columns == 0 {
		return mysql.NewError(1486, errPartitionConstant)
	}
	return v.err
}

// partitions returns the partitions that a statement defines for p, each with subs
// subpartitions. wrong is the error for another number of them.
func (s *Session) partitions(list []*ast.PartitionDefinition, p *store.Partitioning, d *design, subs int, wrong error) (out []*store.Partition, err error) {
	for _, x := range list {
		part := &store.Partition{Name: x.Name.O}
		if err := s.partitionOptions(part, x.Options, subs > 0); err != nil {
			return nil, err
		}
		if err := s.partitionValues(part, x.Clause, p, d); err != nil {
			return nil, err
		}
		if p.Sub == nil && len(x.Sub) > 0 {
			return nil, mysql.NewError(1500, "It is only possible to mix RANGE/LIST partitioning with HASH/KEY partitioning for subpartitioning")
		}
		if len(x.Sub) > 0 && len(x.Sub) != subs {
			return nil, wrong
		}
		for i := range subs {
			sub := &store.Partition{Name: part.Name + "sp" + itoa(i), Comment: part.Comment}
			if len(x.Sub) > 0 {
				p.Sub.Named = true
				sub.Name = x.Sub[i].Name.O
				if err := s.partitionOptions(sub, x.Sub[i].Options, false); err != nil {
					return nil, err
				}
			}
			part.Sub = append(part.Sub, sub)
		}
		out = append(out, part)
	}
	return out, nil
}

const wrongSubpartitions = "Wrong number of subpartitions defined, mismatch with previous setting"

func (s *Session) partitionOptions(p *store.Partition, options []*ast.TableOption, divided bool) error {
	for _, o := range options {
		switch o.Tp {
		case ast.TableOptionComment:
			if p.Comment = o.StrValue; len([]rune(p.Comment)) > 1024 && !divided {
				return mysql.NewError(1793, "Comment for table partition '"+p.Name+"' is too long (max = 1024)")
			}
		case ast.TableOptionMaxRows:
			p.MaxRows = o.UintValue
		case ast.TableOptionMinRows:
			p.MinRows = o.UintValue
		case ast.TableOptionEngine:
			if !knownEngine(o.StrValue) && !strings.Contains(s.modes.text, "NO_ENGINE_SUBSTITUTION") {
				s.note("Warning", mysql.ER_UNKNOWN_STORAGE_ENGINE, "Unknown storage engine '"+o.StrValue+"'")
			} else if !knownEngine(o.StrValue) {
				return mysql.NewDefaultError(mysql.ER_UNKNOWN_STORAGE_ENGINE, o.StrValue)
			}
		}
	}
	return nil
}

// checkEngines checks that all partitions have the same storage engine, or none. All
// engines are the same here, but those of MySQL are not.
func checkEngines(list []*ast.PartitionDefinition, table string, maria bool) error {
	engine := func(options []*ast.TableOption, table string) string {
		for _, o := range options {
			if o.Tp == ast.TableOptionEngine && knownEngine(o.StrValue) {
				return strings.ToLower(o.StrValue)
			}
		}
		return table
	}
	seen := map[string]bool{}
	if table != "" {
		seen[table] = true
	}
	for _, x := range list {
		own := engine(x.Options, table)
		if len(x.Sub) == 0 {
			seen[own] = true
		}
		for _, sub := range x.Sub {
			seen[cmp.Or(engine(sub.Options, ""), own)] = true
		}
	}
	if len(seen) > 1 {
		product := "MySQL"
		if maria {
			product = "MariaDB"
		}
		return mysql.NewError(1497, "The mix of handlers in the partitions is not allowed in this version of "+product)
	}
	return nil
}

// partitionValues reads the VALUES clause of a partition.
func (s *Session) partitionValues(part *store.Partition, clause ast.PartitionDefinitionClause, p *store.Partitioning, d *design) error {
	wanted := map[string]string{store.ByRange: "LESS THAN", store.ByList: "IN"}[p.By.Method]
	wrong := func(method, values string) error {
		return mysql.NewError(1480, "Only "+method+" PARTITIONING can use VALUES "+values+" in partition definition")
	}
	columns := len(p.By.Columns)
	one := func(n ast.ExprNode, i int) (store.Value, string, error) { return s.partitionConstant(n, part, p, d, i) }
	var shown []string
	other := false // way to write it
	note := func(v store.Value, text string) {
		plain := partitionValueText(v, false)
		shown = append(shown, cmp.Or(text, plain))
		other = other || text != "" && text != plain
	}
	switch x := clause.(type) {
	case *ast.PartitionDefinitionClauseLessThan:
		if p.By.Method != store.ByRange {
			return wrong(store.ByRange, "LESS THAN")
		}
		if columns == 0 && len(x.Exprs) > 1 {
			return mysql.NewError(1657, "Cannot have more than one value for this type of RANGE partitioning")
		}
		if columns > 0 && len(x.Exprs) != columns {
			return errPartitionLists()
		}
		for i, n := range x.Exprs {
			if _, isMax := n.(*ast.MaxValueExpr); isMax {
				part.Below = append(part.Below, store.Limit{Max: true})
				shown = append(shown, "MAXVALUE")
				continue
			}
			v, text, err := one(n, i)
			if err != nil {
				return err
			}
			if v.IsNull() {
				return mysql.NewError(1566, "Not allowed to use NULL value in VALUES LESS THAN")
			}
			part.Below = append(part.Below, store.Limit{Value: v})
			note(v, text)
		}
	case *ast.PartitionDefinitionClauseIn:
		if p.By.Method != store.ByList {
			return wrong(store.ByList, "IN")
		}
		if isDefaultList(x) {
			if !s.maria() {
				return syntaxError("DEFAULT")
			}
			part.Rest = true
			return nil
		}
		for _, list := range x.Values {
			if columns == 0 && len(list) != 1 {
				return mysql.NewError(1658, "Row expressions in VALUES IN only allowed for multi-field column partitioning")
			}
			if columns > 0 && len(list) != columns {
				return errPartitionLists()
			}
			vals := make([]store.Value, len(list))
			from := len(shown)
			for i, n := range list {
				if _, nested := n.(*ast.ParenthesesExpr); nested && columns == 1 {
					return syntaxError("")
				}
				v, text, err := one(n, i)
				if err != nil {
					return err
				}
				vals[i] = v
				note(v, text)
			}
			if columns > 1 {
				shown = append(shown[:from], "("+strings.Join(shown[from:], ",")+")")
			}
			if columns == 0 && vals[0].IsNull() {
				part.In = slices.Insert(part.In, 0, vals)
			} else {
				part.In = append(part.In, vals)
			}
		}
	default:
		if wanted != "" {
			return mysql.NewError(1479, "Syntax error: "+p.By.Method+" PARTITIONING requires definition of VALUES "+wanted+" for each partition")
		}
	}
	if other {
		part.Shown = strings.Join(shown, ",")
	}
	return nil
}

func isDefaultList(x *ast.PartitionDefinitionClauseIn) bool {
	if len(x.Values) == 0 {
		return true
	}
	if len(x.Values) == 1 && len(x.Values[0]) == 1 {
		_, is := x.Values[0][0].(*ast.DefaultExpr)
		return is
	}
	return false
}

// partitionConstant evaluates a value in the definition of a partition: the i-th of a list,
// or one for an expression. text is how it was written, if that matters.
func (s *Session) partitionConstant(n ast.ExprNode, part *store.Partition, p *store.Partitioning, d *design, i int) (v store.Value, text string, err error) {
	c := &partitionVisitor{constant: true, maria: s.maria(), d: d}
	if n.Accept(c); c.err != nil {
		var e *mysql.MyError
		if len(p.By.Columns) > 0 && errors.As(c.err, &e) && e.Code == mysql.ER_BAD_FIELD_ERROR && !s.maria() {
			c.err = mysql.NewError(e.Code, strings.Replace(e.Message, "'partition function'", "'field list'", 1))
		}
		return v, "", c.err
	}
	if v, err = s.evaluate(n); err != nil {
		return v, "", err
	}
	if len(p.By.Columns) == 0 {
		if !v.IsNull() && !v.IsInteger() {
			return v, "", mysql.NewError(1697, "VALUES value for partition '"+part.Name+"' must have type INT")
		}
		if v.K == store.Int && v.Int() < 0 && d.unsignedFunction(&p.By) {
			return v, "", mysql.NewError(1563, "Partition constant is out of partition function domain")
		}
		return v, "", nil
	}
	return partitionValue(d.find(p.By.Columns[i]), v)
}

// unsignedFunction reports whether the expression has no negative values.
func (d *design) unsignedFunction(by *store.Division) bool {
	n, err := parseExpression(by.Expr)
	if err != nil {
		return false
	}
	s := &scope{planner: &planner{session: &Session{modes: &modes{}, global: &Settings{}}, catalog: &store.Catalog{}}, block: d.rowBlock(), clause: "partition function"}
	e, err := s.compile(n)
	return err == nil && e.kind == store.Uint
}

// partitionValue converts a constant for a column, as VALUES of RANGE COLUMNS or LIST
// COLUMNS have it.
func partitionValue(c *store.Column, v store.Value) (_ store.Value, text string, err error) {
	if v.IsNull() {
		return v, "", nil
	}
	switch {
	case c.Type.IsInteger():
		if !v.IsInteger() {
			return v, "", errPartitionType()
		}
	case c.Type.IsText():
		if !v.IsText() {
			return v, "", errPartitionType()
		}
	case c.Type.IsTime(), c.Type == store.TimeType:
		if v.IsInteger() || v.K == store.Decimal || v.K == store.Float {
			return v, "", errPartitionType()
		}
		text = quoteText(v.String())
	}
	out, err := assign(c, v, 1)
	if err != nil {
		return v, "", errPartitionType()
	}
	if c.Type == store.TimeType && v.IsText() {
		if _, isDate := store.ParseDatetime(v.String(), 6); isDate && strings.Count(v.String(), "-") > 1 {
			return v, "", errPartitionType()
		}
	}
	if c.Type == store.Char && out.S != v.S {
		text = partitionValueText(v, false)
	}
	if c.Type == store.DateType {
		if d, ok := store.ParseDatetime(v.String(), 6); ok && d.N != d.ToDate().N {
			return v, "", errPartitionType()
		}
	}
	return out, text, nil
}

// checkPartitionNames checks that all names differ.
func checkPartitionNames(p *store.Partitioning) error {
	seen := map[string]bool{}
	check := func(name string) error {
		if name == "" || strings.HasSuffix(name, " ") {
			return mysql.NewError(1567, "Incorrect partition name")
		}
		if tooLong(name) {
			return mysql.NewDefaultError(mysql.ER_TOO_LONG_IDENT, name)
		}
		key := string(store.AppendWeight(nil, name, store.IgnoreCase))
		if seen[key] {
			return mysql.NewError(1517, "Duplicate partition name "+name)
		}
		seen[key] = true
		return nil
	}
	for _, x := range p.Parts {
		if err := check(x.Name); err != nil {
			return err
		}
	}
	for _, x := range p.Parts {
		for _, sub := range x.Sub {
			if err := check(sub.Name); err != nil {
				return err
			}
		}
	}
	return nil
}

// checkPartitioning checks the partitioning of a finished definition: MySQL allows it only
// for some types, and unique keys have to contain its columns.
func (d *design) checkPartitioning(t *store.Table) error {
	p := t.Partitioning
	rest := 0
	for _, x := range p.Parts {
		if x.Rest {
			rest++
		}
	}
	if rest > 1 {
		return mysql.NewError(4030, "Only one DEFAULT partition allowed")
	}
	if len(t.ForeignKeys) > 0 {
		return d.foreignPartitions()
	}
	if t.Versioning != nil {
		return unsupported("a system-versioned table with partitions")
	}
	if t.Overlaps() {
		return unsupported("a key WITHOUT OVERLAPS of a table with partitions")
	}
	if !d.maria && slices.ContainsFunc(t.Columns, func(c *store.Column) bool { return c.Type == store.GeometryType }) {
		return mysql.NewError(1178, "The storage engine for the table doesn't support GEOMETRY")
	}
	if len(t.FullText) > 0 && d.maria {
		return unsupported("a FULLTEXT, SPATIAL or VECTOR index of a table with partitions")
	}
	if len(t.FullText) > 0 {
		return mysql.NewError(1214, "The used table type doesn't support FULLTEXT indexes")
	}
	p = p.Copy() // it gets what depends on the columns
	t.Partitioning = p
	used := map[string]bool{}
	for i, by := range []*store.Division{&p.By, p.Sub} {
		if by == nil {
			continue
		}
		if by.Method == store.ByKey && len(by.Columns) == 0 {
			if err := d.chooseKey(t, by); err != nil {
				return err
			}
			for _, c := range t.ColumnsOf(by) {
				used[strings.ToLower(t.Columns[c].Name)] = true
			}
			continue
		}
		for _, n := range by.Columns {
			c := d.find(n)
			if c == nil {
				return errPartitionField()
			}
			if err := partitionType(c, by); err != nil {
				return err
			}
			used[strings.ToLower(n)] = true
		}
		if by.Expr != "" {
			names := columnsIn(by.Expr)
			for _, n := range names {
				if d.find(n) == nil {
					return errPartitionField()
				}
				used[strings.ToLower(n)] = true
			}
			if err := d.checkFunctionType(by, names, i > 0); err != nil {
				return err
			}
		}
	}
	for _, by := range []*store.Division{&p.By, p.Sub} {
		if by == nil || by.Expr != "" {
			continue
		}
		size := 0
		for _, i := range t.ColumnsOf(by) {
			size += storedSize(t.Columns[i])
		}
		if size > maxKeyBytes {
			return mysql.NewError(1660, "The total length of the partitioning fields is too large")
		}
	}
	covered := func(cols []int, ix *store.Index, kind string) error {
		have := map[string]bool{}
		for i, c := range cols {
			if ix.Prefix(i) == 0 {
				have[strings.ToLower(t.Columns[c].Name)] = true
			}
		}
		for n := range used {
			if !have[n] {
				return mysql.NewError(1503, "A "+kind+" must include all columns in the table's partitioning function"+d.product(" (prefixed columns are not considered).", ""))
			}
		}
		return nil
	}
	if !t.Columns[t.PrimaryKey[0]].Hidden {
		if err := covered(t.PrimaryKey, nil, "PRIMARY KEY"); err != nil {
			return err
		}
	}
	for _, ix := range t.Indexes {
		if ix.Unique {
			kind := "UNIQUE INDEX"
			if ix.Name == "PRIMARY" {
				kind = "PRIMARY KEY"
			}
			if err := covered(ix.Columns, ix, kind); err != nil {
				return err
			}
		}
	}
	if len(p.By.Columns) > 0 && p.By.Method != store.ByKey { // the types of the columns may have changed
		for _, x := range p.Parts {
			x.Below, x.In = slices.Clone(x.Below), slices.Clone(x.In)
			var err error
			for i, l := range x.Below {
				if l.Max {
					continue
				}
				if x.Below[i].Value, _, err = partitionValue(d.find(p.By.Columns[i]), l.Value); err != nil {
					return err
				}
			}
			for j, list := range x.In {
				x.In[j] = slices.Clone(list)
				for i, v := range list {
					if x.In[j][i], _, err = partitionValue(d.find(p.By.Columns[i]), v); err != nil {
						return err
					}
				}
			}
		}
	}
	return partitionError(t.VerifyParts(), t)
}

// storedSize returns the most bytes that MySQL needs for a value of a column in a key.
func storedSize(c *store.Column) int {
	size := 8
	if c.Type.IsText() {
		if size = c.Length * charSize(c); c.Type != store.Char {
			size += 2
		}
	}
	if !c.NotNull {
		size++
	}
	return size
}

func (d *design) foreignPartitions() error {
	return mysql.NewError(1506, d.product("Foreign keys are not yet supported in conjunction with partitioning", "Partitioned tables do not support FOREIGN KEY"))
}

func (d *design) product(mysql, maria string) string {
	if d.maria {
		return maria
	}
	return mysql
}

// chooseKey finds the unique key that KEY() takes for a table without a primary one.
func (d *design) chooseKey(t *store.Table, by *store.Division) error {
	if by.Chosen = nil; !t.Columns[t.PrimaryKey[0]].Hidden {
		return nil
	}
	for _, ix := range t.Indexes {
		if !ix.Unique || slices.ContainsFunc(ix.Columns, func(c int) bool { return !t.Columns[c].NotNull || t.Columns[c].Hidden }) {
			continue
		}
		for i, c := range ix.Columns {
			if n := ix.Prefix(i); n > 0 {
				name := t.Columns[c].Name
				return mysql.NewError(6123, "Column '"+d.name+"."+name+"' having prefix key part '"+name+"("+itoa(n)+")' in the PARTITION BY KEY() clause is not supported.")
			}
			by.Chosen = append(by.Chosen, t.Columns[c].Name)
		}
		return nil
	}
	return errPartitionField()
}

// partitionType checks the type of a column of KEY, RANGE COLUMNS or LIST COLUMNS.
func partitionType(c *store.Column, by *store.Division) error {
	switch {
	case c.Type == store.Text, c.Type == store.JSONType, c.Type == store.VectorType:
		return mysql.NewError(1502, "A BLOB field is not allowed in partition function")
	case by.Method == store.ByKey:
		return nil
	case c.Type == store.TimestampType, c.Type == store.YearType, c.Type == store.BitType,
		!c.Type.IsInteger() && !c.Type.IsText() && !c.Type.IsTime() && c.Type != store.TimeType:
		return errFieldType(c.Name)
	}
	return nil
}

func errFieldType(name string) error {
	return mysql.NewError(1659, "Field '"+name+"' is of a not allowed type for this type of partitioning")
}

// checkFunctionType checks that an expression returns integers.
func (d *design) checkFunctionType(by *store.Division, names []string, sub bool) error {
	if len(names) == 1 && by.Expr == quoteName(names[0]) {
		if c := d.find(names[0]); !c.Type.IsInteger() && c.Type != store.YearType && c.Type != store.BitType {
			if c.Type == store.Text || c.Type == store.JSONType || c.Type == store.VectorType {
				return mysql.NewError(1502, "A BLOB field is not allowed in partition function")
			}
			return errFieldType(c.Name)
		}
		return nil
	}
	n, err := parseExpression(by.Expr)
	if err != nil {
		return err
	}
	s := &scope{planner: &planner{session: &Session{modes: &modes{}, global: &Settings{}}, catalog: &store.Catalog{}}, block: d.rowBlock(), clause: "partition function"}
	e, err := s.compile(n)
	if err != nil {
		return err
	}
	if !e.isInteger() && !(e.kind == store.Decimal && e.scale == 0) {
		return mysql.NewError(1491, "The "+map[bool]string{true: "SUBPARTITION", false: "PARTITION"}[sub]+" function returns the wrong type")
	}
	return nil
}

// partitionError returns what MySQL says about partitions that make no sense together.
func partitionError(err error, t *store.Table) error {
	switch {
	case errors.Is(err, store.ErrMaximumNotLast):
		return mysql.NewError(1481, "MAXVALUE can only be used in last partition definition")
	case errors.Is(err, store.ErrNotIncreasing):
		return mysql.NewError(1493, "VALUES LESS THAN value must be strictly increasing for each partition")
	case errors.Is(err, store.ErrValueTwice):
		return mysql.NewError(1495, "Multiple definition of same constant in list partitioning")
	}
	return err
}

// partitionColumns returns the columns that decide about partitions, in lower case.
func partitionColumns(p *store.Partitioning) (out []string) {
	if p == nil {
		return nil
	}
	for _, by := range []*store.Division{&p.By, p.Sub} {
		if by == nil {
			continue
		}
		for _, n := range slices.Concat(by.Columns, by.Chosen, columnsOfExpression(by.Expr)) {
			out = append(out, strings.ToLower(n))
		}
	}
	return out
}

func columnsOfExpression(text string) []string {
	if text == "" {
		return nil
	}
	return columnsIn(text)
}

// partitionValueText returns a value as VALUES has it.
func partitionValueText(v store.Value, maria bool) string {
	switch {
	case v.IsNull():
		return "NULL"
	case v.K == store.Bytes && maria && !strings.ContainsFunc(v.S, func(r rune) bool { return r < ' ' || r > '~' }):
		return quoteText(v.S)
	case v.K == store.Bytes && maria:
		return "_binary 0x" + hex.EncodeToString([]byte(v.S))
	case v.K == store.Bytes:
		return "_binary 0x" + strings.ToUpper(hex.EncodeToString([]byte(v.S)))
	case v.IsInteger():
		return v.String()
	}
	return quoteText(v.String())
}

// partitionValuesText returns what is between the parentheses of VALUES.
func partitionValuesText(x *store.Partition, maria bool) string {
	if x.Shown != "" {
		return x.Shown
	}
	if x.Rest {
		return "DEFAULT"
	}
	var out []string
	for _, l := range x.Below {
		if l.Max {
			out = append(out, "MAXVALUE")
		} else {
			out = append(out, partitionValueText(l.Value, maria))
		}
	}
	for _, list := range x.In {
		var vals []string
		for _, v := range list {
			vals = append(vals, partitionValueText(v, maria))
		}
		if text := strings.Join(vals, ","); len(vals) > 1 {
			out = append(out, "("+text+")")
		} else {
			out = append(out, text)
		}
	}
	return strings.Join(out, ",")
}

// nameWhereNeeded quotes a name only if it is a word of MySQL's or has unusual characters.
func (s *Session) nameWhereNeeded(name string) string {
	plain := !s.maria() && strings.Trim(name, "0123456789") != "" && !isKeyword(name) && !strings.ContainsFunc(name, func(r rune) bool {
		return r < 0x80 && r != '_' && r != '$' && !(r >= '0' && r <= '9' || r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z')
	})
	if plain {
		return name
	}
	return quoteName(name)
}

// divisionText returns the method of a division with its expression or columns.
func (s *Session) divisionText(by *store.Division) string {
	text := by.Method
	if by.Linear {
		text = "LINEAR " + text
	}
	if by.Expr != "" {
		return text + " (" + s.expression(by.Expr) + ")"
	}
	var names []string
	for _, n := range by.Columns {
		names = append(names, s.nameWhereNeeded(n))
	}
	list := "(" + strings.Join(names, ",") + ")"
	switch {
	case by.Method != store.ByKey:
		return text + "  COLUMNS" + list
	case by.Algorithm == 1 && s.maria():
		return text + " ALGORITHM = MYSQL51 " + list
	case by.Algorithm == 1:
		return text + " */ /*!50611 ALGORITHM = 1 */ /*!50100 " + list
	}
	return text + " " + list
}

// partitionDefinition returns the text for one partition.
func (s *Session) partitionDefinition(x *store.Partition, p *store.Partitioning) string {
	text := "PARTITION " + s.nameWhereNeeded(x.Name)
	switch values := partitionValuesText(x, s.maria()); {
	case x.Rest:
		text += " DEFAULT"
	case p.By.Method == store.ByList:
		text += " VALUES IN (" + values + ")"
	case p.By.Method == store.ByRange && len(p.By.Columns) == 0 && x.Below[0].Max:
		text += " VALUES LESS THAN MAXVALUE"
	case p.By.Method == store.ByRange:
		text += " VALUES LESS THAN (" + values + ")"
	}
	options := func(x *store.Partition) (text string) {
		if x.MaxRows > 0 {
			text += " MAX_ROWS = " + strconv.FormatUint(x.MaxRows, 10)
		}
		if x.MinRows > 0 {
			text += " MIN_ROWS = " + strconv.FormatUint(x.MinRows, 10)
		}
		if x.Comment != "" {
			text += " COMMENT = " + quoteText(x.Comment)
		}
		return text + " ENGINE = InnoDB"
	}
	if p.Sub == nil || !p.Sub.Named {
		return text + options(x)
	}
	var subs []string
	for _, sub := range x.Sub {
		subs = append(subs, "SUBPARTITION "+s.nameWhereNeeded(sub.Name)+options(sub))
	}
	return text + "\n (" + strings.Join(subs, ",\n  ") + ")"
}

func (s *Session) partitionDefinitions(list []*store.Partition, p *store.Partitioning) string {
	var out []string
	for _, x := range list {
		out = append(out, s.partitionDefinition(x, p))
	}
	return "(" + strings.Join(out, ",\n ") + ")"
}

// partitionText returns PARTITION BY as SHOW CREATE TABLE has it.
func (s *Session) partitionText(p *store.Partitioning) string {
	text := "PARTITION BY " + s.divisionText(&p.By)
	if !p.By.Named && p.By.Counted {
		text += "\nPARTITIONS " + itoa(len(p.Parts))
	}
	if p.Sub != nil {
		if text += "\nSUBPARTITION BY " + s.divisionText(p.Sub); !p.Sub.Named && p.Sub.Counted {
			text += "\nSUBPARTITIONS " + itoa(len(p.Parts[0].Sub))
		}
	}
	if p.By.Named {
		text += "\n" + s.partitionDefinitions(p.Parts, p)
	}
	if s.maria() {
		return "\n " + text
	}
	version := "50100"
	if len(p.By.Columns) > 0 && p.By.Method != store.ByKey || strings.Contains(text, "(to_seconds(") {
		version = "50500"
	}
	return "\n/*!" + version + " " + text + " */"
}

// partitionRows returns information_schema.PARTITIONS.
func (s *Session) partitionRows(tables []*store.Table) *listing {
	l := fixed(emptyInformation["PARTITIONS"], nil)
	if s.compat == store.MySQL97 {
		l = fixed(strings.Replace(emptyInformation["PARTITIONS"], "SUBPARTITION_ORDINAL_POSITION# ", "SUBPARTITION_ORDINAL_POSITION# SECONDARY_LOAD# ", 1), nil)
	}
	l.rows = func(x *execution, used []bool) ([]store.Row, error) { return l.some(x, used, nil) }
	l.some = func(x *execution, used []bool, wanted func(*store.Table) bool) (rows []store.Row, err error) {
		for _, t := range tables {
			if t.View != nil || wanted != nil && !wanted(t) {
				continue
			}
			var states []store.PartState
			sizes := used[12:]
			if len(l.cols) > 25 {
				sizes = used[13:]
			}
			if slices.Contains(sizes[:5], true) {
				if t.Divided() {
					states, err = x.tx.PartStates(t)
				} else {
					states = make([]store.PartState, 1)
					states[0].Rows, states[0].Data, states[0].Indexes, err = x.tx.Stats(t)
				}
				if err != nil {
					return nil, err
				}
			}
			var created any
			if !t.Created.IsZero() {
				created = store.DatetimeValue(t.Created, 0)
			}
			add := func(i int, part, sub *store.Partition, at, subAt int) {
				var st store.PartState
				if states != nil {
					st = states[i]
				}
				average := int64(0)
				if st.Rows > 0 {
					average = st.Data / st.Rows
				}
				var name, subName, position, subPosition, method, subMethod, expr, subExpr, values any
				comment, group := any(""), any("")
				if p := t.Partitioning; p != nil {
					name, position, method, expr, group = part.Name, at, p.By.String(), s.divisionColumns(&p.By), "default"
					if text := partitionValuesText(part, s.maria()); text != "" {
						values = text
					}
					if expr == "" && !s.maria() { // KEY ()
						expr = nil
					}
					comment = part.Comment
					if s.maria() {
						group = "default"
					}
					if p.Sub != nil {
						subName, subPosition, subMethod, subExpr, comment = sub.Name, subAt, p.Sub.String(), s.divisionColumns(p.Sub), sub.Comment
					}
				}
				row := listed("def", t.Schema, t.Name, name, subName, position, subPosition)
				if len(l.cols) > 25 {
					row = append(row, listed(0)...)
				}
				row = append(row, listed(method, subMethod, expr, subExpr, values, st.Rows, average, st.Data, 0, st.Indexes, 0, created, nil, nil, nil, comment, group, nil)...)
				rows = append(rows, row)
			}
			if t.Partitioning == nil {
				add(0, nil, nil, 0, 0)
				continue
			}
			n := 0
			for i, part := range t.Partitioning.Parts {
				if t.Partitioning.Sub == nil {
					add(n, part, nil, i+1, 0)
					n++
				}
				for j, sub := range part.Sub {
					add(n, part, sub, i+1, j+1)
					n++
				}
			}
		}
		return rows, nil
	}
	return l
}

func (s *Session) divisionColumns(by *store.Division) any {
	if by.Expr != "" {
		return s.expression(by.Expr)
	}
	var names []string
	for _, n := range by.Columns {
		names = append(names, quoteName(n))
	}
	return strings.Join(names, ",")
}

func (s *Session) temporaryPartitions() error {
	if s.maria() {
		return mysql.NewError(1506, "Partitioned tables do not support CREATE TEMPORARY TABLE")
	}
	return mysql.NewError(1562, "Cannot create temporary table with partitions")
}

func errPartitionClause() error {
	return mysql.NewError(1747, "PARTITION () clause on non partitioned table")
}

// movesTwice refuses an UPDATE that changes a table under two names if one of them moves
// rows: to another partition or, with the primary key, elsewhere.
func (b *block) movesTwice(set []assignment) error {
	moves := func(a assignment) bool {
		t := b.sources[a.src].table
		return t.Divided() && (slices.Contains(partitionColumns(t.Partitioning), strings.ToLower(t.Columns[a.col].Name)) || slices.Contains(t.PrimaryKey, a.col))
	}
	for _, x := range set {
		if !moves(x) {
			continue
		}
		for _, y := range set {
			if t, o := b.sources[x.src].table, b.sources[y.src].table; x.src != y.src && t.ID == o.ID {
				one, two := b.sources[min(x.src, y.src)].alias, b.sources[max(x.src, y.src)].alias
				return mysql.NewError(1706, "Primary key/partition key update is not allowed since the table is updated both as '"+one+"' and '"+two+"'.")
			}
		}
	}
	return nil
}
