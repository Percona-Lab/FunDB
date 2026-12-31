package store

import (
	"bytes"
	"crypto/rand"
	"encoding/binary"
	"encoding/json"
	"errors"
	"math"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Rewrite is a change of a table that converts all its rows while the table
// stays in use. The new rows go to a table with an id of its own:
//
//  1. The definition gets a Rewrite. From then on whoever writes a row also marks
//     its key as touched. Those that have not seen the new definition cannot
//     commit, like with any other DDL statement.
//  2. The rows are copied in small transactions.
//  3. Touched rows are copied again until few are left.
//  4. With Closing set, writers wait. The last touched rows are copied and the
//     new definition replaces the old one, which takes some ten milliseconds.
//
// None of this conflicts with writers. A mark is a random value that is removed
// only if it is still the one that was read, so a row that changes in the
// meantime stays marked.
//
// If the server stops, a Caretaker of another one undoes the change.
type Rewrite struct {
	ID      int64 `json:"id"` // of the new table
	Closing bool  `json:"closing,omitempty"`
}

const (
	maxCopy    = 1 << 20 // bytes of rows in one transaction
	maxCatchUp = 500     // touched rows in one transaction
	// Writers have to wait for the last touched rows, so there should be few. If
	// they do not get fewer, maxPasses is when to go on nevertheless.
	fewTouched = 500
	maxPasses  = 20

	rewriteWait    = 5 * time.Millisecond
	rewriteTimeout = 20 * time.Second
	maxPersist     = 10
)

// The keys of a job follow the id of the new table:
//
//	"t", old key          mark of a touched row
//	"n", old key          key of the row in the new table, if keys change
//	"o", new key          the reverse
//	"pt", "pn", "po"      the same for past rows, see versions.go
//	"b"                   sign of life
//	"i", index id         sign of life of building an index, see indexBeat
func (k keyspace) jobPart(id int64, part string, key []byte) fdb.Key {
	return append(k.key("w", id, part), key...)
}

// touched returns the mark for row key k of a table that is being rewritten.
func (d *DB) touched(tab *Table, k fdb.Key) fdb.Key {
	part := "t"
	if tab.main != nil {
		part = "pt"
	}
	return d.ks.jobPart(tab.Rewrite.ID, part, k[len(tab.rowPrefix):])
}

func newMark() []byte {
	b := make([]byte, 8)
	rand.Read(b)
	return b
}

// awaitRewrite waits until a rewrite of the table has ended and returns the
// error for a transaction that has used the old definition.
func (t *Txn) awaitRewrite(tab *Table) error {
	key := t.db.ks.table(tab.Schema, tab.Name)
	for begin := time.Now(); time.Since(begin) < rewriteTimeout; {
		select {
		case <-t.Stop:
			return ErrInterrupted
		case <-time.After(rewriteWait):
		}
		var now []byte
		if err := t.db.update(func(x *Txn) (err error) {
			now, err = x.tr.Snapshot().Get(key).Get()
			return err
		}); err != nil {
			return err
		}
		if !bytes.Equal(now, tab.encoded) {
			break
		}
	}
	return fdb.Error{Code: ErrNotCommitted}
}

// persist repeats a step of a long job that fails because of the state of the
// cluster. It must not matter if the step has succeeded nevertheless.
func (d *DB) persist(step func() error) error {
	for try := 1; ; try++ {
		if d.stopped != nil {
			if err := d.stopped(); err != nil {
				return err
			}
		}
		err := step()
		var fe fdb.Error
		if err == nil || !errors.As(err, &fe) || try == maxPersist {
			return err
		}
		if err := d.pause(time.Duration(try) * 100 * time.Millisecond); err != nil {
			return err
		}
	}
}

type rewriter struct {
	d        *DB
	old, new *Table
	ch       *Change
	same     bool      // rows keep their keys
	largest  uint64    // number given to a row as its hidden key
	past     *rewriter // of the past rows of a versioned table, or nil
	of       *rewriter // for that one: the other
}

// part is jobPart for the rows of w.
func (w *rewriter) part(name string, key []byte) fdb.Key {
	if w.of != nil {
		name = "p" + name
	}
	return w.d.ks.jobPart(w.new.ID, name, key)
}

// rewriteOnline does what AlterTable does for tables of any size.
func (d *DB) rewriteOnline(schema, name string, fn func(*Table) (*Change, error)) error {
	var w *rewriter
	err := d.quiet().ddl(func(t *Txn, c *Catalog) error {
		w = nil
		cur := c.Table(schema, name)
		if cur == nil {
			return ErrNoTable
		}
		if cur.Rewrite != nil || cur.building() {
			return errTableBusy
		}
		ch, err := fn(cur)
		if err != nil || ch.Convert == nil {
			return err
		}
		if cur.LogCopy == LogCopying {
			return ErrLogCopying
		}
		if err := t.renew(ch.Def); err != nil {
			return err
		}
		ch.Def.bind(d.ks, schema, name)
		old, err := t.remark(cur, &Rewrite{ID: ch.Def.ID})
		w = &rewriter{d: d, old: old, new: ch.Def, ch: ch, same: sameKeys(cur, ch.Def)}
		if old != nil && old.past != nil && ch.Def.past != nil {
			w.past = &rewriter{d: d, old: old.past, new: ch.Def.past, ch: ch, same: w.same, of: w}
		}
		return err
	})
	if err == nil && w == nil {
		return d.AlterTable(schema, name, fn) // somebody else has changed the rows
	}
	if w == nil {
		return err
	}
	if err == nil {
		err = w.run()
	}
	if err != nil {
		// Whatever this leaves behind is up to a Caretaker.
		_ = d.abandon(w.old.ID, w.new.ID)
	}
	return err
}

// renew gives a definition another table id.
func (t *Txn) renew(def *Table) error {
	created := def.Created
	err := t.newTableID(def)
	def.Created = created
	return err
}

// remark changes the state of a rewrite and returns the new definition.
func (t *Txn) remark(cur *Table, r *Rewrite) (*Table, error) {
	def := cur.copied()
	def.Rewrite = r
	b, err := json.Marshal(def)
	if err != nil {
		return nil, err
	}
	t.set(t.db.ks.table(cur.Schema, cur.Name), b)
	def.bind(t.db.ks, cur.Schema, cur.Name)
	def.encoded = b
	return def, nil
}

// sameKeys reports whether rows have the same primary key in both definitions.
func sameKeys(a, b *Table) bool {
	if len(a.PrimaryKey) != len(b.PrimaryKey) {
		return false
	}
	for i := range a.PrimaryKey {
		x, y := a.Columns[a.PrimaryKey[i]], b.Columns[b.PrimaryKey[i]]
		if x.ID != y.ID || x.Type != y.Type || x.Unsigned != y.Unsigned || x.Length != y.Length || x.Scale != y.Scale ||
			x.Collation != y.Collation || x.Binary != y.Binary {
			return false
		}
	}
	return true
}

func (w *rewriter) run() error {
	if err := w.copy(); err != nil {
		return err
	}
	if w.past != nil {
		if err := w.past.copy(); err != nil {
			return err
		}
	}
	for range maxPasses {
		n, err := w.catchUpAll()
		if err != nil {
			return err
		}
		if n <= fewTouched {
			break
		}
	}
	if err := w.close(); err != nil {
		return err
	}
	for {
		if n, err := w.catchUpAll(); err != nil {
			return err
		} else if n == 0 {
			return w.finish()
		}
	}
}

// catchUpAll is catchUp for the past rows too.
func (w *rewriter) catchUpAll() (total int, err error) {
	if total, err = w.catchUp(); err != nil || w.past == nil {
		return total, err
	}
	n, err := w.past.catchUp()
	return total + n, err
}

// step runs fn in a transaction that only succeeds while the rewrite is wanted.
func (w *rewriter) step(fn func(*Txn) error) error {
	if w.of != nil {
		return w.of.step(fn)
	}
	return w.d.persist(func() error {
		return w.d.update(func(t *Txn) error {
			t.Unlogged, t.working, t.LockMode = true, true, LockOptimistic
			c, err := t.Catalog()
			if err != nil {
				return err
			}
			if cur := c.byID(w.old.ID); cur == nil || !bytes.Equal(cur.encoded, w.old.encoded) {
				return ErrTableChanged
			}
			if err := t.tr.AddReadConflictKey(w.d.ks.table(w.old.Schema, w.old.Name)); err != nil {
				return err
			}
			t.set(w.d.ks.jobPart(w.new.ID, "b", nil), newMark())
			return fn(t)
		})
	})
}

// oldRow is a row to be copied.
type oldRow struct {
	key fdb.Key
	row Row // nil if it was deleted
}

func (w *rewriter) read(t *Txn, key fdb.Key, val []byte) (r oldRow, size int, err error) {
	enc, err := w.old.complete(t.tr.Snapshot(), key, val)
	if err != nil {
		return r, 0, err
	}
	row, err := w.old.DecodeRow(key, enc)
	return oldRow{key, row}, len(key) + max(len(enc), row.textBytes()), err
}

func (w *rewriter) copy() error {
	r := prefixRange(w.old.rowPrefix)
	limit := maxBackfill
	for done := false; !done; {
		var last fdb.Key
		attempts := 0
		if err := w.step(func(t *Txn) error {
			if attempts++; attempts > 1 {
				limit = max(limit/2, minBackfill)
			}
			var rows []oldRow
			size := 0
			it := t.tr.Snapshot().GetRange(r, fdb.RangeOptions{Limit: limit, Mode: fdb.StreamingModeWantAll}).Iterator()
			for done = true; it.Advance(); {
				kv, err := it.Get()
				if err != nil {
					return err
				}
				row, n, err := w.read(t, kv.Key, kv.Value)
				if err != nil {
					return err
				}
				rows, last = append(rows, row), kv.Key
				if len(w.new.FullText) > 0 { // which can take several times the size of the row
					n *= 4
				}
				if size += n; size > maxCopy || len(rows) == limit {
					done = false
					break
				}
			}
			b := t.NewBatch()
			if _, err := w.put(b, rows, attempts > 1); err != nil {
				return err
			}
			b.Apply()
			return nil
		}); err != nil {
			return err
		}
		if last != nil {
			r.Begin = after(last)
		}
		if attempts == 1 {
			limit = min(limit*2, maxBackfill)
		}
	}
	return nil
}

// catchUp copies the rows again that were touched and returns how many.
func (w *rewriter) catchUp() (total int, err error) {
	prefix := w.part("t", nil)
	r := prefixRange(prefix)
	limit := maxCatchUp
	for done := false; !done; {
		var last fdb.Key
		n, attempts := 0, 0
		if err := w.step(func(t *Txn) error {
			if attempts++; attempts > 1 {
				limit = max(limit/2, 1)
			}
			view := t.tr.Snapshot()
			marks, err := view.GetRange(r, fdb.RangeOptions{Limit: limit, Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			if err != nil {
				return err
			}
			keys, reads := make([]fdb.Key, len(marks)), make([]fdb.FutureByteSlice, len(marks))
			for i, m := range marks {
				keys[i] = appendKey(w.old.rowPrefix, m.Key[len(prefix):]...)
				reads[i] = view.Get(keys[i])
			}
			var rows []oldRow
			size := 0
			for i := range marks {
				val, err := reads[i].Get()
				if err != nil {
					return err
				}
				row := oldRow{key: keys[i]}
				if val != nil {
					var bytes int
					if row, bytes, err = w.read(t, keys[i], val); err != nil {
						return err
					}
					size += bytes
				}
				if rows = append(rows, row); size > maxCopy {
					break
				}
			}
			done = len(marks) < limit && len(rows) == len(marks)
			if n = len(rows); n == 0 {
				return nil
			}
			last = marks[n-1].Key
			b := t.NewBatch()
			later, err := w.put(b, rows, true)
			if err != nil {
				return err
			}
			b.Apply()
			for i, m := range marks[:n] {
				if !later[i] {
					t.tr.CompareAndClear(m.Key, m.Value)
				}
			}
			return nil
		}); err != nil {
			return total, err
		}
		if total += n; last != nil {
			r.Begin = after(last)
		}
	}
	return total, nil
}

// put stores what rows become. With again some may be there from before. A row
// may have a unique key that belongs to a row that has changed since it was
// copied. It is then up to a later pass, which later tells.
func (w *rewriter) put(b *Batch, rows []oldRow, again bool) (later []bool, err error) {
	view := b.tx.tr.Snapshot()
	oldPart := func(k fdb.Key) []byte { return k[len(w.old.rowPrefix):] }
	if again {
		if err := w.remove(b, rows); err != nil {
			return nil, err
		}
	}
	converted := make([]Row, len(rows))
	checks := make([][]uniqueCheck, len(rows))
	for i, r := range rows {
		if r.row == nil {
			continue
		}
		row, err := w.ch.Convert(r.row)
		if err != nil {
			return nil, err
		}
		if converted[i] = row; w.new.hiddenColumn() >= 0 {
			w.largest = max(w.largest, row[w.new.hiddenColumn()].N)
		}
		if !w.same {
			k := w.new.RowKey(row)
			checks[i] = append(checks[i], b.checkCopy(w.new, nil, k, row))
		}
		for _, ix := range w.new.Indexes {
			if k, _, unique := w.new.indexEntry(ix, row); unique {
				checks[i] = append(checks[i], b.checkCopy(w.new, ix, k, row))
			}
		}
	}
	later = make([]bool, len(rows))
	for i, r := range rows {
		row := converted[i]
		if row == nil {
			continue
		}
		for _, c := range checks[i] {
			var owners [][]byte
			if c.over != nil {
				if owners, err = b.owners(c.over, math.MaxInt, true); err != nil {
					return nil, err
				}
			} else if v, ok := b.overlay[string(c.key)]; ok {
				if v != nil {
					return nil, w.new.duplicate(c.index, row)
				}
				continue
			} else {
				v, err := c.val.Get()
				if err != nil {
					return nil, err
				}
				if v == nil {
					continue
				}
				if c.index == nil {
					v = c.key[len(w.new.rowPrefix):]
				}
				owners = [][]byte{v}
			}
			for _, owner := range owners {
				if b.overlay[string(appendKey(w.new.rowPrefix, owner...))] != nil { // of this very pass
					return nil, w.new.duplicate(c.index, row)
				}
				if !w.same {
					if owner, err = view.Get(w.part("o", owner)).Get(); err != nil {
						return nil, err
					}
				}
				mark, err := view.Get(w.part("t", owner)).Get()
				if err != nil {
					return nil, err
				}
				if mark == nil {
					return nil, w.new.duplicate(c.index, row)
				}
				later[i] = true
			}
		}
		if later[i] {
			if !again {
				b.put(w.part("t", oldPart(r.key)), newMark())
			}
			continue
		}
		k := w.new.RowKey(row)
		b.putRow(w.new, k, nil, row)
		for _, ix := range w.new.Indexes {
			k, v, _ := w.new.indexEntry(ix, row)
			b.putIndex(k, v)
		}
		b.putTexts(w.new, nil, row)
		if !w.same {
			from, to := oldPart(r.key), k[len(w.new.rowPrefix):]
			b.put(w.part("n", from), to)
			b.put(w.part("o", to), from)
		}
	}
	return later, nil
}

// remove deletes what rows have become so far.
func (w *rewriter) remove(b *Batch, rows []oldRow) error {
	view := b.tx.tr.Snapshot()
	at := make([]fdb.Key, len(rows))
	moved := make([]fdb.FutureByteSlice, len(rows))
	for i, r := range rows {
		from := r.key[len(w.old.rowPrefix):]
		if w.same {
			at[i] = appendKey(w.new.rowPrefix, from...)
		} else {
			moved[i] = view.Get(w.part("n", from))
		}
	}
	vals := make([]fdb.FutureByteSlice, len(rows))
	for i, r := range rows {
		if !w.same {
			to, err := moved[i].Get()
			if err != nil {
				return err
			}
			if to == nil {
				continue
			}
			at[i] = appendKey(w.new.rowPrefix, to...)
			b.put(w.part("n", r.key[len(w.old.rowPrefix):]), nil)
			b.put(w.part("o", to), nil)
		}
		vals[i] = view.Get(at[i])
	}
	for i := range rows {
		if vals[i] == nil {
			continue
		}
		v, err := vals[i].Get()
		if err != nil {
			return err
		}
		if v == nil {
			continue
		}
		if v, err = w.new.complete(view, at[i], v); err != nil {
			return err
		}
		row, err := w.new.DecodeRow(at[i], v)
		if err != nil {
			return err
		}
		b.remove(w.new, row)
	}
	return nil
}

// close makes writers wait.
func (w *rewriter) close() error {
	var old *Table
	err := w.d.persist(func() error {
		return w.d.quiet().ddl(func(t *Txn, c *Catalog) (err error) {
			cur := c.byID(w.old.ID)
			if cur == nil || cur.Rewrite == nil || cur.Rewrite.ID != w.new.ID ||
				!cur.Rewrite.Closing && !bytes.Equal(cur.encoded, w.old.encoded) {
				return ErrTableChanged
			}
			old, err = t.remark(cur, &Rewrite{ID: w.new.ID, Closing: true})
			return err
		})
	})
	if err == nil {
		w.old = old // not before: another attempt compares with what is there
		if w.past != nil {
			w.past.old = old.past
		}
	}
	return err
}

// finish puts the new table in the place of the old one.
func (w *rewriter) finish() error {
	return w.d.persist(func() error {
		return w.d.ddl(func(t *Txn, c *Catalog) error {
			if c.byID(w.new.ID) != nil {
				return nil // the last attempt has succeeded after all
			}
			cur := c.byID(w.old.ID)
			if cur == nil || !bytes.Equal(cur.encoded, w.old.encoded) {
				return ErrTableChanged
			}
			t.working = true
			if err := t.moveCounters(cur, w.new, w.largest); err != nil {
				return err
			}
			t.clearID(cur.ID)
			t.clearRange(prefixRange(w.d.ks.job(w.new.ID)))
			return t.settle(c, cur, w.ch)
		})
	})
}

// hiddenColumn returns the position of the column of a hidden key, or -1.
func (t *Table) hiddenColumn() int {
	if t.hidden >= 0 {
		return t.hidden
	}
	if t.autoCol >= 0 && t.Columns[t.autoCol].Hidden {
		return t.autoCol
	}
	return -1
}

// moveCounters lets the new version of a table, which has another id, go on with
// the automatic values of the old one. largest is the last of those that its rows
// have got as hidden keys.
func (t *Txn) moveCounters(old, def *Table, largest uint64) error {
	counterID := func(tab *Table, column int) int64 {
		if column == tab.hidden {
			return tab.rowIDs.ID
		}
		return tab.ID
	}
	counter := func(tab *Table, column int) fdb.Key { return t.db.ks.autoIncrement(counterID(tab, column)) }
	for _, i := range []int{def.autoCol, def.hidden} {
		if i < 0 {
			continue
		}
		next := uint64(0)
		if def.Columns[i].Hidden {
			next = largest + 1
		}
		for _, o := range []int{old.autoCol, old.hidden} {
			if o < 0 || old.Columns[o].ID != def.Columns[i].ID {
				continue
			}
			b, err := t.tr.Get(counter(old, o)).Get()
			if err != nil {
				return err
			}
			if len(b) == 8 {
				next = max(next, t.db.allocator(counterID(old, o)).release(binary.BigEndian.Uint64(b)))
			}
		}
		if next > 1 {
			t.set(counter(def, i), binary.BigEndian.AppendUint64(nil, next))
		}
	}
	return nil
}

// abandon undoes a rewrite that has not finished.
func (d *DB) abandon(id, to int64) error {
	free := &DB{engine: d.engine}
	return free.persist(func() error {
		return free.ddlNow(func(t *Txn, c *Catalog) error {
			cur := c.byID(id)
			if cur == nil || cur.Rewrite == nil || cur.Rewrite.ID != to {
				return nil
			}
			t.clearID(to)
			_, err := t.remark(cur, nil)
			return err
		})
	})
}
