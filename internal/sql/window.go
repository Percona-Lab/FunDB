package sql

import (
	"bytes"
	"math"
	"slices"
	"sort"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// window is a window function of a block. It is computed when all rows are
// known, before ORDER BY and LIMIT.
type window struct {
	name      string
	args      []*expr
	agg       *aggregate // for aggregate functions
	partition []*expr
	order     []orderKey
	frame     *frame
	result    typ
	node      *ast.WindowFuncExpr
}

type frame struct {
	rows       bool // ROWS, else RANGE
	start, end bound
}

type bound struct {
	following, unbounded, current bool
	distance                      *expr
	// shift adds the distance to a value of the ORDER BY column, or subtracts it.
	forward, back func(v, distance store.Value) (store.Value, error)
}

func windowError(code uint16, text string) error { return mysql.NewError(code, text) }

// window compiles a call with OVER.
func (s *scope) window(x *ast.WindowFuncExpr) (*expr, error) {
	name := strings.ToLower(x.Name)
	if !s.windows || s.inside {
		return nil, windowError(3593, "You cannot use the window function '"+name+"' in this context.'")
	}
	if x.IgnoreNull || x.FromLast {
		return nil, unsupported("IGNORE NULLS and FROM LAST")
	}
	if x.Distinct {
		return nil, unsupported("<window function>(DISTINCT ..)")
	}
	s.windows = false // no window function inside another
	defer func() { s.windows = true }()
	w := &window{name: name, node: x}
	args, err := s.compileAll(x.Args)
	if err != nil {
		return nil, err
	}
	w.args = args
	spec, err := s.windowSpec(&x.Spec, 0)
	if err != nil {
		return nil, err
	}
	if spec.PartitionBy != nil {
		for _, item := range spec.PartitionBy.Items {
			e, err := s.windowItem(item.Expr)
			if err != nil {
				return nil, err
			}
			w.partition = append(w.partition, e)
		}
	}
	if spec.OrderBy != nil {
		for _, item := range spec.OrderBy.Items {
			e, err := s.windowItem(item.Expr)
			if err != nil {
				return nil, err
			}
			w.order = append(w.order, orderKey{e, item.Desc})
		}
	}
	if w.frame, err = s.frame(spec, w.order); err != nil {
		return nil, err
	}
	if w.result, err = s.windowType(w, x); err != nil {
		return nil, err
	}
	n := len(s.block.windows)
	s.block.windows = append(s.block.windows, w)
	deps := depsOf(args)
	for _, p := range w.partition {
		deps |= p.deps
	}
	return &expr{typ: w.result, src: -1, deps: deps, eval: func(e *env) (store.Value, error) { return e.wins[n], nil }}, nil
}

// windowItem compiles an item of PARTITION BY or ORDER BY, which may be an
// expression in GROUP BY.
func (s *scope) windowItem(n ast.ExprNode) (*expr, error) {
	loose := s.loose
	e, err := s.compile(n)
	if s.groupTexts != nil && slices.Contains(s.groupTexts, s.canonical(n)) {
		s.loose = loose
	}
	return e, err
}

// windowSpec resolves the names of windows.
func (s *scope) windowSpec(x *ast.WindowSpec, depth int) (*ast.WindowSpec, error) {
	base := x.Ref
	if x.OnlyAlias {
		base = x.Name
	}
	if base.L == "" {
		return x, nil
	}
	i := slices.IndexFunc(s.named, func(w ast.WindowSpec) bool { return w.Name.L == base.L })
	if i < 0 {
		return nil, windowError(3579, "Window name '"+base.O+"' is not defined.")
	}
	if depth > len(s.named) {
		return nil, windowError(3580, "There is a circularity in the window dependency graph.")
	}
	found, err := s.windowSpec(&s.named[i], depth+1)
	if err != nil || x.OnlyAlias {
		return found, err
	}
	out := *found
	switch {
	case x.PartitionBy != nil:
		return nil, windowError(3581, "A window which depends on another cannot define partitioning.")
	case found.Frame != nil:
		return nil, windowError(3582, "Window '"+base.O+"' has a frame definition, so cannot be referenced by another window.")
	case x.OrderBy != nil && found.OrderBy != nil:
		return nil, windowError(3583, "Window '"+x.Name.O+"' cannot inherit '"+base.O+"' since both contain an ORDER BY clause.")
	}
	if x.OrderBy != nil {
		out.OrderBy = x.OrderBy
	}
	out.Frame = x.Frame
	return &out, nil
}

func (s *scope) frame(spec *ast.WindowSpec, order []orderKey) (*frame, error) {
	f := &frame{start: bound{unbounded: true}, end: bound{current: true}}
	x := spec.Frame
	name := cmpOr(spec.Name.O, "<unnamed window>")
	if x == nil {
		if len(order) == 0 {
			f.end = bound{unbounded: true, following: true}
		}
		return f, nil
	}
	if x.Type == ast.Groups {
		return nil, unsupported("GROUPS")
	}
	f.rows = x.Type == ast.Rows
	one := func(b *ast.FrameBound) (out bound, err error) {
		out = bound{following: b.Type == ast.Following, unbounded: b.UnBounded, current: b.Type == ast.CurrentRow}
		if b.Expr == nil {
			return out, nil
		}
		if out.distance, err = s.compile(b.Expr); err != nil {
			return out, err
		}
		if f.rows {
			if b.Unit != ast.TimeUnitInvalid {
				return out, windowError(3596, "Window '"+name+"': INTERVAL can only be used with RANGE frames.")
			}
			return out, nil
		}
		if len(order) != 1 {
			return out, windowError(3587, "Window '"+name+"' with RANGE N PRECEDING/FOLLOWING frame requires exactly one ORDER BY expression, of numeric or temporal type")
		}
		key := order[0].typ
		timed := key.isTime() || key.kind == store.Time
		switch {
		case timed && b.Unit == ast.TimeUnitInvalid:
			return out, windowError(3588, "Window '"+name+"' with RANGE frame has ORDER BY expression of datetime type. Only INTERVAL bound value allowed.")
		case !timed && b.Unit != ast.TimeUnitInvalid:
			return out, windowError(3589, "Window '"+name+"' with RANGE frame has ORDER BY expression of numeric type, INTERVAL bound value not allowed.")
		case !timed && !key.isInteger() && key.kind != store.Decimal && key.kind != store.Float && key.kind != store.Null:
			return out, windowError(3587, "Window '"+name+"' with RANGE N PRECEDING/FOLLOWING frame requires exactly one ORDER BY expression, of numeric or temporal type")
		}
		if timed {
			if out.forward, err = s.shift("date_add", key, out.distance.typ, b.Unit); err == nil {
				out.back, err = s.shift("date_sub", key, out.distance.typ, b.Unit)
			}
			return out, err
		}
		out.forward = func(v, d store.Value) (store.Value, error) { return loose('+', v, d) }
		out.back = func(v, d store.Value) (store.Value, error) { return loose('-', v, d) }
		return out, nil
	}
	var err error
	if f.start, err = one(&x.Extent.Start); err != nil {
		return nil, err
	}
	if f.end, err = one(&x.Extent.End); err != nil {
		return nil, err
	}
	if f.start.unbounded && f.start.following {
		return nil, windowError(3584, "Window '"+name+"': frame start cannot be UNBOUNDED FOLLOWING.")
	}
	if f.end.unbounded && !f.end.following {
		return nil, windowError(3585, "Window '"+name+"': frame end cannot be UNBOUNDED PRECEDING.")
	}
	rank := func(b bound) int {
		if b.current {
			return 1
		} else if b.following {
			return 2
		}
		return 0
	}
	if rank(f.start) > rank(f.end) {
		return nil, windowError(3586, "Window '"+name+"': frame start or end is negative, NULL or of non-integral type")
	}
	return f, nil
}

// loose computes without the limits of integers.
func loose(op byte, v, d store.Value) (store.Value, error) {
	v, d = toNumber(v), toNumber(d)
	if v.IsInteger() {
		v, _ = v.ToDecimal()
	}
	return arithmetic(op, v, d)
}

// shift returns DATE_ADD or DATE_SUB for the types given.
func (s *scope) shift(name string, key, distance typ, unit ast.TimeUnitType) (func(v, d store.Value) (store.Value, error), error) {
	type pair struct{ v, d store.Value }
	in := &ast.FuncCallExpr{FnName: ast.NewCIStr(name), Args: []ast.ExprNode{
		&compiled{e: &expr{typ: key, src: -1, eval: func(e *env) (store.Value, error) { return e.args[0], nil }}},
		&compiled{e: &expr{typ: distance, src: -1, eval: func(e *env) (store.Value, error) { return e.args[1], nil }}},
		&ast.TimeUnitExpr{Unit: unit}}}
	e, err := s.compile(in)
	if err != nil {
		return nil, err
	}
	return func(v, d store.Value) (store.Value, error) {
		return e.eval(&env{execution: &execution{session: s.session, args: []store.Value{v, d}}})
	}, nil
}

// compiled is an expression that is already compiled.
type compiled struct {
	ast.ParenthesesExpr
	e *expr
}

func (s *scope) windowType(w *window, x *ast.WindowFuncExpr) (typ, error) {
	count := func(low, high int) error {
		if len(w.args) < low || len(w.args) > high {
			return mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, strings.ToUpper(w.name))
		}
		return nil
	}
	bigint := typ{kind: store.Uint, notNull: true, length: 21}
	switch w.name {
	case "row_number", "rank", "dense_rank":
		return bigint, count(0, 0)
	case "cume_dist", "percent_rank":
		return typ{kind: store.Float, notNull: true}, count(0, 0)
	case "ntile":
		bigint.notNull = false
		return bigint, count(1, 1)
	case "lead", "lag":
		if err := count(1, 3); err != nil {
			return typ{}, err
		}
		t := w.args[0].typ
		if len(w.args) == 3 {
			if err := mergeable(w.name, t, w.args[2].typ); err != nil {
				return typ{}, err
			}
			t = merge(t, w.args[2].typ)
		}
		t.notNull = false
		return t, nil
	case "first_value", "last_value":
		t := typ{}
		if len(w.args) > 0 {
			t = w.args[0].typ
		}
		t.notNull = false
		return t, count(1, 1)
	case "nth_value":
		if err := count(2, 2); err != nil {
			return typ{}, err
		}
		t := w.args[0].typ
		t.notNull = false
		return t, nil
	}
	if collects(x.Args) {
		var t typ
		w.agg, t = s.collect(w.args, false)
		return t, nil
	}
	kind, known := aggregateKinds[w.name]
	if !known || kind == aggConcat {
		return typ{}, unsupported("the window function " + w.name)
	}
	var t typ
	var err error
	w.agg, t, err = aggregateOf(w.name, w.args, false)
	if err == nil && s.session.maria() && (kind == aggJSONArray || kind == aggJSONObject) {
		t = w.agg.asText(s.session)
	}
	return t, err
}

