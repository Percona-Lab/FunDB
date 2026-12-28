package sql

import (
	"math"
	"math/big"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// integerArg converts a comparison argument to an integer.
func integerArg(v store.Value) (store.Value, error) {
	if v.K != store.String {
		return v, nil
	}
	if i, ok := parseInteger(v.S); ok {
		return i, nil
	}
	return v, unsupported("comparing an integer column with non-integer text")
}

type filter struct {
	col int
	op  opcode.Op
	val store.Value
}

func (f filter) match(v store.Value) bool {
	if v.IsNull() {
		return false
	}
	c := store.CompareInt(v, f.val)
	switch f.op {
	case opcode.EQ:
		return c == 0
	case opcode.NE:
		return c != 0
	case opcode.LT:
		return c < 0
	case opcode.LE:
		return c <= 0
	case opcode.GT:
		return c > 0
	default:
		return c >= 0
	}
}

func rowCount(s *scalar, args []store.Value, dflt uint64) (uint64, error) {
	if s == nil {
		return dflt, nil
	}
	v := s.eval(args)
	if !v.IsInteger() || v.K == store.Int && v.Int() < 0 {
		return 0, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "LIMIT")
	}
	return v.N, nil
}

// each calls fn for every row the statement addresses.
func (a *access) each(tx *store.Txn, args []store.Value, locking bool, fn func(store.Row) error) error {
	limit, err := rowCount(a.limit, args, math.MaxUint64)
	if err != nil {
		return err
	}
	skip, err := rowCount(a.skip, args, 0)
	if err != nil || limit == 0 {
		return err
	}
	filters := make([]filter, len(a.preds))
	for i, p := range a.preds {
		v, err := integerArg(p.arg.eval(args))
		if err != nil {
			return err
		}
		if v.IsNull() {
			return nil // a comparison with NULL is never true
		}
		filters[i] = filter{p.col, p.op, v}
	}
	visit := func(row store.Row) (bool, error) {
		for _, f := range filters {
			if !f.match(row[f.col]) {
				return true, nil
			}
		}
		if skip > 0 {
			skip--
			return true, nil
		}
		limit--
		return limit > 0, fn(row)
	}
	if a.point != nil {
		pk, err := a.pointKey(args)
		if err != nil || pk == nil {
			return err
		}
		row, err := tx.GetRow(a.table, pk, locking).Wait()
		if err != nil || row == nil {
			return err
		}
		_, err = visit(row)
		return err
	}
	return tx.Scan(a.table, a.scanRange(filters), locking, visit)
}

// pointKey returns the primary key values, or nil if one of them is NULL.
func (a *access) pointKey(args []store.Value) ([]store.Value, error) {
	pk := make([]store.Value, len(a.point))
	for i, s := range a.point {
		v, err := integerArg(s.eval(args))
		if err != nil {
			return nil, err
		}
		if v.IsNull() {
			return nil, nil
		}
		pk[i] = v
	}
	return pk, nil
}

// scanRange narrows the scan with the filters on leading key columns.
func (a *access) scanRange(filters []filter) fdb.KeyRange {
	var prefix []store.Value
	for _, c := range a.table.PrimaryKey {
		var lo, hi *store.Bound
		fixed := false
		for _, f := range filters {
			if f.col != c {
				continue
			}
			b := &store.Bound{Value: f.val, Inclusive: f.op == opcode.GE || f.op == opcode.LE}
			switch f.op {
			case opcode.EQ:
				if !fixed {
					prefix, fixed = append(prefix, f.val), true
				}
			case opcode.GT, opcode.GE:
				if lo == nil || tighter(b, lo, 1) {
					lo = b
				}
			case opcode.LT, opcode.LE:
				if hi == nil || tighter(b, hi, -1) {
					hi = b
				}
			}
		}
		if !fixed {
			return a.table.ScanRange(prefix, lo, hi)
		}
	}
	return a.table.ScanRange(prefix, nil, nil)
}

func tighter(b, than *store.Bound, sign int) bool {
	c := store.CompareInt(b.Value, than.Value) * sign
	return c > 0 || c == 0 && !b.Inclusive
}

func (p *selectPlan) builder(binary bool) *resultBuilder {
	return &resultBuilder{fields: p.fields, binary: binary}
}

func (p *selectPlan) emit(b *resultBuilder, row store.Row) {
	b.add(func(i int) store.Value { return row[p.columns[i]] })
}

