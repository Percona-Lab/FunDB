package store

import (
	"bytes"
	"compress/flate"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"slices"
	"sort"
	"strings"
	"sync"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A partitioned table is divided into parts, each of which has a table id of its own for
// the keys of its rows, its index entries and the number of its rows. So a partition goes,
// or changes places with a table, when the definition changes, whatever its size. The id of
// the table itself has the counters for AUTO_INCREMENT and the keys of jobs.
//
// The definition of a table that is not partitioned, its keys and the way to them are the
// same as if there were no partitions.
//
// Within this package a part is a *Table too, with the definition of the whole table and
// the keys of the part, see Table.leaves. Batch, Txn.Scan and others find the part for
// each row or key and then work on it like on any table. What they tell others about, such
// as conflicts and the binary log, names the whole table, see Whole.

// Methods of partitioning.
const (
	ByRange = "RANGE"
	ByList  = "LIST"
	ByHash  = "HASH"
	ByKey   = "KEY"
)

// MaxPartitions is MySQL's limit for the parts of a table, subpartitions included.
const MaxPartitions = 8192

// Partitioning is how a table is divided.
type Partitioning struct {
	By    Division     `json:"by"`
	Sub   *Division    `json:"sub,omitempty"`
	Parts []*Partition `json:"parts"`
	// Interval is that of MariaDB's RANGE INTERVAL, which adds partitions by itself.
	Interval string `json:"interval,omitempty"`
}

// Division tells how to find the part for a row.
type Division struct {
	Method string `json:"method"`
	Linear bool   `json:"linear,omitempty"`
	// Algorithm is that of KEY: 1 is what MySQL 5.1 did, 0 and 2 what later versions do.
	Algorithm int `json:"algorithm,omitempty"`
	// MariaDB tells that KEY is as in MariaDB, which treats dates differently.
	MariaDB bool `json:"mariadb,omitempty"`
	// Expr is the expression of RANGE, LIST and HASH. Columns are those of the others.
	// KEY without columns takes the primary key or, if there is none, Chosen: a unique one.
	Expr    string   `json:"expr,omitempty"`
	Columns []string `json:"columns,omitempty"`
	Chosen  []string `json:"chosen,omitempty"`
	// Named tells that the names of the parts were given, and Counted that their number was.
	Named   bool `json:"named,omitempty"`
	Counted bool `json:"counted,omitempty"`
}

// Partition is a part of a table, or has several if there are subpartitions.
type Partition struct {
	Name string `json:"name"`
	ID   int64  `json:"id,omitempty"` // of its keys; 0 if it has subpartitions
	// Below is what the rows are less than, one value for each column. In has the values,
	// or lists of them, that belong to it. Rest is DEFAULT of MariaDB: all others.
	Below []Limit   `json:"below,omitempty"`
	In    [][]Value `json:"in,omitempty"`
	Rest  bool      `json:"rest,omitempty"`
	// Shown is how the definition has the values, if that is another way to write dates.
	Shown string `json:"shown,omitempty"`

	Comment string       `json:"comment,omitempty"`
	MaxRows uint64       `json:"max_rows,omitempty"`
	MinRows uint64       `json:"min_rows,omitempty"`
	Sub     []*Partition `json:"sub,omitempty"`

	// Layout is set if its rows were written under another definition, see Layout.
	Layout *Layout `json:"layout,omitempty"`
	// Unchecked tells that there may be rows that belong elsewhere.
	Unchecked bool `json:"unchecked,omitempty"`
}

// Limit is a value or, with Max, MAXVALUE.
type Limit struct {
	Value
	Max bool
}

type storedLimit struct {
	Value *Value `json:"value,omitempty"`
	Max   bool   `json:"max,omitempty"`
}

// MarshalJSON is here because Limit would have the one of Value.
func (l Limit) MarshalJSON() ([]byte, error) {
	if l.Max {
		return json.Marshal(storedLimit{Max: true})
	}
	return json.Marshal(storedLimit{Value: &l.Value})
}

// UnmarshalJSON reads what MarshalJSON has written.
func (l *Limit) UnmarshalJSON(b []byte) error {
	var x storedLimit
	err := json.Unmarshal(b, &x)
	if *l = (Limit{Max: x.Max}); x.Value != nil {
		l.Value = *x.Value
	}
	return err
}

// Layout tells what the columns and indexes of a table are called in the keys and values of
// a part that has been a table of its own. What it does not mention has the same number.
type Layout struct {
	Columns map[int]int           `json:"columns,omitempty"`
	Initial map[int]*Value        `json:"initial,omitempty"` // of those in Columns, by the id in the table
	Indexes map[int64]IndexLayout `json:"indexes,omitempty"`
}

// IndexLayout has the id and the epoch of an index.
type IndexLayout struct {
	ID    int64 `json:"id"`
	Epoch int64 `json:"epoch,omitempty"`
}

// Copy returns a copy whose parts can be changed.
func (p *Partitioning) Copy() *Partitioning {
	if p == nil {
		return nil
	}
	c := *p
	if p.Sub != nil {
		sub := *p.Sub
		c.Sub = &sub
	}
	copies := func(list []*Partition) (out []*Partition) {
		for _, x := range list {
			own := *x
			out = append(out, &own)
		}
		return out
	}
	c.Parts = copies(p.Parts)
	for _, x := range c.Parts {
		x.Sub = copies(x.Sub)
	}
	return &c
}

// Leaves returns the parts that have rows.
func (p *Partitioning) Leaves() (out []*Partition) {
	if p == nil {
		return nil
	}
	if p.Sub == nil {
		return p.Parts
	}
	for _, x := range p.Parts {
		out = append(out, x.Sub...)
	}
	return out
}

// Anew has all parts begin with new keys, once the definition is stored.
func (p *Partitioning) Anew() {
	for _, x := range p.Leaves() {
		x.ID, x.Layout, x.Unchecked = 0, nil, false
	}
}

func (p *Partitioning) ids() (out []int64) {
	for _, x := range p.Leaves() {
		out = append(out, x.ID)
	}
	return out
}

// Method returns the name of the method as information_schema shows it.
func (d *Division) String() string {
	s := d.Method
	if d.Linear {
		s = "LINEAR " + s
	}
	if d.ofColumns() {
		s += " COLUMNS"
	}
	return s
}

func (d *Division) ofColumns() bool {
	return d.Expr == "" && (d.Method == ByRange || d.Method == ByList)
}

// NoPartitionError is returned for a row that belongs to no partition.
type NoPartitionError struct{ Value string }

func (e *NoPartitionError) Error() string { return "Table has no partition for value " + e.Value }

// Errors about partitions.
var (
	ErrWrongPartition = errors.New("a row is in a partition that it does not belong to")
	ErrManyPartitions = errors.New("the definitions of the partitions are too large")
	errUnknownPart    = errors.New("keys of an unknown partition")
)

// PartitionFunction, set by package sql, returns what computes an expression for a row, and
// the columns that it needs.
var PartitionFunction func(t *Table, expr string) (func(Row) (Value, error), []int, error)

// divided is what follows from the partitioning of a table. It is worked out when it is
// needed first.
type divided struct {
	once     sync.Once
	err      error
	leaves   []*Table
	at       map[int64]int
	byID     []*Table // in the order of their keys
	base     int      // how long the prefix of the keyspace is
	rows     []byte   // the prefix that the keys of all rows have
	ks       keyspace
	each     int // subpartitions of a partition
	main     *divider
	sub      *divider
	checking bool // some part is not checked
}

// Divided reports whether the table has partitions.
func (t *Table) Divided() bool { return t.divided != nil }

// Whole returns the table that t is a part of, or t itself.
func (t *Table) Whole() *Table {
	if t.whole != nil {
		return t.whole
	}
	return t
}

// Part returns which part of a table t is.
func (t *Table) Part() int { return t.part }

func (t *Table) division() *divided {
	d := t.divided
	d.once.Do(func() { d.err = d.build(t) })
	return d
}

func (d *divided) build(t *Table) error {
	p := t.Partitioning
	d.each, d.at = 1, map[int64]int{}
	if p.Sub != nil {
		d.each = len(p.Parts[0].Sub)
	}
	var from map[int64]bool
	if t.Rewrite != nil {
		from = inRuns(t.Rewrite.From, p.ids())
	}
	for i, x := range p.Leaves() {
		l := *t
		l.ID, l.whole, l.part, l.Partitioning, l.divided = x.ID, t, i, nil, nil
		if t.Rewrite != nil && !from[x.ID] {
			l.Rewrite = nil
		}
		if l.unchecked = x.Unchecked; x.Unchecked {
			d.checking = true
		}
		l.rowPrefix, l.bigPrefix = d.ks.rows(x.ID), d.ks.big(x.ID)
		if x.Layout != nil {
			l.lay(x.Layout)
		}
		for _, list := range []*[]*Index{&l.Indexes, &l.FullText} {
			*list = slices.Clone(*list)
			for i, ix := range *list {
				own := *ix
				if x.Layout != nil {
					if as, other := x.Layout.Indexes[ix.ID]; other {
						own.ID, own.Epoch = as.ID, as.Epoch
					}
				}
				own.prefix = d.ks.index(x.ID, own.ID)
				(*list)[i] = &own
			}
		}
		d.at[x.ID] = i
		d.leaves = append(d.leaves, &l)
	}
	d.byID = slices.Clone(d.leaves)
	slices.SortFunc(d.byID, func(a, b *Table) int { return int(a.ID - b.ID) })
	var err error
	if d.main, err = newDivider(t, &p.By, p.Parts, len(p.Parts)); err == nil && p.Sub != nil {
		d.sub, err = newDivider(t, p.Sub, nil, d.each)
	}
	return err
}

// lay gives columns the numbers that they have in the values of a part.
func (t *Table) lay(as *Layout) {
	t.Columns = slices.Clone(t.Columns)
	t.byID, t.initial = make(map[int]int, len(t.Columns)), nil
	for i, c := range t.Columns {
		if id, other := as.Columns[c.ID]; other {
			own := *c
			own.ID, own.Initial = id, as.Initial[c.ID]
			t.Columns[i], c = &own, &own
		}
		t.byID[c.ID] = i
		if c.Initial != nil {
			if t.initial == nil {
				t.initial = make(Row, len(t.Columns))
			}
			t.initial[i] = *c.Initial
		}
	}
}

// layoutOf returns the layout for a part of table t that has the keys and values of table o,
// whose columns and indexes are the same in this order.
func layoutOf(t, o *Table) *Layout {
	l := &Layout{Columns: map[int]int{}, Initial: map[int]*Value{}, Indexes: map[int64]IndexLayout{}}
	other := false
	for i, c := range t.Columns {
		x := o.Columns[i]
		other = other || x.ID != c.ID || x.Initial != c.Initial && (x.Initial == nil || c.Initial == nil || *x.Initial != *c.Initial)
		if l.Columns[c.ID] = x.ID; x.Initial != nil {
			l.Initial[c.ID] = x.Initial
		}
	}
	for _, ix := range t.Indexes {
		x := o.Index(ix.Name)
		other = other || x.ID != ix.ID || x.Epoch != ix.Epoch
		l.Indexes[ix.ID] = IndexLayout{x.ID, x.Epoch}
	}
	if !other {
		return nil
	}
	return l
}

// Leaves returns the parts of a table, or the table itself if it has none.
func (t *Table) Leaves() []*Table {
	if t.divided == nil {
		return []*Table{t}
	}
	return t.division().leaves
}

// inOrder returns the parts in the order of their keys.
func (t *Table) inOrder() []*Table {
	if t.divided == nil {
		return []*Table{t}
	}
	return t.division().byID
}

// leafAt returns the part that a key belongs to.
func (t *Table) leafAt(k fdb.Key) *Table {
	d := t.division()
	if len(k) > d.base {
		if p, ok := partOf(k[d.base:]); ok {
			if i, known := d.at[p.table]; known {
				return d.leaves[i]
			}
		}
	}
	return nil
}

// indexOf returns the index of a part for that of the whole table.
func (t *Table) indexOf(ix *Index) *Index {
	if ix == nil || t.whole == nil {
		return ix
	}
	if i := slices.IndexFunc(t.whole.Indexes, func(x *Index) bool { return x == ix || x.ID == ix.ID }); i >= 0 {
		return t.Indexes[i]
	}
	return ix
}

// ofWhole is the reverse of indexOf.
func (t *Table) ofWhole(ix *Index) *Index {
	if ix == nil || t.whole == nil {
		return ix
	}
	if i := slices.IndexFunc(t.Indexes, func(x *Index) bool { return x.ID == ix.ID }); i >= 0 {
		return t.whole.Indexes[i]
	}
	return ix
}

// Locate returns which part a row belongs to.
func (t *Table) Locate(row Row) (int, error) {
	d := t.division()
	if d.err != nil {
		return 0, d.err
	}
	n, err := d.main.find(row)
	if err != nil || d.sub == nil {
		return n, err
	}
	m, err := d.sub.find(row)
	return n*d.each + m, err
}

// leaf returns the part that a row belongs to.
func (t *Table) leaf(row Row) (*Table, error) {
	if t.divided == nil {
		return t, nil
	}
	n, err := t.Locate(row)
	if err != nil {
		return nil, err
	}
	return t.divided.leaves[n], nil
}

// leavesOf returns the part of each row, or nil if the table has no parts.
func (t *Table) leavesOf(rows []Row) ([]*Table, error) {
	if t.divided == nil {
		return nil, nil
	}
	out := make([]*Table, len(rows))
	for i, row := range rows {
		l, err := t.leaf(row)
		if err != nil {
			return nil, err
		}
		out[i] = l
	}
	return out, nil
}

// leafOfKey returns the part that would have the row with a primary key, or nil if there
// is none.
func (t *Table) leafOfKey(pk []Value) (*Table, error) {
	row := make(Row, len(t.Columns))
	for i, c := range t.PrimaryKey {
		if t.Columns[c].Hidden {
			return nil, errors.New("the hidden key does not tell the partition")
		}
		row[c] = t.Columns[c].normal(pk[i])
	}
	l, err := t.leaf(row)
	var none *NoPartitionError
	if errors.As(err, &none) {
		return nil, nil
	}
	return l, err
}

// Rebase moves a range of the keys of index ix, or of the rows, as ScanRange returns it for
// the whole table, to a part.
func (t *Table) Rebase(ix *Index, r fdb.KeyRange, part int) fdb.KeyRange {
	l := t.Leaves()[part]
	from, to := t.rowPrefix, l.rowPrefix
	if ix != nil {
		from, to = ix.prefix, l.indexOf(ix).prefix
	}
	return fdb.KeyRange{Begin: appendKey(to, r.Begin.FDBKey()[len(from):]...), End: appendKey(to, r.End.FDBKey()[len(from):]...)}
}

// has tells whether k is the key of a row, or of an entry of an index.
func (t *Table) has(k fdb.Key) bool { return t.leafAt(k) != nil }

// holding returns what the row with key k belongs to: a part, or the table itself if it
// has none.
func (t *Table) holding(k fdb.Key) *Table {
	if t.divided == nil {
		return t
	}
	return t.leafAt(k)
}

// rowPart is what identifies the row with key k within the table, and rowAt the reverse.
func (t *Table) rowPart(k fdb.Key) []byte {
	if w := t.Whole(); w.divided != nil {
		return k[len(w.divided.rows):]
	}
	return k[len(t.rowPrefix):]
}

func (t *Table) rowAt(part []byte) fdb.Key {
	if w := t.Whole(); w.divided != nil {
		return appendKey(w.divided.rows, part...)
	}
	return appendKey(t.rowPrefix, part...)
}

// rowsFrom returns the rows to read next by whoever reads the whole table in steps, in the
// order of the keys: those of one part from key next on, or from the first one if that is
// nil. then is where to go on after them, nil at the end. Parts that are added in the
// meantime come last, and it does not matter if some go.
func (t *Table) rowsFrom(next fdb.Key) (leaf *Table, r fdb.KeyRange, then fdb.Key) {
	list := t.inOrder()
	for i, l := range list {
		r = prefixRange(l.rowPrefix)
		if next != nil && bytes.Compare(next, r.End.FDBKey()) >= 0 && i+1 < len(list) {
			continue
		}
		if next != nil && bytes.Compare(next, r.Begin.FDBKey()) > 0 {
			r.Begin = next
		}
		if next != nil && bytes.Compare(next, r.End.FDBKey()) > 0 {
			r.Begin = r.End // there were more parts
		}
		if leaf = l; i+1 < len(list) {
			then = prefixRange(list[i+1].rowPrefix).Begin.FDBKey()
		}
		break
	}
	return leaf, r, then
}

// rowRanges returns the ranges of all rows. Parts whose ids follow each other share one.
func (t *Table) rowRanges() (out []fdb.KeyRange) {
	if t.divided == nil {
		return []fdb.KeyRange{prefixRange(t.rowPrefix)}
	}
	ks := t.divided.ks
	for _, run := range idRuns(t.Partitioning.ids()) {
		out = append(out, ks.span("r", run))
	}
	return out
}

// rangesFor returns the ranges of the rows that have to be written again for a new
// definition. The others are in parts that it still has.
func (t *Table) rangesFor(def *Table) (out []fdb.KeyRange) {
	if t.divided == nil {
		return t.rowRanges()
	}
	for _, run := range idRuns(idsOf(goneParts(t, def))) {
		out = append(out, t.divided.ks.span("r", run))
	}
	return out
}

// span covers what kind of keys the ids of a run have.
func (k keyspace) span(kind string, run [2]int64) fdb.KeyRange {
	return fdb.KeyRange{Begin: prefixRange(k.key(kind, run[0])).Begin, End: prefixRange(k.key(kind, run[1])).End}
}

// idRuns returns ids that follow each other as the first and the last of them.
func idRuns(ids []int64) (out [][2]int64) {
	ids = slices.Clone(ids)
	slices.Sort(ids)
	for _, id := range ids {
		if n := len(out); n > 0 && out[n-1][1] >= id-1 {
			out[n-1][1] = id
		} else {
			out = append(out, [2]int64{id, id})
		}
	}
	return out
}

// inRuns returns which of ids are in a run.
func inRuns(list [][2]int64, ids []int64) map[int64]bool {
	out := map[int64]bool{}
	for _, id := range ids {
		i := sort.Search(len(list), func(i int) bool { return list[i][1] >= id })
		if i < len(list) && list[i][0] <= id {
			out[id] = true
		}
	}
	return out
}

// divider finds the part for a row by one of the methods.
type divider struct {
	by    *Division
	table *Table
	cols  []int
	eval  func(Row) (Value, error) // nil: by the columns
	count int
	mask  uint64 // of LINEAR
	below []Limit
	keys  [][]byte // instead, for several columns
	in    map[string]int
	rest  int // of DEFAULT, or -1
}

// ColumnsOf returns the positions of the columns that decide about the part.
func (t *Table) ColumnsOf(d *Division) (out []int) {
	names := d.Columns
	if d.Method == ByKey && len(names) == 0 {
		if names = d.Chosen; names == nil {
			return t.PrimaryKey
		}
	}
	for _, n := range names {
		out = append(out, t.Column(n))
	}
	return out
}

func newDivider(t *Table, by *Division, parts []*Partition, count int) (*divider, error) {
	d := &divider{by: by, table: t, count: count, rest: -1}
	for d.mask = 1; d.mask < uint64(count); d.mask *= 2 {
	}
	d.mask--
	if by.Expr != "" {
		var err error
		if d.eval, d.cols, err = PartitionFunction(t, by.Expr); err != nil {
			return nil, err
		}
	} else {
		d.cols = t.ColumnsOf(by)
		if slices.Contains(d.cols, -1) {
			return nil, errors.New("a partitioning column does not exist")
		}
	}
	for i, p := range parts {
		switch {
		case by.Method == ByRange && d.eval != nil:
			d.below = append(d.below, p.Below[0])
		case by.Method == ByRange:
			d.keys = append(d.keys, d.limit(p.Below))
		case p.Rest:
			d.rest = i
		}
		if by.Method == ByList {
			if d.in == nil {
				d.in = map[string]int{}
			}
			for _, vals := range p.In {
				d.in[string(d.pack(vals))] = i
			}
		}
	}
	return d, nil
}

// pack returns what rows with the same values have in common. It sorts as they do.
func (d *divider) pack(vals []Value) []byte {
	tup := make(tuple.Tuple, len(vals))
	for i, v := range vals {
		tup[i] = v.keyElement()
	}
	return tup.Pack()
}

func (d *divider) limit(list []Limit) []byte {
	vals := []Value{}
	for _, x := range list {
		if x.Max {
			return append(d.pack(vals), 0xff)
		}
		vals = append(vals, x.Value)
	}
	return d.pack(vals)
}

func (d *divider) values(row Row) []Value {
	vals := make([]Value, len(d.cols))
	for i, c := range d.cols {
		vals[i] = d.table.Columns[c].normal(row[c])
	}
	return vals
}

// normal returns a value of the column as a row has it, whose Kind and Scale can be
// different in a condition.
func (c *Column) normal(v Value) Value {
	switch {
	case v.IsNull():
	case c.Type.IsInteger() && v.IsInteger():
		if v.K == Int && c.Unsigned && int64(v.N) >= 0 {
			v.K = Uint
		} else if v.K == Uint && !c.Unsigned && int64(v.N) >= 0 {
			v.K = Int
		}
	case v.IsTime():
		if v.K = Datetime; c.Type == DateType {
			v = v.ToDate()
		} else {
			v.Scale = uint8(c.Scale)
		}
	case v.K == String && !c.Binary:
		v = v.Collated(c.Collation)
	case v.K == Float && c.Type.IsFloat():
		return c.FloatValue(v.Float())
	}
	return v
}

func (d *divider) find(row Row) (int, error) {
	if d.eval != nil {
		v, err := d.eval(row)
		if err != nil {
			return 0, err
		}
		return d.of(v)
	}
	if d.by.Method == ByKey {
		return d.hashed(int64(keyHash(d.table, d.cols, row, d.by))), nil
	}
	return d.ofValues(d.values(row))
}

// of returns the part for a value of the expression.
func (d *divider) of(v Value) (int, error) {
	switch d.by.Method {
	case ByHash:
		return d.hashed(int64(v.N)), nil // 0 for NULL
	case ByRange:
		if v.IsNull() {
			return 0, nil
		}
		n := sort.Search(len(d.below), func(i int) bool { return d.below[i].Max || CompareInt(v, d.below[i].Value) < 0 })
		if n == len(d.below) {
			return 0, &NoPartitionError{v.String()}
		}
		return n, nil
	}
	return d.ofValues([]Value{v})
}

func (d *divider) ofValues(vals []Value) (int, error) {
	key := d.pack(vals)
	if d.by.Method == ByRange {
		n := sort.Search(len(d.keys), func(i int) bool { return bytes.Compare(key, d.keys[i]) < 0 })
		if n < len(d.keys) {
			return n, nil
		}
	} else if n, known := d.in[string(key)]; known {
		return n, nil
	} else if d.rest >= 0 {
		return d.rest, nil
	}
	if d.eval == nil {
		return 0, &NoPartitionError{"from column_list"}
	}
	return 0, &NoPartitionError{vals[0].String()}
}

func (d *divider) hashed(h int64) int {
	if d.by.Linear {
		n := uint64(h) & d.mask
		if n >= uint64(d.count) {
			n = uint64(h) & (d.mask >> 1)
		}
		return int(n)
	}
	n := h % int64(d.count)
	return int(max(n, -n))
}

// encodeTable returns a definition as it is stored. FoundationDB limits the size of a
// value, so those with very many partitions are compressed.
func encodeTable(def *Table) ([]byte, error) {
	b, err := json.Marshal(def)
	if err != nil || def.Partitioning == nil || len(b) < 16<<10 {
		return b, err
	}
	out := bytes.NewBuffer([]byte{1})
	w, _ := flate.NewWriter(out, flate.DefaultCompression)
	if _, err = w.Write(b); err == nil {
		err = w.Close()
	}
	if err == nil && out.Len() > partSize {
		err = ErrManyPartitions
	}
	return out.Bytes(), err
}

func decodeTable(b []byte, def *Table) error {
	if len(b) > 0 && b[0] == 1 {
		var err error
		if b, err = io.ReadAll(flate.NewReader(bytes.NewReader(b[1:]))); err != nil {
			return err
		}
	}
	return json.Unmarshal(b, def)
}

// anew has all parts of a definition that is to be stored begin with new keys.
func (t *Table) anew() {
	if t.Partitioning != nil {
		t.Partitioning = t.Partitioning.Copy()
		t.Partitioning.Anew()
	}
}

// partIDs gives new parts their ids.
func (t *Txn) partIDs(def *Table) error {
	n := 0
	for _, x := range def.Partitioning.Leaves() {
		if x.ID == 0 {
			n++
		}
	}
	if n == 0 {
		return nil
	}
	def.Partitioning = def.Partitioning.Copy()
	id, err := t.allocateIDs(n)
	if err != nil {
		return err
	}
	for _, x := range def.Partitioning.Leaves() {
		if x.ID == 0 {
			x.ID = id
			id++
		}
	}
	return nil
}

// goneParts returns the parts of a that b does not have.
func goneParts(a, b *Table) (out []*Table) {
	kept := map[int64]bool{b.ID: b.Partitioning == nil}
	for _, id := range b.Partitioning.ids() {
		kept[id] = true
	}
	for _, l := range a.Leaves() {
		if !kept[l.ID] {
			out = append(out, l)
		}
	}
	return out
}

// newParts returns the ids of the parts of b that a does not have.
func newParts(a, b *Table) (out []int64) {
	had := inRuns(idRuns(a.Partitioning.ids()), b.Partitioning.ids())
	for _, id := range b.Partitioning.ids() {
		if !had[id] {
			out = append(out, id)
		}
	}
	return out
}

func idsOf(list []*Table) (out []int64) {
	for _, l := range list {
		out = append(out, l.ID)
	}
	return out
}

// clearParts removes what is stored for parts, now or once no snapshot needs it.
func (t *Txn) clearParts(ids []int64) {
	s := t.catalog.snapshots
	var now []int64
	for _, id := range ids {
		if s.has(id) {
			t.set(t.db.ks.grave(s.Last, id), nil)
		} else {
			now = append(now, id)
		}
	}
	ks := t.db.ks
	for _, run := range idRuns(now) {
		if run[0] == run[1] {
			t.clearStored(run[0])
			continue
		}
		for _, kind := range []string{"r", "b", "i", "c", "w"} {
			t.clearRange(ks.span(kind, run))
		}
		for _, single := range []func(int64) fdb.Key{ks.autoIncrement, ks.flipped, ks.counted} {
			t.clearRange(fdb.KeyRange{Begin: single(run[0]), End: after(single(run[1]))})
		}
		t.clearRange(fdb.KeyRange{Begin: ks.autoIncrement(-run[1]), End: after(ks.autoIncrement(-run[0]))})
	}
}

// PartState describes a part of a table.
type PartState struct {
	Rows, Data, Indexes int64
}

// PartStates estimates the size of each part of a table.
func (t *Txn) PartStates(tab *Table) (out []PartState, err error) {
	leaves := tab.Leaves()
	out = make([]PartState, len(leaves))
	view, ks := t.tr.Snapshot(), t.db.ks
	counts, err := t.db.storedParts(view, tab, nil)
	if err != nil {
		return nil, err
	}
	for from := 0; from < len(leaves); from += 1000 {
		part := leaves[from:min(from+1000, len(leaves))]
		sizes := make([][3]fdb.FutureInt64, len(part))
		for i, l := range part {
			for j, prefix := range [][]byte{l.rowPrefix, l.bigPrefix, ks.indexes(l.ID)} {
				sizes[i][j] = view.GetEstimatedRangeSizeBytes(prefixRange(prefix))
			}
		}
		for i, l := range part {
			var n [3]int64
			for j := range n {
				if n[j], err = sizes[i][j].Get(); err != nil {
					return nil, err
				}
			}
			out[from+i] = PartState{counts[l.ID], n[0] + n[1], n[2]}
		}
	}
	return out, nil
}

// counts tells whether id is that of one of the parts, nil for all.
func (t *Table) counts(id int64, parts []int) bool {
	if t.divided == nil {
		return false
	}
	at, known := t.division().at[id]
	return known && (parts == nil || slices.Contains(parts, at))
}

// storedParts returns the number of rows of parts as it is stored, by id.
func (d *DB) storedParts(view fdb.Snapshot, tab *Table, parts []int) (map[int64]int64, error) {
	ids := tab.Partitioning.ids()
	if parts != nil {
		all := ids
		ids = nil
		for _, i := range parts {
			ids = append(ids, all[i])
		}
	}
	var reads []fdb.RangeResult
	for _, run := range idRuns(ids) {
		reads = append(reads, view.GetRange(d.ks.span("c", run), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}))
	}
	out := map[int64]int64{}
	prefix := len(d.ks.key("c"))
	for _, r := range reads {
		kvs, err := r.GetSliceWithError()
		if err != nil {
			return nil, err
		}
		for _, kv := range kvs {
			id, _, ok := tupleInt(kv.Key[prefix:])
			n, err := countOf(kv.Value)
			if !ok || err != nil {
				return nil, errCorruptRow
			}
			out[id] += n
		}
	}
	return out, nil
}

