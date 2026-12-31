package sql

import (
	"math"
	"runtime"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

type aggregateKind int

const (
	aggCount aggregateKind = iota
	aggSum
	aggAvg
	aggMin
	aggMax
	aggConcat
	aggBitAnd
	aggBitOr
	aggBitXor
	aggVarPop
	aggVarSamp
	aggStdPop
	aggStdSamp
	aggJSONArray
	aggJSONObject
	aggCollect // ST_Collect
)

var aggregateKinds = map[string]aggregateKind{
	"count": aggCount, "sum": aggSum, "avg": aggAvg, "min": aggMin, "max": aggMax,
	"group_concat": aggConcat, "bit_and": aggBitAnd, "bit_or": aggBitOr, "bit_xor": aggBitXor,
	"var_pop": aggVarPop, "variance": aggVarPop, "var_samp": aggVarSamp, "std": aggStdPop, "stddev": aggStdPop,
	"stddev_pop": aggStdPop, "stddev_samp": aggStdSamp, "json_arrayagg": aggJSONArray, "json_objectagg": aggJSONObject,
}

type aggregate struct {
	kind     aggregateKind
	arg      *expr   // the first of args
	args     []*expr // of COUNT(DISTINCT ...) and JSON_OBJECTAGG
	distinct bool
	// for GROUP_CONCAT
	separator string
	limited   bool // to count values after the first offset ones
	offset    uint64
	count     uint64
	order     []orderKey
	node      *ast.AggregateFuncExpr
	// text is set for JSON functions of MariaDB, whose results have this type.
	text   bool
	result typ
	maria  bool // for ST_Collect
}

func (s *scope) aggregate(x *ast.AggregateFuncExpr) (*expr, error) {
	name := strings.ToLower(x.F)
	if e, err := s.outerAggregate(x); e != nil || err != nil {
		return e, err
	}
	if s.inside || !s.aggregates {
		return nil, mysql.NewDefaultError(mysql.ER_INVALID_GROUP_FUNC_USE)
	}
	if name == "group_concat" {
		return s.groupConcat(x)
	}
	args, err := s.arguments(x)
	if err != nil {
		return nil, err
	}
	a, t, err := aggregateOf(name, args, x.Distinct)
	if err != nil {
		return nil, err
	}
	a.node = x
	if s.session.maria() && (a.kind == aggJSONArray || a.kind == aggJSONObject) {
		t = a.asText(s.session)
	}
	if a.kind == aggMin || a.kind == aggMax {
		t.truth = args[0].truth && s.session.maria()
	}
	if !a.text { // the largest of documents is a text
		t.json = noJSON
	}
	return s.addAggregate(a, s.average(a, t)), nil
}

// average gives AVG the digits that div_precision_increment asks for.
func (p *planner) average(a *aggregate, t typ) typ {
	if a.kind == aggAvg && t.scale > 0 {
		more := min(t.scale+p.increment()-4, store.MaxDecimalScale) - t.scale
		t.scale += more
		if t.kind == store.Decimal {
			t.length = min(t.length+more, store.MaxDecimalDigits)
		}
	}
	return t
}

func (s *scope) arguments(x *ast.AggregateFuncExpr) ([]*expr, error) {
	inside, windows, nearest := s.inside, s.windows, s.nearest
	s.inside, s.windows, s.nearest = true, false, -1
	defer func() {
		if s.inside, s.windows = inside, windows; inside {
			s.nearest = nearest // of the function around this one
		}
	}()
	args, err := s.compileAll(x.Args)
	s.found = s.nearest
	return args, err
}

// outerAggregate compiles an aggregate function in a subquery that belongs to an
// enclosing block, because its argument has columns of that one only.
func (s *scope) outerAggregate(x *ast.AggregateFuncExpr) (*expr, error) {
	if s.outer == nil {
		return nil, nil
	}
	before := *s.block
	loose := s.loose
	var outer [][]looseColumn
	for o := s.outer; o != nil; o = o.outer {
		outer = append(outer, o.loose)
	}
	_, err := s.arguments(x)
	for o := s.outer; o != nil; o = o.outer {
		o.loose, outer = outer[0], outer[1:]
	}
	depth := s.found
	if err != nil || depth == 0 {
		s.loose = loose
		return nil, err
	}
	if depth < 0 { // no columns: the closest block that allows it
		if s.aggregates && !s.inside {
			s.loose = loose
			return nil, nil
		}
		at := s
		for depth = 0; at != nil && !at.aggregates; depth++ {
			at = at.outer
		}
		if at == nil || depth == 0 {
			s.loose = loose
			return nil, nil
		}
	}
	before.outerDeps, before.correlated, before.deep = s.block.outerDeps, true, true
	*s.block = before
	at := s
	for range depth {
		at = at.outer
	}
	if !at.aggregates {
		s.loose = loose
		return nil, nil
	}
	in, err := at.aggregate(x)
	if err != nil {
		return nil, err
	}
	for b := s; b != at; b = b.outer {
		b.block.correlated, b.block.deep = true, true
		b.block.outerDeps |= outerRef
	}
	return &expr{typ: in.typ, src: -1, deps: outerRef, eval: func(e *env) (store.Value, error) {
		for range depth {
			e = e.outer
		}
		return in.eval(e)
	}}, nil
}

// aggregateOf returns an aggregate function and the type of its result.
func aggregateOf(name string, args []*expr, distinct bool) (*aggregate, typ, error) {
	kind, known := aggregateKinds[name]
	if !known || len(args) != 1 && kind != aggJSONObject && !(kind == aggCount && distinct) {
		return nil, typ{}, unsupported("the aggregate function " + strings.ToUpper(name) + " with these arguments")
	}
	a := &aggregate{kind: kind, arg: args[0], args: args, distinct: distinct && kind != aggMin && kind != aggMax}
	t := args[0].typ
	t.notNull, t.truth, t.fill = false, false, 0
	if t.isAddress() && kind != aggCount && kind != aggMin && kind != aggMax && kind != aggJSONArray && kind != aggJSONObject {
		if name += "("; distinct {
			name += "distinct "
		}
		return nil, t, illegalType(name, t)
	}
	switch kind {
	case aggCount: // COUNT(*) is COUNT(1) to the parser
		t = intType
		t.length = 21
	case aggSum, aggAvg:
		switch {
		case t.isInteger() || t.isTime() || t.kind == store.Time:
			t = typ{kind: store.Decimal, length: 20, scale: t.scale}
			if args[0].isInteger() {
				t.length, t.scale = args[0].digits(), 0
			}
			if t.length += 22; kind == aggAvg {
				t.length -= 18
			}
		case t.kind == store.Decimal:
			if t.length += 22; kind == aggAvg {
				t.length -= 18
			}
			t.length = min(t.length, store.MaxDecimalDigits)
		case t.kind == store.Float && t.scale > 0:
			if t = (typ{kind: store.Float, scale: t.scale}); kind == aggAvg {
				t.scale = min(t.scale+4, store.MaxDecimalScale)
			}
		default:
			t = typ{kind: store.Float}
		}
		if kind == aggAvg && t.kind == store.Decimal {
			t.scale = min(t.scale+4, store.MaxDecimalScale)
		}
	case aggBitAnd, aggBitOr, aggBitXor:
		if t.kind != store.Bytes {
			t = typ{kind: store.Uint, notNull: true, length: 21}
		}
	case aggVarPop, aggVarSamp, aggStdPop, aggStdSamp:
		t = typ{kind: store.Float}
	case aggJSONArray, aggJSONObject:
		t = typ{kind: store.JSON}
	}
	return a, t, nil
}

func (s *scope) addAggregate(a *aggregate, t typ) *expr {
	n := len(s.block.aggs)
	s.block.aggs = append(s.block.aggs, a)
	return &expr{typ: t, src: -1, eval: func(e *env) (store.Value, error) {
		if n >= len(e.aggs) { // a subquery in GROUP BY refers to it by its alias
			return store.Value{}, mysql.NewError(mysql.ER_ILLEGAL_REFERENCE, "Reference to a group function is not supported here")
		}
		if v := e.aggs[n]; v.K == store.Float && t.kind == store.Float && t.scale > 0 {
			f, _ := strconv.ParseFloat(strconv.FormatFloat(v.Float(), 'f', t.scale, 64), 64)
			return store.FloatValue(f), nil
		}
		return e.aggs[n], nil
	}}
}

// maxGroupConcat is MySQL's default for group_concat_max_len.
const maxGroupConcat = 1024

func (s *scope) groupConcat(x *ast.AggregateFuncExpr) (*expr, error) {
	if !s.aggregates || s.inside {
		return nil, mysql.NewDefaultError(mysql.ER_INVALID_GROUP_FUNC_USE)
	}
	s.inside = true
	defer func() { s.inside = false }()
	args, err := s.compileAll(x.Args)
	if err != nil {
		return nil, err
	}
	if collects(x.Args) {
		a, t := s.collect(args, x.Distinct)
		return s.addAggregate(a, t), nil
	}
	separator, err := args[len(args)-1].eval(&env{})
	if err != nil {
		return nil, err
	}
	offset, count, mark, limited := limitOf(separator.String())
	asJSON := mark == jsonMark && len(args) == 2
	arg := args[0]
	if args = args[:len(args)-1]; !asJSON && len(args) > 1 || !asJSON && arg.kind != store.String {
		text := textOf(args)
		text.length = maxGroupConcat
		arg = apply(text, true, args, func(a []store.Value) (store.Value, error) {
			var b strings.Builder
			for _, v := range a {
				b.WriteString(v.String())
			}
			return store.StringValue(b.String()), nil
		})
	}
	a := &aggregate{node: x, kind: aggConcat, arg: arg, args: []*expr{arg}, distinct: x.Distinct, separator: mark, offset: offset, count: count, limited: limited}
	if x.Order != nil {
		for _, item := range x.Order.Items {
			if p, isPosition := item.Expr.(*ast.PositionExpr); isPosition {
				if p.N < 1 || p.N > len(args) {
					return nil, mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, itoa(p.N), "order clause")
				}
				a.order = append(a.order, orderKey{args[p.N-1], item.Desc})
				continue
			}
			e, err := s.compile(item.Expr)
			if err != nil {
				return nil, err
			}
			a.order = append(a.order, orderKey{e, item.Desc})
		}
	}
	if asJSON {
		a.kind = aggJSONArray
		return s.addAggregate(a, a.asText(s.session)), nil
	}
	t := textOf([]*expr{arg})
	t.length = s.session.concatLimit()
	return s.addAggregate(a, t), nil
}

