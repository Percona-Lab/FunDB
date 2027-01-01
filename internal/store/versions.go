package store

import (
	"bytes"
	"slices"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Versioning is set for system-versioned tables, which keep what rows were before.
//
// The past rows are among the index entries of the table, with an id for the rows
// and one for each index, so that whoever reads the current ones does not meet them.
// Their key is the primary key and the time at which they ended. All that is done
// with the keys of a table, such as removing them or keeping them for snapshots, is
// done with these too.
//
// The current rows have the time at which they began. The one at which they end is
// not stored: it is always EndOfTime.
type Versioning struct {
	ID    int64 `json:"id"`    // index id of the past rows
	Parts int64 `json:"parts"` // and of parts of large ones
	// Implicit tells that the table was made without naming the columns for the two
	// times. They are then found by name only.
	Implicit bool `json:"implicit,omitempty"`
}

// The values of Column.RowTime.
const (
	RowStart = "start"
	RowEnd   = "end"
)

// EndOfTime is when current rows end, the last moment that a TIMESTAMP of MariaDB can be.
var EndOfTime = DatetimeValue(time.Date(2106, 2, 7, 6, 28, 15, 999999000, time.UTC), 6)

// bindPast fills in what only versioned tables have.
func (t *Table) bindPast(ks keyspace) {
	t.past, t.main, t.start, t.end = nil, nil, -1, -1
	for i, c := range t.Columns {
		switch c.RowTime {
		case RowStart:
			t.start = i
		case RowEnd:
			t.end = i
		}
	}
	if t.Versioning == nil {
		return
	}
	if t.initial = slices.Clone(t.initial); t.initial == nil {
		t.initial = make(Row, len(t.Columns))
	}
	t.initial[t.end] = EndOfTime
	t.keyOnly[t.end] = true
	t.stored--

	p := *t
	p.main, p.Counting = t, NotCounted
	p.FullText, p.Triggers, p.ForeignKeys, p.Checks, p.encoded = nil, nil, nil, nil, nil
	p.rowPrefix, p.bigPrefix = ks.index(t.ID, t.Versioning.ID), ks.index(t.ID, t.Versioning.Parts)
	p.PrimaryKey = append(slices.Clone(t.PrimaryKey), t.end)
	p.inPK = slices.Clone(t.inPK)
	p.inPK[t.end] = true
	p.Indexes = nil
	for _, ix := range t.Indexes {
		x := *ix
		x.ID, x.Unique, x.Past, x.Holds = ix.Past, false, 0, nil
		x.prefix = ks.index(t.ID, x.ID)
		p.Indexes = append(p.Indexes, &x)
	}
	t.past = &p
}

// Past returns the table of the past rows of a versioned table, or nil. Its rows have the
// same columns.
func (t *Table) Past() *Table { return t.past }

// IsPast tells whether t is what Past returns.
func (t *Table) IsPast() bool { return t.main != nil }

// Main returns the table that has the current rows of t, a table of past ones.
func (t *Table) Main() *Table { return t.main }

// presentIndex is the reverse of PastIndex, for the table of the current rows.
func (t *Table) presentIndex(ix *Index) *Index {
	if ix == nil {
		return nil
	}
	i := slices.IndexFunc(t.Indexes, func(x *Index) bool { return x.Past == ix.ID })
	return t.Indexes[i]
}

// PresentIndex is the reverse of PastIndex, for a table of past rows.
func (t *Table) PresentIndex(ix *Index) *Index { return t.main.presentIndex(ix) }

// holds tells whether t, not the table of the current rows, has the key.
func (t *Table) holds(ix *Index, k fdb.Key) bool {
	prefix := t.rowPrefix
	if ix != nil {
		prefix = ix.prefix
	}
	return bytes.HasPrefix(k, prefix)
}

// RowTimes returns the positions of the columns that tell when a row began and ended,
// or -1.
func (t *Table) RowTimes() (start, end int) { return t.start, t.end }

// PastIndex returns the index of the past rows that is like ix, nil for nil.
func (t *Table) PastIndex(ix *Index) *Index {
	if ix == nil {
		return nil
	}
	i := slices.IndexFunc(t.past.Indexes, func(x *Index) bool { return x.ID == ix.Past })
	if i < 0 {
		return nil
	}
	return t.past.Indexes[i]
}

// PastRange returns where past rows are whose current ones would be in r, a range of ix.
func (t *Table) PastRange(ix *Index, r fdb.KeyRange) fdb.KeyRange {
	from, to := t.rowPrefix, t.past.rowPrefix
	if ix != nil {
		from, to = ix.prefix, t.PastIndex(ix).prefix
	}
	moved := func(k fdb.Key) fdb.Key {
		if !bytes.HasPrefix(k, from) { // the end of all
			return prefixRange(to).End.FDBKey()
		}
		return appendKey(to, k[len(from):]...)
	}
	return fdb.KeyRange{Begin: moved(r.Begin.FDBKey()), End: moved(r.End.FDBKey())}
}

// AddVersioning gives the definition what it needs to keep past rows. The columns for
// the times are there already.
func (t *Table) AddVersioning(implicit bool) {
	t.NextIndexID = max(t.NextIndexID, 1)
	t.Versioning = &Versioning{ID: t.NextIndexID, Parts: t.NextIndexID + 1, Implicit: implicit}
	t.NextIndexID += 2
	t.indexPast()
}

// indexPast gives ids to the indexes of past rows that have none.
func (t *Table) indexPast() {
	for _, ix := range t.Indexes {
		if t.Versioning == nil {
			ix.Past = 0
		} else if ix.Past == 0 {
			ix.Past = t.NextIndexID
			t.NextIndexID++
		}
	}
}

// pastParts lists the index ids that the past rows of t use.
func (t *Table) pastParts() (ids []int64) {
	if t.Versioning == nil {
		return nil
	}
	ids = []int64{t.Versioning.ID, t.Versioning.Parts}
	for _, ix := range t.Indexes {
		ids = append(ids, ix.Past)
	}
	return ids
}

// indexIDs lists the ids of all indexes and what is stored like one.
func (t *Table) indexIDs() (ids []int64) {
	for _, ix := range t.everyIndex() {
		ids = append(ids, ix.ID)
	}
	return append(ids, t.pastParts()...)
}

// clearPast removes what def, the new definition of cur, does not have any more.
func (t *Txn) clearPast(cur, def *Table) {
	kept := def.pastParts()
	for _, id := range cur.pastParts() {
		if !slices.Contains(kept, id) {
			epoch := int64(0)
			for _, ix := range cur.Indexes {
				if ix.Past == id {
					epoch = ix.Epoch
				}
			}
			t.clearIndex(cur, &Index{ID: id, Epoch: epoch})
		}
	}
}

// Versioned columns are those whose changes make a new version of the row.
func (t *Table) versionChanges(old, row Row) bool {
	for i, c := range t.Columns {
		if !c.Unversioned && i != t.start && i != t.end && old[i] != row[i] {
			return true
		}
	}
	return false
}

// next is the first moment after v.
func (v Value) next() Value {
	t := v.Time().Add(time.Microsecond)
	return DatetimeValue(t, 6)
}

// begin gives a new version of a row the time of the statement, unless it is not after what
// was there before: the clocks of servers differ. ended is when the last version ended.
func (b *Batch) begin(tab *Table, row Row, ended Value) {
	now := b.time()
	if !ended.IsNull() && now.N < ended.N {
		now = ended
	}
	row[tab.start], row[tab.end] = now, EndOfTime
}

// end stores the version old of a row that is no longer the current one and returns when it
// ended. A version that began with the same statement leaves nothing behind.
func (b *Batch) end(tab *Table, old Row) (at Value) {
	if b.ended == nil {
		b.ended = map[string]Value{}
	}
	now := make(Row, len(old))
	b.begin(tab, now, old[tab.start])
	at = now[tab.start]
	if at == old[tab.start] {
		if b.time() == at {
			b.ended[string(tab.RowKey(old))] = at
			return at
		}
		at = at.next() // it began later than this server thinks it is
	}
	past := slices.Clone(old)
	past[tab.end] = at
	b.putPast(tab, past)
	b.ended[string(tab.RowKey(old))] = at
	return at
}

// NewTime is called when a transaction of a source ends whose changes are applied together with
// those of the next one: these get a time of their own.
func (b *Batch) NewTime() {
	last := b.time()
	if b.now = DatetimeValue(time.Now().UTC(), 6); b.now.N <= last.N {
		b.now = last.next()
	}
}

// time is when the statement began.
func (b *Batch) time() Value {
	if b.now.IsNull() {
		if b.now = b.tx.Now; b.now.IsNull() {
			b.now = DatetimeValue(time.Now().UTC(), 6)
		}
	}
	return b.now
}

// putPast stores a past row.
func (b *Batch) putPast(tab *Table, row Row) {
	b.tx.use(tab)
	p := tab.past
	k := p.RowKey(row)
	val, parts := p.storedRow(p.EncodeRow(row, b.tx.packing()))
	b.put(k, val)
	for i, part := range parts {
		b.put(p.partKey(k, i), part)
	}
	for _, ix := range p.Indexes {
		k, v, _ := p.indexEntry(ix, row)
		b.putIndex(k, v)
	}
	if tab.Rewrite != nil {
		b.put(b.tx.db.touched(p, k), newMark())
	}
}

// lastRead is the pending answer to when the last version of a row ended.
type lastRead struct {
	known Value
	rows  fdb.RangeResult
	reads bool
}

// lastEnded asks when the row with key k ended that was there before.
func (b *Batch) lastEnded(tab *Table, k fdb.Key) lastRead {
	if v, own := b.ended[string(k)]; own {
		return lastRead{known: v}
	}
	view := b.tx.tr.Snapshot()
	if b.fresh == nil {
		b.fresh = map[*Table]bool{}
	}
	none, asked := b.fresh[tab]
	if !asked { // most tables that are being filled have no past
		b.tx.countRequests(1)
		kvs, err := view.GetRange(prefixRange(tab.past.rowPrefix), fdb.RangeOptions{Limit: 1}).GetSliceWithError()
		none = err == nil && len(kvs) == 0
		b.fresh[tab] = none
	}
	if none {
		return lastRead{}
	}
	b.tx.countRequests(1)
	r := prefixRange(appendKey(tab.past.rowPrefix, k[len(tab.rowPrefix):]...))
	return lastRead{reads: true, rows: view.GetRange(r, fdb.RangeOptions{Limit: 1, Reverse: true})}
}

func (r lastRead) get(tab *Table) (Value, error) {
	if !r.reads {
		return r.known, nil
	}
	kvs, err := r.rows.GetSliceWithError()
	if err != nil || len(kvs) == 0 {
		return Value{}, err
	}
	row, err := tab.past.KeyRow(kvs[0].Key)
	if err != nil {
		return Value{}, err
	}
	return row[tab.end], nil
}

// beginNew gives a row that is about to be inserted its time, unless it has one.
func (b *Batch) beginNew(tab *Table, row Row, last lastRead) error {
	if !row[tab.start].IsNull() {
		row[tab.end] = EndOfTime
		return nil
	}
	ended, err := last.get(tab)
	if err == nil {
		b.begin(tab, row, ended)
	}
	return err
}

// InsertPast stores a version of a row that has ended.
func (b *Batch) InsertPast(tab *Table, row Row) error {
	k := tab.past.RowKey(row)
	c := b.check(nil, k)
	if dup, err := b.taken(c.key, c.val); err != nil {
		return err
	} else if dup {
		if tab.Versioning.Implicit { // MariaDB does not name a column that nobody has
			return tab.duplicate(nil, row)
		}
		return tab.past.duplicate(nil, row)
	}
	b.putPast(tab, row)
	return nil
}

// PutPast stores a version of a row that has ended, or stores it again.
func (b *Batch) PutPast(tab *Table, row Row) { b.putPast(tab, row) }

// RemovePast removes a past row.
func (b *Batch) RemovePast(tab *Table, row Row) {
	b.tx.use(tab)
	p := tab.past
	k := p.RowKey(row)
	b.removePast(tab, k, row)
}

func (b *Batch) removePast(tab *Table, k fdb.Key, row Row) {
	p := tab.past
	b.put(k, nil)
	for i := range p.parts(row) {
		b.put(p.partKey(k, i), nil)
	}
	for _, ix := range p.Indexes {
		k, _, _ := p.indexEntry(ix, row)
		b.put(k, nil)
	}
	if tab.Rewrite != nil {
		b.put(b.tx.db.touched(p, k), newMark())
	}
}

// DeletePast removes the past rows from the key from on that ended before the given time,
// NULL for all. It stops after so many and returns where to go on, nil at the end.
func (b *Batch) DeletePast(tab *Table, before Value, from fdb.Key, limit int) (n int, next fdb.Key, err error) {
	b.tx.use(tab)
	p := tab.past
	r := prefixRange(p.rowPrefix)
	if from != nil {
		r.Begin = from
	}
	it := p.wholeRows(b.tx.tr.Snapshot(), b.tx.tr.Snapshot().GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll, Limit: limit}).Iterator(), nil)
	seen := 0
	for it.Advance() {
		kv, err := it.Get()
		if err != nil {
			return n, nil, err
		}
		seen++
		next = after(kv.Key)
		row, err := p.DecodeRow(kv.Key, kv.Value)
		if err != nil {
			return n, nil, err
		}
		if !before.IsNull() && row[tab.end].N >= before.N {
			continue
		}
		b.tx.relyOn(&span{begin: kv.Key})
		b.removePast(tab, kv.Key, row)
		if n++; b.size > maxCopy {
			return n, next, nil
		}
	}
	if seen < limit {
		next = nil
	}
	return n, next, nil
}