// partName is for messages.
func (t *Table) partName() string {
	if t.whole == nil {
		return t.Name
	}
	p := t.whole.Partitioning
	if p.Sub == nil {
		return fmt.Sprintf("%s, partition %s", t.Name, p.Parts[t.part].Name)
	}
	each := len(p.Parts[0].Sub)
	return fmt.Sprintf("%s, partition %s", t.Name, p.Parts[t.part/each].Sub[t.part%each].Name)
}

// PartsNamed returns the parts that belong to a partition or subpartition, or nil if there
// is none with that name.
func (t *Table) PartsNamed(name string) (out []int) {
	p := t.Partitioning
	each := 1
	if p.Sub != nil {
		each = len(p.Parts[0].Sub)
	}
	for i, x := range p.Parts {
		if strings.EqualFold(x.Name, name) {
			for j := range each {
				out = append(out, i*each+j)
			}
			return out
		}
		for j, y := range x.Sub {
			if strings.EqualFold(y.Name, name) {
				return []int{i*each + j}
			}
		}
	}
	return nil
}

// EachRow calls fn for the rows of a part, in small transactions, until it returns false.
func (d *DB) EachRow(tab *Table, part int, fn func(Row) (bool, error)) error {
	r := prefixRange(tab.Leaves()[part].rowPrefix)
	for more := true; more; {
		var rows []Row
		next := r.Begin.FDBKey()
		err := d.quiet().update(func(t *Txn) error {
			rows, next, more = nil, nil, false
			leaf := tab.Leaves()[part]
			view, size := t.tr.Snapshot(), 0
			it := view.GetRange(r, fdb.RangeOptions{Limit: maxBackfill, Mode: fdb.StreamingModeWantAll}).Iterator()
			for it.Advance() {
				kv, err := it.Get()
				if err != nil {
					return err
				}
				enc, err := leaf.complete(view, kv.Key, kv.Value)
				if err != nil {
					return err
				}
				row, err := leaf.DecodeRow(kv.Key, enc)
				if err != nil {
					return err
				}
				rows, next = append(rows, row), after(kv.Key)
				if size += len(kv.Key) + max(len(enc), row.textBytes()); len(rows) == maxBackfill || size > maxCopy {
					more = true
					return nil
				}
			}
			return nil
		})
		if err != nil {
			return err
		}
		for _, row := range rows {
			if again, err := fn(row); err != nil || !again {
				return err
			}
		}
		if more {
			r.Begin = next
		}
	}
	return nil
}