// countsAll tells whether a is COUNT(*) or the like, for one table.
func (a *aggregate) countsAll() bool {
	return a.kind == aggCount && !a.distinct && (a.arg.known != nil && !a.arg.known.IsNull() || a.arg.src >= 0 && a.arg.notNull)
}

// total accumulates one aggregate over one group.
type total struct {
	count int64
	sum   store.Value
	best  store.Value
	seen  map[string]store.Value // DISTINCT
	// ordered has the keys of seen in the order of the rows.
	ordered []string
	parts   []part // GROUP_CONCAT
	size    int    // of parts, and after how much to look which are needed
	enough  int
	bits    uint64
	bytes   []byte
	mean    float64
	dev     float64 // sum of squared deviations from the mean
	json    any
}

type part struct{ key, text string }

func (t *total) add(a *aggregate, e *env) error {
	v, err := a.arg.eval(e)
	if err != nil {
		return err
	}
	if a.text {
		return t.addText(a, e, a.arg.coerce(v))
	}
	if a.kind == aggJSONArray || a.kind == aggJSONObject {
		return t.addJSON(a, e, a.arg.coerce(v))
	}
	if v.IsNull() {
		return nil
	}
	if (a.kind == aggSum || a.kind == aggAvg) && (v.IsText() || v.K == store.JSON) {
		if err := e.numericOf(v, a.arg); err != nil {
			return err
		}
	}
	v = a.arg.pass(v)
	if a.distinct {
		key := appendWeight(nil, a.arg.coerce(v), false)
		for _, more := range a.args[1:] {
			m, err := more.eval(e)
			if err != nil || m.IsNull() {
				return err
			}
			key = appendWeight(key, more.coerce(m), false)
		}
		if _, dup := t.seen[string(key)]; dup {
			return nil
		}
		t.note(string(key), v)
		if err := e.grow(len(key) + 32); err != nil {
			return err
		}
	}
	return t.take(a, v, e)
}

