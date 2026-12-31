package store

import (
	"bytes"
	"errors"
	"fmt"
	"log/slog"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Load fills an empty table, with many transactions at once. The rows go to a table with
// an id of its own, which nobody reads. In the end it takes the place of the empty one, as
// after a Rewrite. So others see no rows or all of them, and if the load fails or its
// server stops, the table stays empty.
//
// As nobody else writes there, rows and index entries are stored without a look at what is
// there. A key that comes twice then leaves fewer entries than rows, and counting them
// finds that out. The rows need not even be counted if their keys come in order, and
// nothing if all entries were in memory at the same time, see sorted.go.
type Load struct {
	// Charge is called for each transaction.
	Charge func(*Txn)
	// Loose tells that rows were read at different times, so that two can have the same
	// unique key. All but one of them are then left out.
	Loose bool

	w      *rewriter
	crowd  *Crowd
	chunks chan *loadChunk
	next   []Row
	size   int

	ended chan struct{} // the crowd has
	err   error         // of the crowd
	stop  chan struct{} // for tick, and for the crowd if the load is given up
	begun time.Time
	once  sync.Once
	gone  sync.Once // from the number of loads
	steps atomic.Int64

	rows atomic.Int64
	mu   sync.Mutex
	runs []keyRun

	pile   *pile   // entries that wait
	shares []share // of runs, still to be stored
	sorted int     // runs that were made
	twice  int64   // keys that a run had more than once
	mixed  bool    // some rows were in a pile too
}

type loadChunk struct {
	rows []Row
	size int
}

// keyRun is the first and the last key of a transaction.
type keyRun struct{ first, last string }

var (
	// ErrLoadDisturbed: somebody else has written to the table during a load.
	ErrLoadDisturbed = errors.New("others have written to the table while it was loaded")
	loadBeat         = jobSilence / 5
)

// DuplicateRowsError tells of a load with rows that have the same primary key. All but one
// of them are gone, so there is no telling which.
type DuplicateRowsError struct {
	Table *Table
	Rows  int64
}

func (e *DuplicateRowsError) Error() string {
	return fmt.Sprintf("%d rows have the primary key of another one", e.Rows)
}

// BeginLoad starts to load a table with at most so many transactions at a time, or as many
// as are useful if that is 0. It returns nil if the table is not empty or is of a kind that
// has to be filled in the ordinary way. With unlogged the rows are not missing in the binary
// log.
func (d *DB) BeginLoad(tab *Table, most int, unlogged bool) (*Load, error) {
	if tab.ID == 0 || tab.Temporary || tab.View != nil || tab.past != nil || tab.Versioning != nil || tab.KeyPeriod || tab.LogCopy == LogCopying || tab.LogCopy == LogWaiting ||
		slices.ContainsFunc(tab.everyIndex(), func(x *Index) bool { return x.Period || x.Vector != nil }) {
		return nil, nil
	}
	var w *rewriter
	quiet := d.quiet()
	err := quiet.ddl(func(t *Txn, c *Catalog) error {
		w = nil
		cur := c.Table(tab.Schema, tab.Name)
		if cur == nil || cur.ID != tab.ID {
			return nil
		}
		if cur.Rewrite != nil || cur.building() || c.Binlog.On && !unlogged || c.pendingOn(cur.ID) != nil {
			return nil
		}
		if empty, err := t.empty(cur); err != nil || !empty {
			return err
		}
		def := cur.copied()
		def.anew()
		if err := t.renew(def); err != nil {
			return err
		}
		def.bind(d.ks, cur.Schema, cur.Name)
		mark := &Rewrite{ID: def.ID}
		if cur.divided != nil {
			mark.From = idRuns(idsOf(goneParts(cur, def)))
			mark.Parts = idRuns(newParts(cur, def))
		}
		old, err := t.remark(cur, mark)
		w = &rewriter{d: quiet, old: old, new: def, ch: &Change{Def: def}, same: true}
		return err
	})
	if err != nil || w == nil {
		return nil, err
	}
	loads.Add(1)
	l := &Load{w: w, begun: time.Now(), pile: &pile{}, crowd: NewCrowd(most), chunks: make(chan *loadChunk), ended: make(chan struct{}), stop: make(chan struct{})}
	go func() {
		l.err = l.crowd.Run(l.work)
		close(l.ended)
	}()
	go l.tick()
	return l, nil
}

// empty tells whether a table has no rows. If somebody adds one, the transaction fails.
func (t *Txn) empty(tab *Table) (bool, error) {
	var reads []fdb.RangeResult
	for _, l := range tab.inOrder() {
		reads = append(reads, t.tr.GetRange(prefixRange(l.rowPrefix), fdb.RangeOptions{Limit: 1}))
	}
	for _, r := range reads {
		if kvs, err := r.GetSliceWithError(); err != nil || len(kvs) > 0 {
			return false, err
		}
	}
	return true, nil
}

// tick gives signs of life while there is nothing to store.
func (l *Load) tick() {
	t := time.NewTicker(loadBeat)
	defer t.Stop()
	for {
		select {
		case <-l.stop:
			return
		case <-l.ended:
			return
		case <-t.C:
			_ = l.w.step(func(*Txn) error { return nil }) // the others notice too
		}
	}
}

// Add stores rows, sooner or later. They belong to the load from then on. An error may be
// that of rows added before.
func (l *Load) Add(rows []Row) error {
	for _, r := range rows {
		l.next = append(l.next, r)
		if l.size += r.textBytes() + 16*len(r); l.size >= maxCopy {
			if err := l.send(); err != nil {
				return err
			}
		}
	}
	return nil
}

// Put stores rows whose keys come in order, sooner or later. Unlike Add, it can be called by
// several at once.
func (l *Load) Put(rows []Row) error {
	for len(rows) > 0 {
		n, size := 0, 0
		for n < len(rows) && size < maxCopy {
			size += rows[n].textBytes() + 16*len(rows[n])
			n++
		}
		if err := l.hand(&loadChunk{rows[:n:n], size}); err != nil {
			return err
		}
		rows = rows[n:]
	}
	return nil
}

func (l *Load) send() error {
	if len(l.next) == 0 {
		return nil
	}
	c := &loadChunk{l.next, l.size}
	l.next, l.size = nil, 0
	return l.hand(c)
}

func (l *Load) hand(c *loadChunk) error {
	select {
	case l.chunks <- c:
		return nil
	case <-l.ended:
		return l.err
	}
}

func (l *Load) work(int) (bool, error) {
	select {
	case <-l.stop:
		return false, nil
	default:
	}
	if s, ok := l.nextShare(); ok { // first, as they need memory
		if err := l.storeShare(s); err != nil {
			l.quit()
			return false, err
		}
		return true, nil
	}
	select {
	case c, more := <-l.chunks:
		if !more {
			return false, nil
		}
		if err := l.store(c.rows); err != nil {
			l.quit() // the others wait for chunks
			return false, err
		}
		l.crowd.Did.Add(int64(c.size))
		return true, nil
	case <-l.stop:
		return false, nil
	}
}

func (l *Load) quit() { l.once.Do(func() { close(l.stop) }) }

// store writes rows, in as few transactions as possible.
func (l *Load) store(rows []Row) error {
	for limit := len(rows); len(rows) > 0; {
		var run keyRun
		var wait *pile
		n, attempts, last := 0, 0, 0
		done := l.w.part("c", fmt.Appendf(nil, "%d", l.steps.Add(1)))
		err := l.w.d.persist(func() error {
			last++
			attempts = 0
			return l.w.stepOnce(func(t *Txn) error {
				if l.Charge != nil {
					l.Charge(t)
				}
				if attempts++; attempts > 1 {
					limit = max(n/2, 1)
				}
				if last > 1 { // the one before may have succeeded after all
					if v, err := t.tr.Get(done).Get(); err != nil || v != nil {
						return err
					}
				}
				b := t.NewBatch()
				var err error
				wait = &pile{}
				if n, run, err = l.fill(b, wait, rows[:min(limit, len(rows))]); err != nil {
					return err
				}
				b.quiet = true
				b.Apply()
				t.tr.SetQuietly(done, []byte{})
				return nil
			})
		})
		if err != nil {
			return err
		}
		l.mu.Lock()
		if run.last == "" {
			l.mixed = true
		} else {
			l.runs = append(l.runs, run)
		}
		l.mu.Unlock()
		l.keep(wait)
		l.rows.Add(int64(n))
		rows = rows[n:]
	}
	return nil
}

// fill puts as many rows into b as one transaction should have, and their index entries
// into p. Rows go there too if their keys are in no order, and then it returns no run.
func (l *Load) fill(b *Batch, p *pile, rows []Row) (n int, run keyRun, err error) {
	before, back := "", 0
	for _, row := range rows {
		to, err := l.w.new.leaf(row)
		if err != nil {
			return 0, run, err
		}
		k := to.RowKey(row)
		s := string(k)
		if _, own := b.overlay[s]; own {
			return 0, run, to.duplicate(nil, row)
		}
		if n == 0 || s < run.first {
			run.first = s
		}
		if n == 0 || s > run.last {
			run.last = s
		}
		if s < before {
			back++
		}
		before = s
		b.putRow(to, k, nil, row)
		for _, ix := range to.Indexes {
			k, v, _ := to.indexEntry(ix, row)
			p.add(k, v)
		}
		for _, ix := range to.FullText {
			if ix.Text != nil {
				for k, v := range to.textEntries(ix, row) {
					p.add(fdb.Key(k), v)
				}
			} else if ix.Spatial != nil {
				b.putSpatial(to, ix, nil, row)
			}
		}
		if n++; b.size > maxCopy || b.weight > 4*maxCopy {
			break
		}
	}
	if back > n/8 {
		for k, v := range b.overlay {
			p.add(fdb.Key(k), v)
		}
		clear(b.overlay)
		return n, keyRun{}, nil
	}
	return n, run, nil
}

// Finish waits until all rows are stored and puts the table in its place.
func (l *Load) Finish() (rows int64, err error) {
	var took []any
	last := l.begun
	phase := func(name string, fn func() error) {
		if err == nil {
			err = fn()
			took = append(took, name, time.Since(last).Round(time.Millisecond))
			last = time.Now()
		}
	}
	phase("rows", func() error {
		if err := l.send(); err != nil {
			return err
		}
		close(l.chunks)
		<-l.ended
		return l.err
	})
	workers := l.crowd.target.Load()
	phase("indexes", l.storeRest)
	phase("checks", l.verify)
	phase("end", l.replace)
	if err != nil {
		l.Abandon()
		return 0, err
	}
	l.quit()
	l.gone.Do(func() { loads.Add(-1) })
	slog.Info("table loaded", append([]any{"schema", l.w.old.Schema, "table", l.w.old.Name, "count", l.rows.Load(), "runs", l.sorted, "workers", workers, "then", l.crowd.target.Load()}, took...)...)
	return l.rows.Load(), nil
}

// storeRest stores the entries that still wait.
func (l *Load) storeRest() error {
	l.mu.Lock()
	l.divide()
	l.mu.Unlock()
	return l.crowd.Run(func(int) (bool, error) {
		s, ok := l.nextShare()
		if !ok {
			return false, nil
		}
		return true, l.storeShare(s)
	})
}

// Abandon gives up. The table stays empty.
func (l *Load) Abandon() {
	l.quit()
	<-l.ended
	l.gone.Do(func() { loads.Add(-1) })
	l.pile, l.shares = nil, nil
	_ = l.w.d.abandon(l.w.old.ID, l.w.new.ID) // or a Caretaker does it
}

// replace is finish for a table that must still be empty.
func (l *Load) replace() error {
	w := l.w
	return w.d.persist(func() error {
		return w.d.ddl(func(t *Txn, c *Catalog) error {
			if c.byID(w.new.ID) != nil {
				return nil // the last attempt has succeeded after all
			}
			cur := c.byID(w.old.ID)
			if cur == nil || !bytes.Equal(cur.encoded, w.old.encoded) {
				return ErrTableChanged
			}
			if empty, err := t.empty(cur); err != nil {
				return err
			} else if !empty {
				return ErrLoadDisturbed
			}
			t.working = true
			if err := t.moveCounters(cur, w.new, 0); err != nil {
				return err
			}
			t.clearOld(cur, w.new)
			t.clearRange(prefixRange(w.d.ks.job(w.new.ID)))
			return t.settle(c, cur, w.ch)
		})
	})
}

// verify looks whether rows have had the same key.
func (l *Load) verify() error {
	tab := l.w.new
	apart := apartRuns(l.runs)
	if l.sorted <= 1 && l.twice == 0 && (apart && !l.mixed || l.mixed && len(l.runs) == 0) {
		return nil
	}
	if tab.hiddenColumn() < 0 && (l.mixed || !apart) {
		var ranges []fdb.KeyRange
		for _, p := range tab.inOrder() {
			ranges = append(ranges, prefixRange(p.rowPrefix))
		}
		if n, err := l.count(ranges); err != nil {
			return err
		} else if n != l.rows.Load() {
			return &DuplicateRowsError{tab, l.rows.Load() - n}
		}
	}
	for i, ix := range tab.Indexes {
		if !ix.Unique {
			continue
		}
		var ranges []fdb.KeyRange
		for _, p := range tab.inOrder() {
			ranges = append(ranges, prefixRange(p.Indexes[i].prefix))
		}
		if n, err := l.count(ranges); err != nil {
			return err
		} else if n != l.rows.Load() {
			if l.Loose {
				err = l.thin(i)
			} else {
				err = l.find(i)
			}
			if err != nil {
				return err
			}
		}
	}
	return nil
}

// apartRuns tells whether no two of the runs overlap.
func apartRuns(runs []keyRun) bool {
	slices.SortFunc(runs, func(a, b keyRun) int { return bytes.Compare([]byte(a.first), []byte(b.first)) })
	for i := 1; i < len(runs); i++ {
		if runs[i].first <= runs[i-1].last {
			return false
		}
	}
	return true
}

// each calls fn for the keys in ranges, many of them at the same time.
func (l *Load) each(ranges []fdb.KeyRange, fn func(*Txn, []fdb.KeyValue) error) error {
	d := l.w.d
	var pieces []fdb.KeyRange
	if err := d.persist(func() error {
		return d.update(func(t *Txn) error {
			pieces = nil
			for _, r := range ranges {
				points, err := t.tr.Snapshot().GetRangeSplitPoints(r, pieceSize).Get()
				if err != nil {
					return err
				}
				from, end := r.Begin.FDBKey(), r.End.FDBKey()
				for _, p := range append(points, end) {
					if bytes.Compare(p, from) > 0 && bytes.Compare(p, end) <= 0 {
						pieces, from = append(pieces, fdb.KeyRange{Begin: from, End: p}), p
					}
				}
			}
			return nil
		})
	}); err != nil {
		return err
	}
	var mu sync.Mutex
	c := NewCrowd(l.crowd.most)
	return c.Run(func(int) (bool, error) {
		mu.Lock()
		if len(pieces) == 0 {
			mu.Unlock()
			return false, nil
		}
		r := pieces[0]
		pieces = pieces[1:]
		mu.Unlock()
		for {
			var kvs []fdb.KeyValue
			if err := d.persist(func() error {
				return d.update(func(t *Txn) (err error) {
					kvs, err = t.tr.Snapshot().GetRange(r, fdb.RangeOptions{Limit: 10 * maxBackfill, Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
					if err != nil {
						return err
					}
					return fn(t, kvs)
				})
			}); err != nil {
				return false, err
			}
			c.Did.Add(int64(len(kvs)))
			if len(kvs) < 10*maxBackfill {
				return true, nil
			}
			r.Begin = after(kvs[len(kvs)-1].Key)
		}
	})
}

func (l *Load) count(ranges []fdb.KeyRange) (int64, error) {
	var n atomic.Int64
	err := l.each(ranges, func(_ *Txn, kvs []fdb.KeyValue) error {
		n.Add(int64(len(kvs)))
		return nil
	})
	return n.Load(), err
}

// find returns the error for a row whose entry in a unique index belongs to another one.
func (l *Load) find(index int) error {
	tab := l.w.new
	err := l.others(index, func(_ *Txn, _ *Table, row Row) error { return tab.duplicate(tab.Indexes[index], row) })
	if err == nil {
		err = fmt.Errorf("index %s has another number of entries than there are rows", tab.Indexes[index].Name)
	}
	return err
}

// thin removes such rows.
func (l *Load) thin(index int) error {
	var mu sync.Mutex
	gone := map[string]bool{} // a transaction can run twice
	err := l.others(index, func(t *Txn, from *Table, row Row) error {
		key := from.RowKey(row)
		mu.Lock()
		gone[string(key)] = true
		mu.Unlock()
		b := t.NewBatch()
		b.putRow(from, key, row, nil)
		for _, ix := range from.Indexes {
			k, own, unique := from.indexEntry(ix, row)
			if unique { // the entry may be that of another row
				if v, err := t.tr.Get(k).Get(); err != nil {
					return err
				} else if !bytes.Equal(v, own) {
					continue
				}
			}
			b.put(k, nil)
		}
		b.putTexts(from, row, nil)
		b.Apply()
		return nil
	})
	l.rows.Add(-int64(len(gone)))
	return err
}

// others calls fn for the rows whose entry in a unique index belongs to another one.
func (l *Load) others(index int, fn func(*Txn, *Table, Row) error) error {
	tab := l.w.new
	var ranges []fdb.KeyRange
	for _, p := range tab.inOrder() {
		ranges = append(ranges, prefixRange(p.rowPrefix))
	}
	return l.each(ranges, func(t *Txn, kvs []fdb.KeyValue) error {
		view := t.tr.Snapshot()
		type entry struct {
			from   *Table
			row    Row
			owner  []byte
			stored fdb.FutureByteSlice
		}
		var entries []entry
		for rows := tab.wholeRows(view, &keyValues{list: kvs}, nil); rows.Advance(); {
			kv, err := rows.Get()
			if err != nil {
				return err
			}
			from := tab.holding(kv.Key)
			row, err := from.DecodeRow(kv.Key, kv.Value)
			if err != nil {
				return err
			}
			if k, v, unique := from.indexEntry(from.Indexes[index], row); unique {
				entries = append(entries, entry{from, row, v, view.Get(k)})
			}
		}
		for _, e := range entries {
			if v, err := e.stored.Get(); err != nil {
				return err
			} else if !bytes.Equal(v, e.owner) {
				if err := fn(t, e.from, e.row); err != nil {
					return err
				}
			}
		}
		return nil
	})
}
