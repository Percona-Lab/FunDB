package sql

import (
	"bytes"
	"math"
	"math/big"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"
	"vitess.io/vitess/go/mysql/collations/colldata"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// collation orders text like MySQL's default, utf8mb4_0900_ai_ci. The weights
// are Vitess's copy of MySQL's tables.
var collation = colldata.Lookup(collationUTF8MB4)

// selectPlan is a SELECT on one table. It returns either columns or, when
// aggregates is set, a single row of aggregates.
type selectPlan struct {
	access
	fields     []*mysql.Field
	columns    []int
	aggregates []aggregate
	distinct   bool
	order      []sortKey // empty: primary key order is good enough
	locking    bool
}

type sortKey struct {
	col  int
	desc bool
}

// direct reports whether the plan just returns the columns of one row found by
// its primary key.
func (p *selectPlan) direct() bool {
	return p.point != nil && p.aggregates == nil && p.limit == nil && len(p.preds) == len(p.point)
}

func (p *planner) selectStmt(s *ast.SelectStmt) (*selectPlan, error) {
	switch {
	case s.Kind != ast.SelectStmtKindSelect || s.With != nil || s.SelectIntoOpt != nil:
		return nil, unsupported("this form of SELECT")
	case s.GroupBy != nil || s.Having != nil || len(s.WindowSpecs) > 0:
		return nil, unsupported("GROUP BY, HAVING and window functions")
	}
	t, alias, err := p.singleTable(s.From)
	if err != nil {
		return nil, err
	}
	pl := &selectPlan{distinct: s.Distinct}
	if s.LockInfo != nil {
		switch s.LockInfo.LockType {
		case ast.SelectLockNone:
		case ast.SelectLockForUpdateSkipLocked, ast.SelectLockForShareSkipLocked:
			return nil, unsupported("SKIP LOCKED")
		default:
			pl.locking = true
		}
	}
	names := []string{} // result column names, which ORDER BY may refer to
	for _, f := range s.Fields.Fields {
		if f.WildCard != nil {
			if q := f.WildCard.Table.O; q != "" && q != alias {
				return nil, mysql.NewDefaultError(mysql.ER_BAD_TABLE_ERROR, q)
			}
			for i, c := range t.Columns {
				pl.columns = append(pl.columns, i)
				pl.fields = append(pl.fields, columnField(t, i, c.Name))
				names = append(names, c.Name)
			}
			continue
		}
		switch x := f.Expr.(type) {
		case *ast.ColumnNameExpr:
			c, err := column(t, alias, x.Name, "field list")
			if err != nil {
				return nil, err
			}
			name := f.AsName.O
			if name == "" {
				name = x.Name.Name.O
			}
			pl.columns = append(pl.columns, c)
			pl.fields = append(pl.fields, columnField(t, c, name))
			names = append(names, name)
		case *ast.AggregateFuncExpr:
			g, field, err := newAggregate(t, alias, x, fieldName(f))
			if err != nil {
				return nil, err
			}
			pl.aggregates = append(pl.aggregates, g)
			pl.fields = append(pl.fields, field)
		default:
			return nil, unsupported("expressions in the select list")
		}
	}
	if pl.aggregates != nil {
		if pl.columns != nil {
			return nil, unsupported("mixing aggregates and columns")
		}
		// One row needs neither sorting nor deduplication.
		pl.distinct, s = false, withoutOrder(s)
	}
	if pl.order, err = sortKeys(t, alias, s.OrderBy, pl.columns, names, s.Distinct); err != nil {
		return nil, err
	}
	if pl.access, err = p.access(t, alias, s.Where, nil, s.Limit); err != nil {
		return nil, err
	}
	if pl.point != nil {
		pl.order, pl.distinct = nil, false // at most one row
	}
	return pl, nil
}

func withoutOrder(s *ast.SelectStmt) *ast.SelectStmt {
	c := *s
	c.OrderBy = nil
	return &c
}

// sortKeys resolves ORDER BY. It returns nothing if rows arrive in that order.
func sortKeys(t *store.Table, alias string, by *ast.OrderByClause, columns []int, names []string, distinct bool) ([]sortKey, error) {
	if by == nil {
		return nil, nil
	}
	var keys []sortKey
	for _, item := range by.Items {
		k := sortKey{col: -1, desc: item.Desc}
		switch x := item.Expr.(type) {
		case *ast.PositionExpr:
			if x.P != nil {
				return nil, unsupported("parameters in ORDER BY")
			}
			if x.N < 1 || x.N > len(columns) {
				return nil, mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, item.Expr.(*ast.PositionExpr).Text(), "order clause")
			}
			k.col = columns[x.N-1]
		case *ast.ColumnNameExpr:
			// A bare name means a result column first, then a table column.
			if x.Name.Table.O == "" {
				for i, n := range names {
					if !strings.EqualFold(n, x.Name.Name.O) {
						continue
					}
					if k.col >= 0 && k.col != columns[i] {
						return nil, mysql.NewDefaultError(mysql.ER_NON_UNIQ_ERROR, n, "order clause")
					}
					k.col = columns[i]
				}
			}
			if k.col < 0 {
				var err error
				if k.col, err = column(t, alias, x.Name, "order clause"); err != nil {
					return nil, err
				}
			}
			if distinct && !slices.Contains(columns, k.col) {
				return nil, unsupported("ORDER BY columns that SELECT DISTINCT does not return")
			}
		default:
			return nil, unsupported("expressions in ORDER BY")
		}
		keys = append(keys, k)
	}
	// Rows arrive in primary key order; columns after a complete primary key
	// cannot change the order.
	for i, k := range keys {
		if i == len(t.PrimaryKey) {
			return nil, nil
		}
		if k.desc || k.col != t.PrimaryKey[i] {
			return keys, nil
		}
	}
	return nil, nil
}