func (t *total) note(key string, v store.Value) {
	if t.seen == nil {
		t.seen = map[string]store.Value{}
	}
	t.seen[key] = v
	t.ordered = append(t.ordered, key)
}

// take adds a value that counts. Only GROUP_CONCAT needs e.
func (t *total) take(a *aggregate, v store.Value, e *env) (err error) {
	t.count++
	switch a.kind {
	case aggSum, aggAvg:
		if v.IsText() || v.K == store.JSON {
			v = store.FloatValue(toNumber(v).Float())
		}
		if v = toNumber(v); v.IsInteger() {
			v, _ = v.ToDecimal()
		} else if v.K == store.Float {
			v = store.FloatValue(v.Float())
		}
		if t.count == 1 {
			t.sum = v
			return nil
		}
		t.sum, err = arithmetic('+', t.sum, v)
	case aggVarPop, aggVarSamp, aggStdPop, aggStdSamp:
		f := toNumber(v).Float()
		d := f - t.mean
		t.mean += d / float64(t.count)
		t.dev += d * (f - t.mean)
	case aggBitAnd, aggBitOr, aggBitXor:
		if a.arg.kind == store.Bytes {
			return t.addBytes(a, []byte(v.S))
		}
		n := bits(v)
		switch {
		case t.count == 1:
			t.bits = n
		case a.kind == aggBitAnd:
			t.bits &= n
		case a.kind == aggBitOr:
			t.bits |= n
		default:
			t.bits ^= n
		}
	case aggConcat:
		var key []byte
		for _, o := range a.order {
			k, err := o.eval(e)
			if err != nil {
				return err
			}
			key = appendWeight(key, o.coerce(k), o.desc)
		}
		p := part{string(key), v.String()}
		if e != nil {
			err = e.grow(len(p.key) + len(p.text) + 32)
		}
		if t.parts = append(t.parts, p); a.limited || e == nil {
			break
		}
		if t.size += len(p.key) + len(p.text) + 32; t.size > t.enough {
			before := t.size
			t.trim(a, e.session.concatLimit())
			t.enough = 2*t.size + 4096
			e.release(before - t.size)
		}
	case aggCollect:
		if err := t.collect(v.S, a.maria); err != nil {
			return err
		}
		if e != nil {
			err = e.grow(3 * len(v.S))
		}
	case aggMin, aggMax:
		op := opcode.LT
		if a.kind == aggMax {
			op = opcode.GT
		}
		if t.count > 1 {
			c, err := compare(v, t.best)
			if err != nil || !holds(op, c) {
				return err
			}
		}
		if n := len(v.S) - len(t.best.S); n > 0 && e != nil {
			err = e.grow(n)
		}
		t.best = v
	}
	return err
}