// windowRow is a row for which window functions are computed.
type windowRow struct {
	rows  []store.Row
	aggs  []store.Value
	level int
	wins  []store.Value
	part  []byte
	key   []byte
}

// windowed computes all window functions of the rows kept.
func (s *sink) windowed() error {
	rows := s.waiting
	for i := range rows {
		rows[i].wins = make([]store.Value, len(s.windows))
	}
	at := func(r *windowRow) {
		s.env.rows, s.env.aggs, s.env.level, s.env.wins = r.rows, r.aggs, r.level, r.wins
	}
	for n, w := range s.windows {
		for i := range rows {
			r := &rows[i]
			at(r)
			r.part, r.key = nil, nil
			for _, p := range w.partition {
				v, err := p.eval(s.env)
				if err != nil {
					return err
				}
				r.part = appendWeight(r.part, p.coerce(v), false)
			}
			for _, k := range w.order {
				v, err := k.eval(s.env)
				if err != nil {
					return err
				}
				r.key = appendWeight(r.key, k.coerce(v), k.desc)
			}
			if err := s.env.grow(len(r.part) + len(r.key) + 48*len(r.wins)); err != nil {
				return err
			}
		}
		if len(w.partition)+len(w.order) > 0 {
			slices.SortStableFunc(rows, func(a, b windowRow) int {
				if c := bytes.Compare(a.part, b.part); c != 0 {
					return c
				}
				return bytes.Compare(a.key, b.key)
			})
		}
		for from := 0; from < len(rows); {
			to := from + 1
			for to < len(rows) && bytes.Equal(rows[to].part, rows[from].part) {
				to++
			}
			if err := s.windowPart(n, w, rows[from:to], at); err != nil {
				return err
			}
			from = to
		}
	}
	return nil
}