func (p *selectPlan) run(tx *store.Txn, args []store.Value, serializable, binary bool) (*mysql.Result, error) {
	b := &resultBuilder{fields: p.fields, binary: binary}
	locking := p.locking || serializable
	if p.aggregates == nil && p.order == nil && !p.distinct {
		err := p.each(tx, args, locking, func(row store.Row) error {
			b.add(func(i int) store.Value { return row[p.columns[i]] })
			return nil
		})
		return b.result(), err
	}

	// LIMIT applies to the result below, not to the rows read.
	limit, err := rowCount(p.limit, args, math.MaxUint64)
	if err != nil {
		return nil, err
	}
	skip, err := rowCount(p.skip, args, 0)
	if err != nil {
		return nil, err
	}
	a := p.access
	a.limit, a.skip = nil, nil

	if p.aggregates != nil {
		totals := make([]total, len(p.aggregates))
		err := a.each(tx, args, locking, func(row store.Row) error {
			for i, g := range p.aggregates {
				totals[i].add(g, row)
			}
			return nil
		})
		if err != nil {
			return nil, err
		}
		if limit > 0 && skip == 0 {
			b.add(func(i int) store.Value { return totals[i].value(p.aggregates[i]) })
		}
		return b.result(), nil
	}

	var rows []keyedRow
	seen := map[string]struct{}{}
	var scratch []byte
	err = a.each(tx, args, locking, func(row store.Row) error {
		if p.distinct {
			scratch = scratch[:0]
			for _, c := range p.columns {
				scratch = appendWeight(scratch, row[c], false)
			}
			if _, dup := seen[string(scratch)]; dup {
				return nil
			}
			seen[string(scratch)] = struct{}{}
		}
		r := keyedRow{row: row}
		for _, k := range p.order {
			r.key = appendWeight(r.key, row[k.col], k.desc)
		}
		rows = append(rows, r)
		return nil
	})
	if err != nil {
		return nil, err
	}
	if p.order != nil {
		slices.SortStableFunc(rows, func(a, b keyedRow) int { return bytes.Compare(a.key, b.key) })
	}
	rows = rows[min(skip, uint64(len(rows))):]
	rows = rows[:min(limit, uint64(len(rows)))]
	for _, r := range rows {
		b.add(func(i int) store.Value { return r.row[p.columns[i]] })
	}
	return b.result(), nil
}

type keyedRow struct {
	key []byte
	row store.Row
}