// inOrder sorts what GROUP_CONCAT has.
func (t *total) inOrder(a *aggregate) {
	if len(a.order) > 0 {
		slices.Reverse(t.parts) // MySQL lists equal ones in this order
	}
	slices.SortStableFunc(t.parts, func(x, y part) int { return strings.Compare(x.key, y.key) })
}

// trim forgets what GROUP_CONCAT would cut off anyway.
func (t *total) trim(a *aggregate, limit int) {
	t.inOrder(a)
	n, length := 0, 0
	for t.size = 0; n < len(t.parts) && length <= limit; n++ {
		p := t.parts[n]
		length += len(p.text) + len(a.separator)
		t.size += len(p.key) + len(p.text) + 32
	}
	if n < len(t.parts) { // one more, so that it is noticed that something is cut
		p := t.parts[n]
		t.size += len(p.key) + len(p.text) + 32
		n++
	}
	clear(t.parts[n:])
	if t.parts = t.parts[:n]; len(a.order) > 0 {
		slices.Reverse(t.parts) // as if they had come like that
	}
}

func (t *total) addBytes(a *aggregate, b []byte) error {
	if t.count == 1 {
		t.bytes = b
		return nil
	}
	if len(b) != len(t.bytes) {
		return mysql.NewError(3513, "Binary operands of bitwise operators must be of equal length")
	}
	for i := range b {
		switch a.kind {
		case aggBitAnd:
			b[i] &= t.bytes[i]
		case aggBitOr:
			b[i] |= t.bytes[i]
		default:
			b[i] ^= t.bytes[i]
		}
	}
	t.bytes = b
	return nil
}

func (t *total) addJSON(a *aggregate, e *env, v store.Value) error {
	last, what := v, a.arg
	if a.kind == aggJSONObject {
		what = a.args[1]
		if v.IsNull() {
			return mysql.NewError(3158, "JSON documents may not contain NULL member names.")
		}
		var err error
		if last, err = a.args[1].eval(e); err != nil {
			return err
		}
	}
	item, err := e.session.jsonMember(what, last)
	if err != nil {
		return err
	}
	if err := e.grow(2 * (len(v.S) + len(last.S) + 64)); err != nil { // once more as text
		return err
	}
	if t.count++; a.kind == aggJSONObject {
		o, _ := t.json.(jsonObject)
		t.json = append(o, jsonMember{v.String(), item}) // see gathered
		return nil
	}
	list, _ := t.json.([]any)
	t.json = append(list, item)
	return nil
}

func (t *total) value(a *aggregate, x *execution) store.Value {
	switch a.kind {
	case aggCount:
		return store.IntValue(t.count)
	case aggBitAnd, aggBitOr, aggBitXor:
		switch {
		case a.arg.kind == store.Bytes && t.count > 0:
			return store.BytesValue(string(t.bytes))
		case a.arg.kind == store.Bytes:
			fill := "\x00"
			if a.kind == aggBitAnd {
				fill = "\xff"
			}
			return store.BytesValue(strings.Repeat(fill, a.arg.length))
		case t.count == 0 && a.kind == aggBitAnd:
			return store.UintValue(math.MaxUint64)
		}
		return store.UintValue(t.bits)
	}
	if t.count == 0 {
		return store.Value{}
	}
	switch a.kind {
	case aggSum:
		return t.sum
	case aggVarPop:
		return store.FloatValue(t.dev / float64(t.count))
	case aggStdPop:
		return store.FloatValue(math.Sqrt(t.dev / float64(t.count)))
	case aggVarSamp, aggStdSamp:
		if t.count == 1 {
			return store.Value{}
		}
		f := t.dev / float64(t.count-1)
		if a.kind == aggStdSamp {
			f = math.Sqrt(f)
		}
		return store.FloatValue(f)
	case aggJSONArray:
		if a.text {
			return t.joined(a)
		}
		return jsonValue(slices.Clone(t.json.([]any)))
	case aggJSONObject:
		if a.text {
			return t.joined(a)
		}
		return jsonValue(gathered(slices.Clone(t.json.(jsonObject))))
	case aggConcat:
		limit := x.session.concatLimit()
		t.inOrder(a)
		if a.limited {
			t.parts = t.parts[min(a.offset, uint64(len(t.parts))):]
			t.parts = t.parts[:min(a.count, uint64(len(t.parts)))]
		}
		var b strings.Builder
		for i, p := range t.parts {
			if i > 0 {
				b.WriteString(a.separator)
			}
			if b.WriteString(p.text); b.Len() > limit {
				x.warn("Warning", mysql.ER_CUT_VALUE_GROUP_CONCAT, "Row "+itoa(i+1)+" was cut by GROUP_CONCAT()")
				return a.arg.coerce(store.StringValue(strings.ToValidUTF8(b.String()[:limit], "")))
			}
		}
		return a.arg.coerce(store.StringValue(b.String()))
	case aggCollect:
		return t.collected(x)
	case aggAvg:
		v, _ := arithmetic('/', t.sum, store.IntValue(t.count))
		return v
	}
	return t.best
}