func (s *sink) windowPart(n int, w *window, rows []windowRow, at func(*windowRow)) error {
	arg := func(i, a int) (store.Value, error) { // argument a of row i
		at(&rows[i])
		return w.args[a].eval(s.env)
	}
	// peers of row i: [first, last)
	first, last := make([]int, len(rows)), make([]int, len(rows))
	for i := 0; i < len(rows); {
		j := i + 1
		for j < len(rows) && bytes.Equal(rows[i].key, rows[j].key) {
			j++
		}
		for k := i; k < j; k++ {
			first[k], last[k] = i, j
		}
		i = j
	}
	switch w.name {
	case "row_number", "rank", "dense_rank", "cume_dist", "percent_rank":
		dense := uint64(0)
		for i := range rows {
			if first[i] == i {
				dense++
			}
			var v store.Value
			switch w.name {
			case "row_number":
				v = store.UintValue(uint64(i + 1))
			case "rank":
				v = store.UintValue(uint64(first[i] + 1))
			case "dense_rank":
				v = store.UintValue(dense)
			case "cume_dist":
				v = store.FloatValue(float64(last[i]) / float64(len(rows)))
			default:
				v = store.FloatValue(float64(first[i]) / math.Max(float64(len(rows)-1), 1))
			}
			rows[i].wins[n] = v
		}
		return nil
	case "ntile":
		v, err := arg(0, 0)
		if err != nil || v.IsNull() {
			return err
		}
		if !v.IsInteger() || v.K == store.Int && v.Int() <= 0 || v.N == 0 {
			return mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "ntile")
		}
		tiles, size := v.N, uint64(len(rows))
		small, large := size/tiles, size%tiles // the first ones have one row more
		for i := range rows {
			k := uint64(i)
			if t := large * (small + 1); k < t {
				k /= small + 1
			} else {
				k = large + (k-t)/small
			}
			rows[i].wins[n] = store.UintValue(k + 1)
		}
		return nil
	case "lead", "lag":
		for i := range rows {
			by := int64(1)
			if len(w.args) > 1 {
				v, err := arg(i, 1)
				if err != nil {
					return err
				}
				if !v.IsInteger() || v.Int() < 0 {
					return mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, w.name)
				}
				by = v.Int()
			}
			if w.name == "lag" {
				by = -by
			}
			var v store.Value
			var err error
			if j := int64(i) + by; j >= 0 && j < int64(len(rows)) {
				v, err = arg(int(j), 0)
			} else if len(w.args) > 2 {
				v, err = arg(i, 2)
			}
			if err != nil {
				return err
			}
			rows[i].wins[n] = w.result.coerce(v)
			if err := s.env.grow(len(rows[i].wins[n].S)); err != nil {
				return err
			}
		}
		return nil
	}
	// Functions of a frame.
	var sum *total
	low, high := 0, 0 // the rows in sum
	for i := range rows {
		from, to, err := s.frameOf(w, rows, i, first, last, at)
		if err != nil {
			return err
		}
		switch w.name {
		case "first_value", "last_value", "nth_value":
			j := from
			if w.name == "last_value" {
				j = to - 1
			} else if w.name == "nth_value" {
				v, err := arg(i, 1)
				if err != nil {
					return err
				}
				if !v.IsInteger() || v.Int() <= 0 {
					return mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "nth_value")
				}
				if j = from + int(min(v.Int(), math.MaxInt32)) - 1; j >= to {
					j = -1
				}
			}
			if from < to && j >= 0 {
				if rows[i].wins[n], err = arg(j, 0); err != nil {
					return err
				}
				if err := s.env.grow(len(rows[i].wins[n].S)); err != nil {
					return err
				}
			}
			continue
		}
		if from >= to {
			from, to = 0, 0
		}
		if sum == nil || from != low || to < high {
			sum, low, high = &total{}, from, from
		}
		for ; high < to; high++ {
			at(&rows[high])
			if err := sum.add(w.agg, s.env); err != nil {
				return err
			}
		}
		rows[i].wins[n] = sum.value(w.agg, s.env.execution)
		if err := s.env.grow(len(rows[i].wins[n].S)); err != nil {
			return err
		}
	}
	return nil
}