// appendWeight appends an encoding of v whose bytes sort as MySQL sorts the
// values of one column: NULL first, integers by value, text by collation. Equal
// values have equal encodings, and none is a prefix of another.
func appendWeight(b []byte, v store.Value, desc bool) []byte {
	from := len(b)
	switch v.K {
	case store.Null:
		b = append(b, 0)
	case store.String:
		b = append(b, 1)
		text := len(b)
		b = collation.WeightString(b, []byte(v.S), 0)
		// Weights are 16 bits and never zero, so a zero weight ends the text.
		if (len(b)-text)%2 != 0 {
			panic("odd collation weight")
		}
		b = append(b, 0, 0)
	default:
		sign := byte(2)
		if v.K == store.Int && v.Int() < 0 {
			sign = 1
		}
		b = append(b, sign)
		for shift := 56; shift >= 0; shift -= 8 {
			b = append(b, byte(v.N>>shift))
		}
	}
	if desc {
		for i := from; i < len(b); i++ {
			b[i] = ^b[i]
		}
	}
	return b
}

type aggregateKind int

const (
	aggCount aggregateKind = iota
	aggSum
	aggMin
	aggMax
)

type aggregate struct {
	kind aggregateKind
	col  int // -1: COUNT(*)
}

func newAggregate(t *store.Table, alias string, x *ast.AggregateFuncExpr, name string) (aggregate, *mysql.Field, error) {
	g := aggregate{col: -1}
	kinds := map[string]aggregateKind{"count": aggCount, "sum": aggSum, "min": aggMin, "max": aggMax}
	kind, known := kinds[strings.ToLower(x.F)]
	if !known || x.Distinct || len(x.Args) != 1 {
		return g, nil, unsupported("aggregates other than COUNT, SUM, MIN and MAX of a column")
	}
	g.kind = kind
	if v, isValue := x.Args[0].(*driver.ValueExpr); isValue && kind == aggCount && v.Kind() != driver.KindNull {
		return g, valueField(name, store.IntValue(0)), nil // COUNT(*); the parser turns * into 1
	}
	arg, isColumn := x.Args[0].(*ast.ColumnNameExpr)
	if !isColumn {
		return g, nil, unsupported("aggregates of expressions")
	}
	var err error
	if g.col, err = column(t, alias, arg.Name, "field list"); err != nil {
		return g, nil, err
	}
	if kind == aggCount {
		return g, valueField(name, store.IntValue(0)), nil
	}
	c := t.Columns[g.col]
	if !c.Type.IsInteger() {
		return g, nil, unsupported("SUM, MIN and MAX of text")
	}
	w := wireTypes[c.Type]
	f := &mysql.Field{Name: []byte(name), Charset: collationBinary, Flag: mysql.BINARY_FLAG, Type: w.typ, ColumnLength: w.length}
	if kind == aggSum { // DECIMAL with 22 digits more than the column
		f.Type, f.ColumnLength = mysql.MYSQL_TYPE_NEWDECIMAL, w.length+22
	} else if c.Unsigned {
		f.Flag |= mysql.UNSIGNED_FLAG
	}
	return g, seal(f), nil
}

// total accumulates one aggregate.
type total struct {
	count int64
	sum   int64    // part of the sum that fits
	big   *big.Int // the rest, once sum would overflow
	best  store.Value
}

func (t *total) add(g aggregate, row store.Row) {
	if g.col < 0 {
		t.count++
		return
	}
	v := row[g.col]
	if v.IsNull() {
		return
	}
	t.count++
	switch g.kind {
	case aggSum:
		const quarter = 1 << 61 // adding two such numbers cannot overflow
		if n := v.Int(); (v.K == store.Int || v.N < quarter) && n < quarter && n > -quarter && t.sum < quarter && t.sum > -quarter {
			t.sum += n
			return
		}
		if t.big == nil {
			t.big = new(big.Int)
		}
		t.big.Add(t.big, bigInt(v))
		t.big.Add(t.big, big.NewInt(t.sum))
		t.sum = 0
	case aggMin:
		if t.count == 1 || store.CompareInt(v, t.best) < 0 {
			t.best = v
		}
	case aggMax:
		if t.count == 1 || store.CompareInt(v, t.best) > 0 {
			t.best = v
		}
	}
}

func (t *total) value(g aggregate) store.Value {
	switch {
	case g.kind == aggCount:
		return store.IntValue(t.count)
	case t.count == 0:
		return store.Value{} // NULL
	case g.kind != aggSum:
		return t.best
	}
	sum := big.NewInt(t.sum)
	if t.big != nil {
		sum.Add(sum, t.big)
	}
	return store.StringValue(sum.String()) // DECIMAL travels as text
}