// subselect compiles the SELECT inside a subquery expression.
func (s *scope) subselect(n ast.ExprNode) (*block, uint64, error) {
	q, isSubquery := n.(*ast.SubqueryExpr)
	if !isSubquery {
		return nil, 0, unsupported("this kind of subquery")
	}
	x, isSelect := q.Query.(*ast.SelectStmt)
	if !isSelect {
		b, err := s.query(q.Query, s)
		if err != nil {
			return nil, 0, err
		}
		s.block.subs, b.asked = append(s.block.subs, b), q
		return b, b.dependence(), nil
	}
	b, err := s.selectBlock(x, s)
	if err != nil {
		return nil, 0, err
	}
	s.block.subs, b.asked = append(s.block.subs, b), q
	if x.With == nil && x.Kind == ast.SelectStmtKindSelect && b.correlated && len(b.aggs) > 0 && x.GroupBy == nil && x.Having == nil && x.Limit == nil {
		all, keys, err := s.buildBlock(x, s, groups)
		if err != nil {
			return nil, 0, err
		}
		if all != nil {
			b.unnested, b.whole = &unnested{block: all, keys: keys}, all
		}
	}
	return b, b.dependence(), nil
}

// dependence tells what a subquery reads of the enclosing block.
func (b *block) dependence() uint64 {
	if b.correlated {
		return b.outerDeps | perRow
	}
	return b.outerDeps
}

// unnested computes an aggregating subquery for all values of the enclosing
// block's columns in one pass.
type unnesting int

const (
	nested  unnesting = iota // no
	groups                   // aggregates, grouped by the keys
	matches                  // EXISTS, all rows
)

type unnested struct {
	*block
	keys []*expr // which of the groups the current outer row needs
	// expected is for how many rows the planner thinks they will be needed.
	expected float64
}

// unnestConds removes conditions of the form "column = outer value" and groups
// by their columns instead. It fails if others refer to an enclosing block.
func (b *block) unnestConds(conds []*cond, how unnesting) (rest []*cond, keys []*expr, ok bool) {
	for _, c := range conds {
		if c.deps&outerRef == 0 {
			rest = append(rest, c)
			continue
		}
		if c.deps&perRow != 0 {
			return nil, nil, false
		}
		if len(c.keys) != 1 || c.keys[0].op != opcode.EQ || len(c.keys[0].cols) != 1 || len(c.keys[0].vals) != 1 || c.keys[0].deps != 0 {
			if how == groups {
				return nil, nil, false
			}
			b.residual = append(b.residual, c)
			continue
		}
		k := c.keys[0]
		src, col := k.src, k.cols[0]
		inner := &expr{typ: b.sources[src].cols[col].typ, deps: 1 << src, src: src, col: col,
			eval: func(e *env) (store.Value, error) { return e.rows[src][col], nil }}
		if b.sources[src].left || !hashable(inner.typ, k.vals[0][0].typ) {
			return nil, nil, false
		}
		if how == groups {
			b.group = append(b.group, inner)
		} else {
			b.match = append(b.match, inner)
		}
		keys = append(keys, k.vals[0][0])
	}
	return rest, keys, true
}

// selfContained reports whether FROM, the select list and ON conditions stay
// within the block.
func (b *block) selfContained() bool {
	deps := uint64(0)
	for _, o := range b.out {
		deps |= o.deps
	}
	for _, a := range b.aggs {
		deps |= depsOf(a.args)
	}
	for _, s := range b.sources {
		for _, c := range s.on {
			deps |= c.deps
		}
		if s.outside {
			return false
		}
	}
	return deps&(outerRef|perRow) == 0
}

// lookup returns the subquery's only row for the outer row in e.
func (u *unnested) lookup(e *env) ([]store.Value, error) {
	r := e.once(u.block)
	r.Do(func() {
		r.byKey = map[string][]store.Value{}
		r.err = u.run(e.execution, nil, func(g *env, vals []store.Value) error {
			var key []byte
			for _, x := range u.group {
				v, err := x.eval(g)
				if err != nil {
					return err
				}
				if v.IsNull() {
					return nil // equal to nothing
				}
				key = appendHashKey(key, v)
			}
			r.byKey[string(key)] = slices.Clone(vals)
			return nil
		})
	})
	if r.err != nil {
		return nil, r.err
	}
	inner := &env{execution: e.execution, rows: make([]store.Row, len(u.sources)), outer: e}
	var key []byte
	for _, x := range u.keys {
		v, err := x.eval(inner)
		if err != nil {
			return nil, err
		}
		key = appendHashKey(key, v)
	}
	if vals, found := r.byKey[string(key)]; found {
		return vals, nil
	}
	var none total // aggregates of no rows
	for _, a := range u.aggs {
		inner.aggs = append(inner.aggs, none.value(a, e.execution))
	}
	vals := make([]store.Value, len(u.out))
	return vals, u.outputs(inner, vals)
}