// frameOf returns the rows [from, to) of the frame of row i.
func (s *sink) frameOf(w *window, rows []windowRow, i int, first, last []int, at func(*windowRow)) (from, to int, err error) {
	f := w.frame
	distance := func(b bound) (store.Value, error) {
		at(&rows[i])
		v, err := b.distance.eval(s.env)
		if err != nil {
			return v, err
		}
		if v.IsNull() || b.forward == nil && !v.IsInteger() || toNumber(v).Float() < 0 {
			return v, windowError(3586, "Window '<unnamed window>': frame start or end is negative, NULL or of non-integral type")
		}
		return v, nil
	}
	if f.rows {
		position := func(b bound, dflt int) (int, error) {
			switch {
			case b.current:
				return i, nil
			case b.unbounded:
				return dflt, nil
			}
			v, err := distance(b)
			n := int(min(v.N, math.MaxInt32))
			if !b.following {
				n = -n
			}
			return i + n, err
		}
		if from, err = position(f.start, 0); err != nil {
			return
		}
		if to, err = position(f.end, len(rows)-1); err != nil {
			return
		}
		from, to = min(max(from, 0), len(rows)), max(min(to+1, len(rows)), 0)
		return from, max(from, to), nil
	}
	limit := func(b bound, end bool) (int, error) {
		switch {
		case b.unbounded && end:
			return len(rows), nil
		case b.unbounded:
			return 0, nil
		case b.current && end:
			return last[i], nil
		case b.current:
			return first[i], nil
		}
		d, err := distance(b)
		if err != nil {
			return 0, err
		}
		key := w.order[0]
		at(&rows[i])
		v, err := key.eval(s.env)
		if err != nil {
			return 0, err
		}
		if v.IsNull() { // only peers are near
			if end {
				return last[i], nil
			}
			return first[i], nil
		}
		move := b.back
		if b.following != key.desc {
			move = b.forward
		}
		if v, err = move(key.coerce(v), d); err != nil {
			return 0, err
		}
		if v.IsNull() { // out of the range of dates
			if b.following {
				return len(rows), nil
			}
			return 0, nil
		}
		var failed error
		n := sort.Search(len(rows), func(j int) bool {
			at(&rows[j])
			o, err := key.eval(s.env)
			if err != nil {
				failed = err
				return true
			}
			if o.IsNull() {
				return key.desc
			}
			c, err := compare(o, v)
			if err != nil {
				failed = err
			}
			if key.desc {
				c = -c
			}
			if end {
				return c > 0
			}
			return c >= 0
		})
		return n, failed
	}
	if from, err = limit(f.start, false); err != nil {
		return
	}
	if to, err = limit(f.end, true); err != nil {
		return
	}
	return from, max(from, to), nil
}
