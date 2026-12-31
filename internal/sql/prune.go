package sql

import (
	"regexp"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file finds the parts of a partitioned table that a query has to read. It goes by
// comparisons of the columns that decide about the part with values, which are known only
// when the table is read. All of them have to be true. Of an OR, each alternative is looked
// at together with them, and what these need is put together.

const (
	// mostTried is how many combinations of values are tried one by one.
	mostTried = 4096
	// mostAlternatives is how many there may be in an OR.
	mostAlternatives = 1000
)

// pruner has what is known about the rows wanted from a partitioned table.
type pruner struct {
	table    *store.Table
	selected []bool // the parts that the statement names, nil for all
	atoms    []keyCond
	either   [][][]keyCond // per OR: its alternatives
}

// pruner returns what conds say about source n, given rows of the sources in bound. It is
// nil if the table has no partitions.
func (b *block) pruner(n int, conds []*cond, bound uint64) *pruner {
	src := b.sources[n]
	if !src.table.Divided() {
		return nil
	}
	p := &pruner{table: src.table, selected: src.selected}
	usable := func(list []keyCond) (out []keyCond) {
		for _, k := range list {
			if k.src != n || k.deps&^bound != 0 {
				continue
			}
			ok := true
			for i, c := range k.cols {
				col := src.table.Columns[c]
				for _, v := range k.vals {
					ok = ok && !(col.Type.IsText() && v[i].kind != store.String && v[i].kind != store.Null && !(col.Binary && v[i].kind == store.Bytes))
				}
			}
			if ok {
				out = append(out, k)
			}
		}
		return out
	}
	add := func(list []keyCond) {
		for _, k := range list {
			if len(k.vals) == 1 && len(k.cols) > 1 { // (a, b) = (1, 2)
				for i, c := range k.cols {
					p.atoms = append(p.atoms, keyCond{src: n, cols: []int{c}, op: k.op, vals: [][]*expr{{k.vals[0][i]}}, deps: k.deps})
				}
				continue
			}
			if len(k.cols) == 1 {
				p.atoms = append(p.atoms, k)
				continue
			}
			var alternatives [][]keyCond
			for _, vals := range k.vals {
				var one []keyCond
				for i, c := range k.cols {
					one = append(one, keyCond{src: n, cols: []int{c}, op: opcode.EQ, vals: [][]*expr{{vals[i]}}, deps: k.deps})
				}
				alternatives = append(alternatives, one)
			}
			p.either = append(p.either, alternatives)
		}
	}
	for _, c := range conds {
		add(usable(c.keys))
		add(usable(c.nulls))
		var alternatives [][]keyCond
		for _, part := range c.parts {
			var own []keyCond
			for _, o := range part {
				for _, k := range usable(slices.Concat(o.keys, o.nulls)) {
					if len(k.cols) == 1 {
						own = append(own, k)
					}
				}
			}
			if own == nil {
				alternatives = nil
				break
			}
			alternatives = append(alternatives, own)
		}
		if alternatives != nil {
			p.either = append(p.either, alternatives)
		}
	}
	return p
}

// nullKeys returns what an expression says about NULL in a column, which no index makes use
// of.
func (s *scope) nullKeys(n ast.ExprNode) []keyCond {
	var x, val ast.ExprNode
	switch o := unparenthesized(n).(type) {
	case *ast.IsNullExpr:
		if !o.Not {
			x = o.Expr
		}
	case *ast.BinaryOperationExpr:
		if o.Op == opcode.NullEQ {
			if x, val = o.L, o.R; !isColumnName(x) {
				x, val = o.R, o.L
			}
		}
	}
	if x == nil || !isColumnName(x) || val != nil && isColumnName(val) || !slices.ContainsFunc(s.block.sources, func(src *source) bool { return src.table != nil && src.table.Divided() }) {
		return nil
	}
	c, err := s.compile(x)
	if err != nil || c.src < 0 || c.isTime() && c.notNull && val == nil { // finds zero dates
		return nil
	}
	v := constant(store.Value{})
	if val != nil {
		if v, err = s.compile(val); err != nil || v.deps != 0 {
			return nil
		}
	}
	return []keyCond{{src: c.src, cols: []int{c.col}, op: opcode.NullEQ, vals: [][]*expr{{v}}}}
}

func isColumnName(n ast.ExprNode) bool {
	_, is := unparenthesized(n).(*ast.ColumnNameExpr)
	return is
}

// parts returns the parts that can have rows for the current ones of other sources, in
// ascending order.
func (p *pruner) parts(e *env) ([]int, error) {
	n, each := p.table.Spread()
	in := make([]bool, n*each)
	if err := p.mark(e, p.atoms, p.either, in); err != nil {
		return nil, err
	}
	var out []int
	for i, wanted := range in {
		if wanted && (p.selected == nil || p.selected[i]) {
			out = append(out, i)
		}
	}
	return out, nil
}

// mark sets in for the parts that rows can be in for which atoms and one alternative of
// each OR are true.
func (p *pruner) mark(e *env, atoms []keyCond, either [][][]keyCond, in []bool) error {
	n, each := p.table.Spread()
	known, never, err := p.values(e, atoms)
	if err != nil || never {
		return err
	}
	both := func(known []colValues) (main, sub []bool, err error) {
		if main, err = p.divided(e, false, known, n); err == nil && each > 1 {
			sub, err = p.divided(e, true, known, each)
		}
		return main, sub, err
	}
	put := func(main, sub, in []bool) {
		for i := range in {
			in[i] = in[i] || main[i/each] && (sub == nil || sub[i%each])
		}
	}
	main, sub, err := both(known)
	if err != nil {
		return err
	}
	put(main, sub, in)
	for _, list := range either {
		if len(list) > mostAlternatives {
			continue
		}
		some := make([]bool, len(in))
		for _, atoms := range list {
			more, never, err := p.values(e, atoms)
			if err != nil {
				return err
			}
			if never {
				continue
			}
			main, sub, err := both(slices.Concat(known, more))
			if err != nil {
				return err
			}
			put(main, sub, some)
		}
		for i := range in {
			in[i] = in[i] && some[i]
		}
	}
	return nil
}

// colValues is a comparison of a column with one of several values.
type colValues struct {
	col  int
	op   opcode.Op
	vals []store.Value
}

// values evaluates conditions. never tells that they cannot be true.
func (p *pruner) values(e *env, atoms []keyCond) (out []colValues, never bool, err error) {
	deciding := p.deciding()
	for _, k := range atoms {
		col := k.cols[0]
		if !slices.Contains(deciding, col) {
			continue
		}
		c := p.table.Columns[col]
		one := colValues{col: col, op: k.op}
		fits := true
		for _, vals := range k.vals {
			v, err := vals[0].eval(e)
			if err != nil {
				return nil, false, err
			}
			if k.op == opcode.NullEQ {
				if one.op = opcode.EQ; v.IsNull() {
					one.vals = append(one.vals, v)
					continue
				}
			}
			v, op, use := toKey(e.session, c, one.op, v)
			if use == keyFails {
				fits = false
				break
			}
			if use == keyFits {
				one.op, one.vals = op, append(one.vals, v)
			}
		}
		if !fits {
			continue
		}
		if len(one.vals) == 0 {
			return nil, true, nil
		}
		out = append(out, one)
	}
	return out, false, nil
}

// deciding returns the columns that decide about the part.
func (p *pruner) deciding() (out []int) {
	for _, n := range partitionColumns(p.table.Partitioning) {
		out = append(out, p.table.Column(n))
	}
	for _, by := range []*store.Division{&p.table.Partitioning.By, p.table.Partitioning.Sub} {
		if by != nil && by.Expr == "" {
			out = append(out, p.table.ColumnsOf(by)...)
		}
	}
	return out
}

// divided returns which of the count parts of one division are possible.
func (p *pruner) divided(e *env, sub bool, list []colValues, count int) ([]bool, error) {
	t := p.table
	by := &t.Partitioning.By
	if sub {
		by = t.Partitioning.Sub
	}
	in := make([]bool, count)
	all := func() ([]bool, error) {
		for i := range in {
			in[i] = true
		}
		return in, nil
	}
	cols := t.ColumnsOf(by)
	if by.Expr != "" {
		cols = nil
		for _, n := range columnsIn(by.Expr) {
			cols = append(cols, t.Column(n))
		}
	}
	// The values that each column can have, or between which they are.
	fixed := map[int][]store.Value{}
	for _, k := range list {
		if k.op == opcode.EQ && slices.Contains(cols, k.col) && (fixed[k.col] == nil || len(k.vals) < len(fixed[k.col])) {
			fixed[k.col] = k.vals
		}
	}
	limits := func(col int) (lo, hi *store.Bound) {
		for _, k := range list {
			if k.col != col || k.op == opcode.EQ {
				continue
			}
			b := &store.Bound{Value: k.vals[0], Inclusive: k.op == opcode.GE || k.op == opcode.LE}
			at, sign := &lo, 1
			if k.op == opcode.LT || k.op == opcode.LE {
				at, sign = &hi, -1
			}
			if *at != nil {
				c, err := compare(b.Value, (*at).Value)
				if c *= sign; err != nil || c < 0 || c == 0 && b.Inclusive {
					continue
				}
			}
			*at = b
		}
		return lo, hi
	}
	try := func(row store.Row) bool {
		i, err := t.PartAt(sub, row)
		if err != nil { // the function does not work for this value
			return false
		}
		if i >= 0 {
			in[i] = true
		}
		return true
	}
	// each calls fn for all combinations of values of the first columns.
	each := func(cols []int, fn func(store.Row, []store.Value) bool) bool {
		number := 1
		for _, c := range cols {
			if number *= len(fixed[c]); number > mostTried {
				return false
			}
		}
		vals := make([]store.Value, len(cols))
		for i := range number {
			row := make(store.Row, len(t.Columns))
			for j, c := range cols {
				vals[j] = fixed[c][i%len(fixed[c])]
				row[c], i = vals[j], i/len(fixed[c])
			}
			if !fn(row, vals) {
				return false
			}
		}
		return true
	}
	first := 0
	for first < len(cols) && fixed[cols[first]] != nil {
		first++
	}
	if first == len(cols) {
		if each(cols, func(row store.Row, _ []store.Value) bool { return try(row) }) {
			return in, nil
		}
		return all()
	}
	if by.Expr == "" && by.Method != store.ByKey {
		lo, hi := limits(cols[first])
		if first == 0 && lo == nil && hi == nil {
			return all()
		}
		if each(cols[:first], func(_ store.Row, prefix []store.Value) bool { return t.PartsOfColumns(sub, prefix, lo, hi, in) == nil }) {
			return in, nil
		}
		return all()
	}
	if len(cols) > 1 {
		return all()
	}
	col := cols[0]
	lo, hi := limits(col)
	if lo == nil && hi == nil {
		return all()
	}
	if c := t.Columns[col]; c.Type.IsInteger() && (by.Method != store.ByRange && by.Method != store.ByList || by.Expr != quoteName(c.Name)) {
		// Few values can be tried one after the other.
		if lo == nil || hi == nil {
			return all()
		}
		from, to, ok := inclusive(lo, hi)
		if !ok {
			return in, nil
		}
		for i := 0; store.CompareInt(from, to) <= 0; i++ {
			row := make(store.Row, len(t.Columns))
			if row[col] = from; i == max(2*count, 32) || !try(row) {
				return all()
			}
			if from, ok = store.Beside(from, 1); !ok {
				break
			}
		}
		return in, nil
	} else if by.Method != store.ByRange && by.Method != store.ByList {
		return all()
	} else if c.Type.IsInteger() {
		var low, high *store.Value
		if lo != nil {
			v, ok := lo.Value, true
			if !lo.Inclusive {
				v, ok = store.Beside(v, 1)
			}
			if low = &v; !ok {
				return in, nil
			}
		}
		if hi != nil {
			v, ok := hi.Value, true
			if !hi.Inclusive {
				v, ok = store.Beside(v, -1)
			}
			if high = &v; !ok {
				return in, nil
			}
		}
		if t.PartsOfValues(sub, low, high, false, in) != nil {
			return all()
		}
		return in, nil
	}
	low, high, null, ok := p.monotonic(by, sub, col, lo, hi)
	if !ok || t.PartsOfValues(sub, low, high, null, in) != nil {
		return all()
	}
	return in, nil
}

// inclusive returns the first and the last integer between two bounds.
func inclusive(lo, hi *store.Bound) (from, to store.Value, ok bool) {
	from, to, ok = lo.Value, hi.Value, true
	if !lo.Inclusive {
		from, ok = store.Beside(from, 1)
	}
	if ok && !hi.Inclusive {
		to, ok = store.Beside(to, -1)
	}
	return from, to, ok
}

// increasing are functions whose value never gets smaller if that of the column gets larger.
var increasing = regexp.MustCompile("(?i)^(to_days|to_seconds|year|unix_timestamp)\\((`(?:[^`]|``)+`)\\)$")

// monotonic returns between which values the function is. TO_DAYS and TO_SECONDS are NULL
// for dates like 2026-02-00, which lie between others: null tells whether they can be wanted.
func (p *pruner) monotonic(by *store.Division, sub bool, col int, lo, hi *store.Bound) (low, high *store.Value, null, ok bool) {
	m := increasing.FindStringSubmatch(by.Expr)
	c := p.table.Columns[col]
	if m == nil || m[2] != quoteName(c.Name) {
		return nil, nil, false, false
	}
	fn, err := p.table.Function(sub)
	if err != nil || fn == nil {
		return nil, nil, false, false
	}
	value := func(b *store.Bound) *store.Value {
		if b == nil {
			return nil
		}
		row := make(store.Row, len(p.table.Columns))
		row[col] = b.Value
		if c.Type == store.DateType {
			row[col] = b.Value.ToDate()
		}
		v, err := fn(row)
		if err != nil || v.IsNull() {
			return nil
		}
		return &v
	}
	name := strings.ToLower(m[1])
	if high = value(hi); high != nil && !hi.Inclusive {
		// Whether hi is the first of all that have this value.
		text := hi.Value.String()
		day, clock, _ := strings.Cut(text, " ")
		midnight := strings.Trim(clock, "0:.") == ""
		_, fraction, _ := strings.Cut(clock, ".")
		if name == "to_days" && midnight || name == "year" && midnight && strings.HasSuffix(day, "-01-01") ||
			(name == "to_seconds" || name == "unix_timestamp") && strings.Trim(fraction, "0") == "" {
			if v, fits := store.Beside(*high, -1); fits {
				high = &v
			}
		}
	}
	if low = value(lo); low != nil && !lo.Inclusive && name == "to_days" && c.Type == store.DateType {
		if v, fits := store.Beside(*low, 1); fits {
			low = &v
		}
	}
	if name == "to_days" || name == "to_seconds" {
		month := func(b *store.Bound) string {
			if s := b.Value.String(); len(s) > 7 && !strings.HasPrefix(s[8:], "00") {
				return s[:7]
			}
			return ""
		}
		null = low == nil || high == nil || month(lo) == "" || month(lo) != month(hi)
	}
	return low, high, null, true
}

// places are where a path finds the rows of a table.
type places struct {
	ranges []fdb.KeyRange
	points [][]store.Value // instead, primary keys
	fixed  [][]store.Value // the values of the first columns for each of ranges
	all    bool            // the only range is everything
	// full is false if some condition could not be expressed, in which case the ranges cover
	// more rows than the path promises.
	full bool
	// groups are set if rows have to come in the order of the keys and the parts of the table
	// have to be read side by side for that: the ranges of each of them.
	groups [][]fdb.KeyRange
}

// places evaluates the path's conditions. ordered tells that the rows have to come in the
// order of their keys, or backwards, if the result is full.
func (p *path) places(e *env, t *store.Table, ordered, reverse bool) (at places, err error) {
	if at, err = p.ranges(e, t); err != nil || p.prune == nil || len(at.ranges)+len(at.points) == 0 {
		return at, err
	}
	if at.points != nil {
		if chosen := p.prune.selected; chosen != nil {
			at.points = slices.DeleteFunc(slices.Clone(at.points), func(pk []store.Value) bool {
				i, err := t.PartOfKey(pk)
				return err == nil && (i < 0 || !chosen[i])
			})
		}
		return at, nil
	}
	whole, fixed := at.ranges, at.fixed
	at.ranges = nil
	if decided := p.locates(t); decided && len(fixed) == len(whole) && len(whole) > 1 {
		for i, r := range whole { // each value belongs to one part
			row := make(store.Row, len(t.Columns))
			for j, v := range fixed[i] {
				row[p.columns[j]] = v
			}
			n, err := t.PartAt(false, row)
			_, each := t.Spread()
			if err == nil && n >= 0 && each > 1 {
				var m int
				if m, err = t.PartAt(true, row); m < 0 {
					n = -1
				}
				n = n*each + m
			}
			if err != nil {
				at.ranges, decided = nil, false
				break
			}
			if n >= 0 && (p.prune.selected == nil || p.prune.selected[n]) {
				at.ranges = append(at.ranges, t.Rebase(p.index, r, n))
			}
		}
		if decided {
			return at, nil
		}
	}
	parts, err := p.prune.parts(e)
	if err != nil {
		return at, err
	}
	aligned := !ordered || len(parts) < 2 || !at.full || len(whole) > 1
	if !aligned && len(fixed) == 1 && len(fixed[0]) < len(p.columns) && t.AlongParts(p.columns[len(fixed[0])]) {
		if aligned = true; reverse {
			slices.Reverse(parts)
		}
	}
	if at.all && p.index == nil && aligned && !(ordered && reverse) {
		at.ranges = t.RowRanges(parts)
		return at, nil
	}
	for _, r := range whole {
		for _, i := range parts {
			at.ranges = append(at.ranges, t.Rebase(p.index, r, i))
		}
	}
	if !aligned {
		for i := range at.ranges { // there is one for each part
			at.groups = append(at.groups, at.ranges[i:i+1])
		}
	}
	return at, nil
}

// locates reports whether the columns that the path fixes decide about the part.
func (p *path) locates(t *store.Table) bool {
	for _, c := range p.prune.deciding() {
		if at := slices.Index(p.columns, c); at < 0 || at >= p.eqCols || p.index != nil && p.index.Prefix(at) > 0 {
			return false
		}
	}
	return true
}

// lateness is 1 for what reads tables or has effects, and so is evaluated only when the
// statement runs.
func lateness(n ast.ExprNode) int {
	switch x := n.(type) {
	case *ast.SubqueryExpr, *ast.ExistsSubqueryExpr, *ast.CompareSubqueryExpr:
		return 1
	case *ast.PatternInExpr:
		if x.Sel != nil {
			return 1
		}
	case *ast.VariableExpr:
		if x.Value != nil {
			return 1
		}
	case *ast.FuncCallExpr:
		name := x.FnName.L
		if _, locks := nameLockFunctions[name]; locks || x.Schema.O != "" || !isFunction(name) {
			return 1
		}
		switch name {
		case "sleep", "benchmark", "nextval", "lastval", "setval", setValue, "last_insert_id", "load_file":
			return 1
		}
	}
	return 0
}

// constantParts returns the parts of source n that are left for constant values, for
// EXPLAIN and the planner.
func (p *pruner) constantParts(x *execution) []int {
	c, trial := *p, x.session.execution(nil, x.args)
	trial.trial = true
	constant := func(k keyCond) bool {
		return k.deps == 0 && !slices.ContainsFunc(k.vals, func(v []*expr) bool {
			return depsOf(v) != 0 || slices.ContainsFunc(v, func(x *expr) bool { return x.late })
		})
	}
	c.atoms, c.either = nil, nil
	for _, k := range p.atoms {
		if constant(k) {
			c.atoms = append(c.atoms, k)
		}
	}
	for _, list := range p.either {
		if !slices.ContainsFunc(list, func(one []keyCond) bool {
			return slices.ContainsFunc(one, func(k keyCond) bool { return !constant(k) })
		}) {
			c.either = append(c.either, list)
		}
	}
	parts, err := c.parts(&env{execution: trial})
	if err != nil {
		c.atoms, c.either = nil, nil
		if parts, err = c.parts(&env{execution: trial}); err != nil {
			return nil
		}
	}
	return parts
}

// partNames returns how EXPLAIN shows parts.
func partNames(t *store.Table, parts []int) any {
	if len(parts) == 0 {
		return nil
	}
	var out []string
	_, each := t.Spread()
	for _, i := range parts {
		p := t.Partitioning.Parts[i/each]
		if p.Sub != nil {
			out = append(out, p.Name+"_"+p.Sub[i%each].Name)
		} else {
			out = append(out, p.Name)
		}
	}
	return strings.Join(out, ",")
}

// partsNamed returns which parts PARTITION (...) of a statement names, nil for all.
func partsNamed(t *store.Table, names []ast.CIStr) ([]bool, error) {
	if len(names) == 0 {
		return nil, nil
	}
	if t.Partitioning == nil {
		return nil, errPartitionClause()
	}
	out := make([]bool, len(t.Partitioning.Leaves()))
	for _, n := range names {
		which := t.PartsNamed(n.O)
		if which == nil {
			return nil, errUnknownPartition(n.O, t.Name)
		}
		for _, i := range which {
			out[i] = true
		}
	}
	return out, nil
}

// positions returns the positions of what is set.
func positions(in []bool) (out []int) {
	for i, x := range in {
		if x {
			out = append(out, i)
		}
	}
	return out
}

// placed checks that there is a partition for a row, and that it is one of those that the
// statement names.
func (p *program) placed(row store.Row) error {
	if !p.table.Divided() {
		return nil
	}
	i, err := p.table.Locate(row)
	if err != nil {
		return toMySQL(err)
	}
	if p.selected != nil && !p.selected[i] {
		return mysql.NewError(1748, "Found a row not matching the given partition set")
	}
	return nil
}

// partitions returns the partitions that EXPLAIN shows for INSERT: those of the rows, if
// they are given.
func (p *insertPlan) partitions(x *execution) any {
	t := p.table
	if !t.Divided() {
		return nil
	}
	trial := x.session.execution(nil, x.args)
	trial.trial = true
	chosen := make([]bool, len(t.Leaves()))
	all := p.from != nil || p.load != nil || p.reads || t.AutoIncrement() >= 0
	for _, exprs := range p.rows {
		row := make(store.Row, len(t.Columns))
		for i, c := range t.Columns {
			if c.Default != nil {
				row[i] = *c.Default
			}
		}
		for i, e := range exprs {
			if e == nil {
				continue
			}
			v, err := e.eval(&env{execution: trial})
			if err == nil {
				row[p.cols[i]], err = assign(t.Columns[p.cols[i]], v, 1)
			}
			all = all || err != nil
		}
		if i, err := t.Locate(row); err == nil {
			chosen[i] = true
		}
	}
	for i := range chosen {
		chosen[i] = (chosen[i] || all) && (p.program.selected == nil || p.program.selected[i])
	}
	return partNames(t, positions(chosen))
}