// onlyExtreme reduces an unnested EXISTS whose rows have to be below or above a
// value of the outer row, such as "inner.date >= outer.date", to the largest or
// smallest value for each key. All cores can find those, and they take less
// memory than the rows.
func (b *block) onlyExtreme(s *scope) {
	if len(b.residual) != 1 || len(b.match) == 0 || b.group != nil || len(b.aggs) > 0 || b.windows != nil {
		return
	}
	c := b.residual[0]
	if x, isBinary := c.node.(*ast.BinaryOperationExpr); !isBinary || !isColumn(x.L) && !isColumn(x.R) || len(c.keys) != 1 {
		return
	}
	k := &c.keys[0]
	kind := aggMax
	switch k.op {
	case opcode.GT, opcode.GE:
	case opcode.LT, opcode.LE:
		kind = aggMin
	default:
		return
	}
	if len(k.cols) != 1 || len(k.vals) != 1 || len(k.vals[0]) != 1 || k.vals[0][0].deps != outerRef || c.deps != outerRef|1<<k.src || b.sources[k.src].left {
		return
	}
	src, col := k.src, k.cols[0]
	inner := &expr{typ: b.sources[src].cols[col].typ, deps: 1 << src, src: src, col: col,
		eval: func(e *env) (store.Value, error) { return e.rows[src][col], nil }}
	value := s.addAggregate(&aggregate{kind: kind, arg: inner, args: []*expr{inner}}, inner.typ)
	b.grouped, b.group, b.bound = true, b.match, k
	b.out = []*output{{expr: value}}
}

func isColumn(n ast.ExprNode) bool {
	for {
		p, inParentheses := n.(*ast.ParenthesesExpr)
		if !inParentheses {
			_, ok := n.(*ast.ColumnNameExpr)
			return ok
		}
		n = p.Expr
	}
}

// exists reports whether the subquery has a row for the outer row in e.
func (u *unnested) exists(e *env) (bool, error) {
	r := e.once(u.block)
	r.Do(func() {
		r.matches = map[string][][]store.Row{}
		var key []byte
		r.err = u.run(e.execution, nil, func(g *env, vals []store.Value) error {
			key = key[:0]
			for _, x := range u.match {
				v, err := x.eval(g)
				if err != nil {
					return err
				}
				if v.IsNull() {
					return nil // equal to nothing
				}
				key = appendHashKey(key, v)
			}
			list, known := r.matches[string(key)]
			if known && len(u.residual) == 0 {
				return nil
			}
			if k := u.bound; k != nil { // the only row with this key
				row := make(store.Row, len(u.sources[k.src].cols))
				row[k.cols[0]] = vals[0]
				rows := make([]store.Row, len(u.sources))
				rows[k.src] = row
				r.matches[string(key)] = [][]store.Row{rows}
				return nil
			}
			rows := slices.Clone(g.rows)
			r.matches[string(key)] = append(list, rows)
			return g.keepJoined(rows)
		})
	})
	if r.err != nil {
		return false, r.err
	}
	inner := &env{execution: e.execution, rows: make([]store.Row, len(u.sources)), outer: e}
	var key []byte
	for _, x := range u.keys {
		v, err := x.eval(inner)
		if err != nil || v.IsNull() {
			return false, err
		}
		key = appendHashKey(key, v)
	}
	for _, rows := range r.matches[string(key)] {
		inner.rows = rows
		if ok, err := allHold(u.residual, inner); ok || err != nil {
			return ok, err
		}
	}
	return false, nil
}

// pays reports whether it is time to compute u instead of running b for one
// more row. That is when running b for single rows has cost as much as one run
// for all of them would, so the total is never much worse than if the number of
// rows had been known in advance. If the planner expects many more rows than
// that, it is time at once.
func (u *unnested) pays(b *block, e *env) bool {
	runs := e.once(u.block).runs.Add(1)
	cost := u.cost
	each := max(b.cost-costTrip, costRange) // many rows wait for their round trips together
	if u.parallel && cost > ParallelCost && runtime.GOMAXPROCS(0) > 1 {
		each /= lookupSpeedup
		cost = u.wall(cost, scanSpeedup) // it runs on all cores, too
	}
	cost += u.estimate * costGroup
	return float64(runs)*each > cost || u.expected*each > 3*cost
}