func (p *selectPlan) run(tx *store.Txn, args []store.Value, serializable, binary bool) (*mysql.Result, error) {
	b := p.builder(binary)
	n := int64(0)
	a := p.access
	if p.count {
		a.limit, a.skip = nil, nil // LIMIT applies to the single result row
	}
	err := a.each(tx, args, p.locking || serializable, func(row store.Row) error {
		if n++; !p.count {
			p.emit(b, row)
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	if p.count {
		limit, err := rowCount(p.limit, args, 1)
		if err != nil {
			return nil, err
		}
		skip, err := rowCount(p.skip, args, 0)
		if err != nil {
			return nil, err
		}
		if limit > 0 && skip == 0 {
			b.add(func(int) store.Value { return store.IntValue(n) })
		}
	}
	return b.result(), nil
}

// autoIDs keeps the ids allocated for a statement, so that running it again
// after a conflict does not leave gaps.
type autoIDs struct {
	first     uint64
	allocated bool
}

func (p *insertPlan) run(db *store.DB, tx *store.Txn, args []store.Value, ids *autoIDs) (*mysql.Result, error) {
	t := p.table
	auto := t.AutoIncrement()
	rows := make([]store.Row, len(p.rows))
	var missing []int
	largest, explicit := uint64(0), false
	for r, exprs := range p.rows {
		row := make(store.Row, len(t.Columns))
		for i, c := range t.Columns {
			var v store.Value
			switch {
			case !exprs[i].dflt:
				v = exprs[i].arg.eval(args)
			case i == auto:
			case c.Default != nil:
				v = *c.Default
			case c.NotNull:
				return nil, mysql.NewDefaultError(mysql.ER_NO_DEFAULT_FOR_FIELD, c.Name)
			}
			if i == auto {
				if v.K == store.String {
					if n, isInt := parseInteger(v.S); isInt {
						v = n
					}
				}
				// NULL and 0 both ask for the next id.
				if v.IsNull() || v.IsInteger() && v.N == 0 {
					missing = append(missing, r)
					continue
				}
			}
			var err error
			if row[i], err = assign(c, v, r+1); err != nil {
				return nil, err
			}
			if i == auto && !(row[i].K == store.Int && row[i].Int() < 0) {
				largest, explicit = max(largest, row[i].N), true
			}
		}
		rows[r] = row
	}
	if explicit {
		if err := db.NoteID(t, largest); err != nil {
			return nil, err
		}
	}
	if len(missing) > 0 {
		if !ids.allocated {
			first, err := db.AllocateIDs(t, uint64(len(missing)))
			if err != nil {
				return nil, err
			}
			ids.first, ids.allocated = first, true
		}
		c := t.Columns[auto]
		last := ids.first + uint64(len(missing)) - 1
		if last > maxInteger(c) || last < ids.first || last == math.MaxUint64 {
			return nil, mysql.NewDefaultError(mysql.ER_AUTOINC_READ_FAILED)
		}
		for i, r := range missing {
			v, err := assign(c, store.UintValue(ids.first+uint64(i)), r+1)
			if err != nil {
				return nil, err
			}
			rows[r][auto] = v
		}
	}
	b := tx.NewBatch()
	if err := b.Insert(t, rows); err != nil {
		return nil, err
	}
	b.Apply()
	return ok(uint64(len(rows)), ids.first), nil
}

// compute returns the new value of an assignment given the row so far; MySQL
// evaluates SET clauses from left to right.
func (a assignment) compute(t *store.Table, row store.Row, args []store.Value, n int) (store.Value, error) {
	c := t.Columns[a.col]
	switch {
	case a.dflt && c.Default != nil:
		return *c.Default, nil
	case a.dflt && c.NotNull:
		return store.Value{}, mysql.NewDefaultError(mysql.ER_NO_DEFAULT_FOR_FIELD, c.Name)
	case a.dflt:
		return store.Value{}, nil
	case a.base < 0:
		return assign(c, a.arg.eval(args), n)
	}
	x := row[a.base]
	y, err := integerArg(a.arg.eval(args))
	if err != nil {
		return y, err
	}
	if x.IsNull() || y.IsNull() {
		return assign(c, store.Value{}, n)
	}
	sum := bigInt(x)
	if a.neg {
		sum.Sub(sum, bigInt(y))
	} else {
		sum.Add(sum, bigInt(y))
	}
	switch {
	// MySQL arithmetic is unsigned as soon as one operand is.
	case x.K == store.Uint || t.Columns[a.base].Unsigned || y.K == store.Uint && y.N > math.MaxInt64:
		if !sum.IsUint64() {
			return y, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "BIGINT UNSIGNED", c.Name)
		}
		return assign(c, store.UintValue(sum.Uint64()), n)
	case !sum.IsInt64():
		return y, mysql.NewDefaultError(mysql.ER_DATA_OUT_OF_RANGE, "BIGINT", c.Name)
	}
	return assign(c, store.IntValue(sum.Int64()), n)
}

func bigInt(v store.Value) *big.Int {
	if v.K == store.Uint {
		return new(big.Int).SetUint64(v.N)
	}
	return big.NewInt(v.Int())
}

func (p *updatePlan) run(tx *store.Txn, args []store.Value) (*mysql.Result, error) {
	b := tx.NewBatch()
	matched, changed := 0, uint64(0)
	err := p.each(tx, args, true, func(old store.Row) error {
		matched++
		row := append(store.Row(nil), old...)
		for _, a := range p.set {
			v, err := a.compute(p.table, row, args, matched)
			if err != nil {
				return err
			}
			row[a.col] = v
		}
		same := true
		for i := range row {
			same = same && row[i] == old[i]
		}
		if same {
			return nil // MySQL does not count or write unchanged rows
		}
		changed++
		return b.Update(p.table, old, row)
	})
	if err != nil {
		return nil, err
	}
	b.Apply()
	return ok(changed, 0), nil
}

func (p *deletePlan) run(tx *store.Txn, args []store.Value) (*mysql.Result, error) {
	b := tx.NewBatch()
	n := uint64(0)
	err := p.each(tx, args, true, func(row store.Row) error {
		b.Delete(p.table, row)
		n++
		return nil
	})
	if err != nil {
		return nil, err
	}
	b.Apply()
	return ok(n, 0), nil
}