// ClearHistory removes past rows of a table in small transactions, see DeletePast.
func (d *DB) ClearHistory(schema, name string, id int64, before Value, unlogged bool) (total int, err error) {
	var from fdb.Key
	for {
		var next fdb.Key
		n := 0
		if err := d.persist(func() error {
			return d.update(func(t *Txn) error {
				t.Unlogged = unlogged
				c, err := t.Catalog()
				if err != nil {
					return err
				}
				tab := c.Table(schema, name)
				if tab == nil || tab.ID != id || tab.past == nil {
					return ErrTableChanged
				}
				if tab.Rewrite != nil && tab.Rewrite.Closing {
					return t.awaitRewrite(tab)
				}
				b := t.NewBatch()
				if n, next, err = b.DeletePast(tab, before, from, maxBackfill); err != nil {
					return err
				}
				if err := t.KeepReads(); err != nil {
					return err
				}
				b.Apply()
				return nil
			})
		}); err != nil {
			return total, err
		}
		if total += n; next == nil {
			return total, nil
		}
		from = next
	}
}

// checkVersions notes what the past rows of tab should have as index entries, and reports
// versions that overlap. began has when the current ones did.
func (t *Txn) checkVersions(tab *Table, want map[string][]byte, began map[string]Value) (bad []Violation, err error) {
	if tab.past == nil {
		return nil, nil
	}
	p, view := tab.past, t.tr.Snapshot()
	all := fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}
	kvs, err := view.GetRange(prefixRange(p.rowPrefix), all).GetSliceWithError()
	if err != nil {
		return nil, err
	}
	parts, err := view.GetRange(prefixRange(p.bigPrefix), all).GetSliceWithError()
	if err != nil {
		return nil, err
	}
	for _, kv := range parts {
		want[string(kv.Key)] = kv.Value
	}
	var last Row
	for _, kv := range kvs {
		want[string(kv.Key)] = kv.Value
	}
	for rows := p.wholeRows(view, &keyValues{list: kvs}, nil); rows.Advance(); {
		kv, err := rows.Get()
		if err != nil {
			return nil, err
		}
		if n, _ := partsOf(want[string(kv.Key)]); n > 0 {
			parts = parts[min(n, len(parts)):]
		}
		r, err := p.DecodeRow(kv.Key, kv.Value)
		if err != nil {
			return nil, err
		}
		for _, ix := range p.Indexes {
			k, v, _ := p.indexEntry(ix, r)
			want[string(k)] = v
		}
		if r[tab.start].N >= r[tab.end].N {
			bad = append(bad, Violation("a version that ends before it begins: "+describe(kv.Key)))
		}
		if last != nil && bytes.Equal(packValues(nil, last, tab.PrimaryKey), packValues(nil, r, tab.PrimaryKey)) && last[tab.end].N > r[tab.start].N {
			bad = append(bad, Violation("versions that overlap: "+describe(kv.Key)))
		}
		if at, found := began[string(tab.RowKey(r))]; found && at.N < r[tab.end].N {
			bad = append(bad, Violation("a version that overlaps the current one: "+describe(kv.Key)))
		}
		last = r
	}
	if len(parts) > 0 {
		bad = append(bad, Violation("parts of past rows that are gone"))
	}
	return bad, nil
}