// once returns the place for the result of a subquery that runs only once.
func (x *execution) once(b *block) *onceResult {
	x.mu.Lock()
	defer x.mu.Unlock()
	r := x.subqueries[b]
	if r == nil {
		r = &onceResult{}
		if x.subqueries == nil {
			x.subqueries = map[*block]*onceResult{}
		}
		x.subqueries[b] = r
	}
	return r
}

// results returns the subquery's rows. They are kept if they cannot change
// while the statement runs. Reading stops after max rows, 0 for all.
func (b *block) results(e *env, max int) ([][]store.Value, error) {
	if b.correlated {
		r, known, err := b.recall(e, true)
		if err != nil {
			return nil, err
		}
		if r == nil {
			r = &onceResult{} // not kept
		}
		if u := b.unnested; !known && u != nil && u.pays(b, e) {
			r.Do(func() {
				var vals []store.Value
				vals, r.err = u.lookup(e)
				r.rows = [][]store.Value{vals}
			})
		} else {
			r.Do(func() { r.rows, r.err = b.collect(e, max) })
		}
		return r.rows, r.err
	}
	r := e.once(b)
	r.Do(func() { r.rows, r.err = b.collect(e, max) })
	return r.rows, r.err
}

// recall returns the place for the result with the values that the outer row in e
// has, and whether an earlier row had the same. There is none if the subquery
// cannot be repeated or if values repeat too seldom, or if there was no such row
// and add is not set.
func (b *block) recall(e *env, add bool) (r *onceResult, known bool, err error) {
	if b.deep || len(b.refs) == 0 || len(b.refs) > len(outerValues{}) || !b.parallel || b.locking {
		return nil, false, nil
	}
	var vals outerValues
	for i, x := range b.refs {
		if vals[i], err = x.eval(e); err != nil {
			return nil, false, err
		}
	}
	all := e.once(b)
	all.mu.Lock()
	defer all.mu.Unlock()
	if r = all.known[vals]; r != nil {
		all.found++
		return r, true, nil
	}
	if !add {
		return nil, false, nil
	}
	if all.asked++; all.asked > 2000 && all.found < all.asked/10 || len(all.known) >= 200000 {
		return nil, false, nil
	}
	if all.known == nil {
		all.known = map[outerValues]*onceResult{}
	}
	r = &onceResult{}
	all.known[vals] = r
	return r, false, e.grow(200)
}

func (b *block) collect(e *env, max int) (rows [][]store.Value, err error) {
	err = b.run(e.execution, e, func(_ *env, vals []store.Value) error {
		rows = append(rows, slices.Clone(vals))
		if len(rows) == max {
			return errStop
		}
		return e.keep(vals)
	})
	return rows, err
}

func (s *scope) scalarSubquery(x *ast.SubqueryExpr) (*expr, error) {
	row, err := s.rowSubquery(x)
	if err != nil {
		return nil, err
	}
	if len(row) != 1 {
		return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1)
	}
	return row[0], nil
}

// rowSubquery compiles a subquery that returns at most one row.
func (s *scope) rowSubquery(x *ast.SubqueryExpr) (row []*expr, err error) {
	b, deps, err := s.subselect(x)
	if err != nil {
		return nil, err
	}
	for i, o := range b.out {
		t := o.typ
		t.notNull = false
		row = append(row, &expr{typ: t, src: -1, deps: deps, eval: func(e *env) (store.Value, error) {
			rows, err := b.results(e, 2)
			switch {
			case err != nil || len(rows) == 0:
				return store.Value{}, err
			case len(rows) > 1:
				return store.Value{}, mysql.NewDefaultError(mysql.ER_SUBQUERY_NO_1_ROW)
			}
			return rows[0][i], nil
		}})
	}
	return row, nil
}

// quantified compiles x op ANY (subquery) and x op ALL (subquery).
func (s *scope) quantified(x *ast.CompareSubqueryExpr) (*expr, error) {
	if x.Op == opcode.EQ && !x.All || x.Op == opcode.NE && x.All {
		return s.inSubquery(&ast.PatternInExpr{Expr: x.L, Sel: x.R, Not: x.All})
	}
	l, err := s.compile(x.L)
	if err != nil {
		return nil, err
	}
	b, deps, err := s.subselect(x.R)
	if err != nil {
		return nil, err
	}
	if len(b.out) != 1 {
		return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1)
	}
	if _, _, err := aligned(x.Op.String(), l, b.out[0].expr); err != nil {
		return nil, err
	}
	coll, _, _ := mixed(l.typ, b.out[0].typ)
	return &expr{typ: typ{kind: store.Int, truth: true, length: 1}, src: -1, deps: deps | l.deps, eval: func(e *env) (store.Value, error) {
		v, err := l.eval(e)
		if err != nil {
			return v, err
		}
		rows, err := b.results(e, 0)
		if err != nil {
			return store.Value{}, err
		}
		unknown := false
		for _, row := range rows {
			if v.IsNull() || row[0].IsNull() {
				unknown = true
				continue
			}
			c, err := compareIn(coll, v, row[0])
			if err != nil {
				return v, err
			}
			if holds(x.Op, c) != x.All { // decides alone
				return boolean(!x.All), nil
			}
		}
		if unknown {
			return store.Value{}, nil
		}
		return boolean(x.All), nil
	}}, nil
}

// compareIn compares two values, texts by the given collation.
func compareIn(c store.Collation, a, b store.Value) (int, error) {
	if a.K == store.String && b.K == store.String {
		return store.CompareText(a.S, b.S, c), nil
	}
	return compare(a, b)
}

func (s *scope) exists(x *ast.ExistsSubqueryExpr) (*expr, error) {
	only := false
	if sub, ok := x.Sel.(*ast.SubqueryExpr); ok {
		q, isSelect := sub.Query.(*ast.SelectStmt)
		only = isSelect && q.With == nil && q.Kind == ast.SelectStmtKindSelect
	}
	s.existence = only
	b, deps, err := s.subselect(x.Sel)
	s.existence = false
	if err != nil {
		return nil, err
	}
	if b.limit == nil && !b.grouped {
		b.limit = constant(store.IntValue(1))
	}
	single := func(e *env) (store.Value, error) {
		rows, err := b.results(e, 1)
		return boolean(len(rows) > 0), err
	}
	s.existence = only
	sm, err := s.allMatches(x.Sel, b, nil, single)
	s.existence = false
	if err != nil {
		return nil, err
	}
	r := &expr{typ: truthType, src: -1, deps: deps, eval: single}
	if sm != nil {
		r.eval = sm.truth.eval
	}
	if eval := r.eval; x.Not {
		r.eval = func(e *env) (store.Value, error) {
			v, err := eval(e)
			return boolean(!truth(v)), err
		}
	} else {
		r.semi = sm
	}
	return r, nil
}

func (s *scope) inSubquery(x *ast.PatternInExpr) (*expr, error) {
	left, err := s.row(x.Expr)
	if err != nil {
		return nil, err
	}
	b, deps, err := s.subselect(x.Sel)
	if err != nil {
		return nil, err
	}
	if len(b.out) != len(left) {
		return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(left))
	}
	colls := make([]store.Collation, len(left))
	for i, l := range left {
		if _, _, err := aligned("in", l, b.out[i].expr); err != nil {
			return nil, err
		}
		colls[i], _, _ = mixed(l.typ, b.out[i].typ)
	}
	simple := !b.correlated
	for i, l := range left {
		simple = simple && hashable(l.typ, b.out[i].typ)
	}
	r := &expr{typ: typ{kind: store.Int, truth: true, length: 1}, src: -1, deps: deps | depsOf(left), eval: func(e *env) (store.Value, error) {
		vals := make([]store.Value, len(left))
		for i, l := range left {
			v, err := l.eval(e)
			if err != nil {
				return v, err
			}
			vals[i] = v
		}
		if simple {
			found, done, err := b.contains(e, vals)
			if done || err != nil {
				return boolean(found != x.Not), err
			}
		}
		rows, err := b.results(e, 0)
		if err != nil {
			return store.Value{}, err
		}
		unknown := false
	row:
		for _, row := range rows {
			null := false
			for i, v := range vals {
				if v.IsNull() || row[i].IsNull() {
					null = true
					continue
				}
				if c, err := compareIn(colls[i], v, row[i]); err != nil {
					return v, err
				} else if c != 0 {
					continue row
				}
			}
			if !null {
				return boolean(!x.Not), nil
			}
			unknown = true
		}
		if unknown {
			return store.Value{}, nil
		}
		return boolean(x.Not), nil
	}}
	switch {
	case x.Not:
	case b.correlated:
		if r.semi, err = s.allMatches(x.Sel, b, left, r.eval); err != nil {
			return nil, err
		}
	case simple && plainSelect(x.Sel) != nil && depsOf(left)&perRow == 0:
		r.semi = &semi{block: b, keys: left, joins: true, exact: true}
	}
	return r, nil
}

// contains looks vals up in the result of an uncorrelated subquery. It is not
// done if NULLs make the answer more difficult.
func (b *block) contains(e *env, vals []store.Value) (found, done bool, err error) {
	rows, err := b.results(e, 0)
	if err != nil || len(rows) == 0 {
		return false, true, err
	}
	key := func(vals []store.Value) (string, bool) {
		var k []byte
		for _, v := range vals {
			if v.IsNull() {
				return "", false
			}
			k = appendHashKey(k, v)
		}
		return string(k), true
	}
	x, r := e.execution, e.once(b)
	x.mu.Lock()
	if r.set == nil {
		r.set = make(map[string]bool, len(rows))
		for _, row := range rows {
			if k, ok := key(row); ok {
				r.set[k] = true
			} else {
				r.nulls = true
			}
		}
	}
	x.mu.Unlock()
	k, ok := key(vals)
	return ok && r.set[k], ok && (r.set[k] || !r.nulls), nil
}