// renewVersion keeps what the row old was if row, which has key k, is another version of it.
func (b *Batch) renewVersion(tab *Table, old, row Row, k fdb.Key, moved bool) error {
	if !tab.versionChanges(old, row) {
		row[tab.start], row[tab.end] = old[tab.start], EndOfTime
		return nil
	}
	ended := b.end(tab, old)
	if moved {
		last, err := b.lastEnded(tab, k).get(tab)
		if err != nil {
			return err
		}
		if !last.IsNull() && last.N > ended.N {
			ended = last
		}
	}
	b.begin(tab, row, ended)
	return nil
}

// rewritePast does for the past rows what rewrite does for the current ones, of which there
// were size bytes.
func (t *Txn) rewritePast(cur, def *Table, ch *Change, size int) error {
	kvs, err := t.tr.GetRange(prefixRange(cur.rowPrefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll, Limit: maxRewrite / 50}).GetSliceWithError()
	if err != nil {
		return err
	}
	if len(kvs) == maxRewrite/50 {
		return errTableTooBig
	}
	for rows := cur.wholeRows(t.tr.Snapshot(), &keyValues{list: kvs}, nil); rows.Advance(); {
		if t.weight > 2*maxRewrite {
			return errTableTooBig
		}
		kv, err := rows.Get()
		if err != nil {
			return err
		}
		enc := kv.Value
		row, err := cur.DecodeRow(kv.Key, enc)
		if err != nil {
			return err
		}
		if size += len(kv.Key) + max(len(enc), row.textBytes()); size > maxRewrite {
			return errTableTooBig
		}
		if row, err = ch.Convert(row); err != nil {
			return err
		}
		k := def.RowKey(row)
		val, parts := def.storedRow(def.EncodeRow(row, t.db.packing()))
		t.set(k, val)
		for i, p := range parts {
			t.set(def.partKey(k, i), p)
		}
		for _, ix := range def.Indexes {
			k, v, _ := def.indexEntry(ix, row)
			t.set(k, v)
		}
	}
	return nil
}
