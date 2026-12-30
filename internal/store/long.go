package store

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"errors"
	"log/slog"
	"math/rand/v2"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// FoundationDB forgets old versions after five seconds. With long transactions, which are
// an option of the instance, every commit also stores the values that it replaces:
//
//	(ks, "o", "l")                                 the setting (JSON), part of the catalog
//	(ks, "q", "h", part, key, version of commit)   value from before the commit; fdb.Past has the format
//	(ks, "q", "s")                                 since which version the history is complete
//	(ks, "q", "l", server)                         the oldest version in use there, and as of when
//
// Transactions read as always for as long as FoundationDB has their version, and from the
// present data together with the history afterwards. Before one writes, it moves to a new
// version if the history shows that nobody has changed what it relies on.
//
// Nothing depends on servers doing their part in time: whether the history still has what a
// transaction needs is read along with it, see checkPast.

// Long is the setting.
type Long struct {
	On bool `json:"on"`
	// MaxHistory is how many bytes are kept at most, whoever may need them.
	MaxHistory int64 `json:"max_history,omitempty"`
}

var (
	// ErrHistoryLost tells that a transaction needs older data than there is.
	ErrHistoryLost = error(historyLost{})
	// ErrDefinitionChanged tells that a transaction reads data from before a table was changed.
	ErrDefinitionChanged = errors.New("table definition has changed")
)

type historyLost struct{}

func (historyLost) Error() string { return "the history that the transaction needs is gone" }
func (historyLost) Unwrap() error { return fdb.Error{Code: ErrTransactionTooOld} }

// KeptPast is how long the history is kept at least, in versions, so that there is time to
// tell about transactions that need more. Only tests change it.
var KeptPast int64 = 60_000_000

const (
	// leaseLength is for how many versions the word of a server counts.
	leaseLength = 60_000_000
	leaseEvery  = 2500 * time.Millisecond
)

func (k keyspace) long() fdb.Key          { return k.key("o", "l") }
func (k keyspace) pasts() []byte          { return k.key("q", "h") }
func (k keyspace) past(part int64) []byte { return k.key("q", "h", part) }
func (k keyspace) pastSince() fdb.Key     { return k.key("q", "s") }
func (k keyspace) leases() []byte         { return k.key("q", "l") }

func decodeLong(b []byte) (l Long, err error) {
	l.MaxHistory = DefaultMaxHistory
	if b != nil {
		err = json.Unmarshal(b, &l)
	}
	return l, err
}

// Long returns the setting of the instance.
func (d *DB) Long() (Long, error) {
	c, err := d.Current()
	if err != nil {
		return Long{}, err
	}
	return c.long, nil
}

// ChangeLong lets fn change the setting. Transactions can become long that begin a few
// seconds after that at the earliest.
func (d *DB) ChangeLong(fn func(*Long)) error {
	if d.IsBranch() {
		return ErrOfBranch
	}
	return d.quiet().ddl(func(t *Txn, c *Catalog) error {
		l := c.long
		fn(&l)
		if l == c.long {
			return nil
		}
		if l.On != c.long.On {
			t.clearRange(prefixRange(d.ks.pasts()))
			if l.On {
				// Transactions that do not know yet can commit during the next five
				// seconds, which checkPast takes into account.
				t.tr.SetVersionstampedValue(d.ks.pastSince(), make([]byte, 14))
			} else {
				t.clear(d.ks.pastSince())
			}
		}
		b, err := json.Marshal(l)
		if err == nil {
			t.set(d.ks.long(), b)
		}
		return err
	})
}

// Long lets the transaction last for longer than FoundationDB allows, if the instance has
// that option. It is to be called right after Begin.
func (t *Txn) Long() {
	t.long = true
	t.extend(t.tr)
}

// extend does that for a transaction of FoundationDB that t uses.
func (t *Txn) extend(tr fdb.Transaction) {
	if !t.long {
		return
	}
	c := t.db.catalog.Load()
	if c == nil || !c.long.On {
		tr.KeepVersion(nil)
		return
	}
	t.keep = true
	p := t.past()
	tr.KeepVersion(p)
	t.db.leaseTable.add(t.db, p)
}

func (t *Txn) past() *fdb.Past {
	return &fdb.Past{Base: t.db.ks.key(), Covers: inPast, History: t.db.ks.past, Handle: t.handle, Check: t.checkPast}
}

// inPast tells whether the history has a key.
func inPast(suffix []byte) (bool, error) {
	p, ok := partOf(suffix)
	if !ok {
		return false, nil
	}
	switch p.kind {
	case 'c': // not without scanning, see Count
		return false, fdb.Error{Code: ErrTransactionTooOld}
	case 'a', 'o':
		return false, nil
	}
	return true, nil
}

// Lasts tells whether the transaction can go on for longer than FoundationDB allows.
func (t *Txn) Lasts() bool { return t.long && t.tr.Kept() }

// aged tells whether the transaction is about to become too old to commit.
func (t *Txn) aged() bool {
	return t.Lasts() && (fdb.EarlyPast || time.Since(t.begun) > fdb.Freshness)
}

// checkPast fails unless tr can read with the history what there was at a version. It
// returns a function that tells whether a key still had its place then.
func (t *Txn) checkPast(tr fdb.Transaction, version int64) (func([]byte) error, error) {
	d := t.db
	view := tr.Snapshot()
	since, own := view.Get(d.ks.pastSince()), view.Get(d.ks.version())
	b, err := since.Get()
	if err != nil {
		return nil, err
	}
	if len(b) < 8 || version-fdb.PastLifetime < int64(binary.BigEndian.Uint64(b)) {
		return nil, ErrHistoryLost
	}
	v, err := own.Get()
	if err != nil {
		return nil, err
	}
	c := d.catalog.Load()
	if c == nil || !bytes.Equal(c.own, v) {
		if c, err = d.loadCatalog(view, v); err != nil {
			return nil, err
		}
	}
	return func(suffix []byte) error {
		p, ok := partOf(suffix)
		if !ok || p.table == 0 || c.has(p.table, p.index) || t.temporary(p.table) {
			return nil
		}
		if tab := c.byID(p.table); tab != nil && slices.ContainsFunc(tab.everyIndex(), func(x *Index) bool { return x.ID == p.index }) {
			return fdb.Error{Code: ErrNotCommitted} // it is being built
		}
		return ErrDefinitionChanged
	}, nil
}

// has tells whether a table exists, and the index if that is not 0, so that every change
// of it gets into the history.
func (c *Catalog) has(table, index int64) bool {
	c.partsOnce.Do(func() {
		c.parts = map[[2]int64]bool{}
		for _, s := range c.Schemas {
			for _, t := range s.Tables {
				c.parts[[2]int64{t.ID}] = true
				for _, ix := range t.everyIndex() {
					if ix.State == IndexPublic {
						c.parts[[2]int64{t.ID, ix.ID}] = true
					}
				}
			}
		}
	})
	return c.parts[[2]int64{table, index}]
}

func (t *Txn) temporary(id int64) bool {
	t.spansMu.Lock()
	defer t.spansMu.Unlock()
	for _, list := range [][]*Table{t.using, t.used} {
		for _, tab := range list {
			if tab.Temporary && tab.ID == id {
				return true
			}
		}
	}
	for i := len(t.changes) - 1; i >= 0; i-- { // for RollbackTo
		if tab := t.changes[i].table; tab.ID == id {
			return tab.Temporary
		}
	}
	return false
}

// unaltered fails if a table is not what it was when the transaction's snapshot began.
func (t *Txn) unaltered(tab *Table) error {
	if tab.Temporary || tab.Schema == "" {
		return nil
	}
	t.snapMu.Lock()
	defer t.snapMu.Unlock()
	if t.snapCatalog == nil {
		c, err := t.db.loadCatalog(t.snap.Snapshot(), nil)
		if err != nil {
			return err
		}
		t.snapCatalog = c
	}
	old := t.snapCatalog.Table(tab.Schema, tab.Name)
	if old == nil || old.ID != tab.ID {
		return ErrDefinitionChanged
	}
	if old == tab || bytes.Equal(old.encoded, tab.encoded) || bytes.Equal(old.essence(), tab.essence()) {
		return nil
	}
	return ErrDefinitionChanged
}

// essence is the definition without what does not matter to those who read the table.
func (t *Table) essence() []byte {
	b, err := json.Marshal(&Table{ID: t.ID, Columns: t.Columns, PrimaryKey: t.PrimaryKey, Indexes: t.Indexes, FullText: t.FullText, View: t.View, Sequence: t.Sequence})
	if err != nil {
		return nil
	}
	return b
}

// unchangedSince is unchanged for a version that FoundationDB does not have any more.
func (t *Txn) unchangedSince(spans []*span, v int64) (int64, error) {
	p := t.past()
	var tr fdb.Transaction
	var begun time.Time
	var now, first int64
	next := func() (err error) {
		if tr, err = t.handle.CreateTransaction(); err != nil {
			return err
		}
		begun = time.Now()
		if now, err = tr.GetReadVersion().Get(); err == nil {
			_, err = t.checkPast(tr, v)
		}
		if err != nil {
			tr.Cancel()
		}
		return err
	}
	if err := next(); err != nil {
		return 0, err
	}
	defer func() { tr.Cancel() }()
	first = now
	for len(spans) > 0 {
		if time.Since(begun) > fdb.Freshness/2 {
			tr.Cancel()
			if err := next(); err != nil {
				return 0, err
			}
		}
		var answers []func() (bool, error)
		for len(spans) > 0 && len(answers) < 500 {
			if s := spans[0]; s.begin != nil {
				answers = append(answers, p.ChangedSince(tr, fdb.KeyRange{Begin: s.begin, End: s.end}, v, now))
			}
			spans = spans[1:]
		}
		for _, get := range answers {
			if changed, err := get(); err != nil {
				return 0, err
			} else if changed {
				return 0, fdb.Error{Code: ErrNotCommitted}
			}
		}
	}
	// What was checked first may have changed since then.
	if first != now {
		return 0, errCheckAgain{first}
	}
	return now + 1, nil
}

// errCheckAgain says that nothing had changed up to a version.
type errCheckAgain struct{ version int64 }

func (errCheckAgain) Error() string { return "not checked at once" }

// leaseTable knows the transactions of a server that can become long. It is divided, so
// that short transactions on many cores do not wait for each other.
type leaseTable struct {
	running atomic.Bool
	parts   [16]struct {
		mu   sync.Mutex
		open map[*fdb.Past]time.Time
		_    [40]byte // a cache line of its own
	}
}

func (l *leaseTable) add(d *DB, p *fdb.Past) {
	part := &l.parts[rand.N(len(l.parts))]
	part.mu.Lock()
	if part.open == nil {
		part.open = map[*fdb.Past]time.Time{}
	}
	part.open[p] = time.Now()
	part.mu.Unlock()
	p.Closed = func(p *fdb.Past) {
		part.mu.Lock()
		delete(part.open, p)
		part.mu.Unlock()
	}
	if !l.running.Load() && l.running.CompareAndSwap(false, true) {
		go d.lease()
	}
}

// older returns those that began longer ago than age, and whether there are any at all.
func (l *leaseTable) older(age time.Duration) (old []*fdb.Past, any bool) {
	for i := range l.parts {
		part := &l.parts[i]
		part.mu.Lock()
		any = any || len(part.open) > 0
		for p, since := range part.open {
			if time.Since(since) > age {
				old = append(old, p)
			}
		}
		part.mu.Unlock()
	}
	return old, any
}

// lease keeps the history from going that this server's transactions may need.
func (d *DB) lease() {
	l := &d.leaseTable
	key := d.ks.key("q", "l", rand.Int64())
	kept := false
	for {
		time.Sleep(leaseEvery)
		old, any := l.older(leaseEvery)
		if !any && !kept {
			l.running.Store(false)
			// One may have come just before that and have seen that this still runs.
			if _, any = l.older(0); !any || !l.running.CompareAndSwap(false, true) {
				return
			}
			continue
		}
		oldest := int64(0)
		for _, p := range old {
			if v, err := p.Version(); err == nil && (oldest == 0 || v < oldest) {
				oldest = v
			}
		}
		if oldest == 0 && !kept {
			continue
		}
		if err := d.quiet().update(func(t *Txn) error {
			if oldest == 0 {
				t.clear(key)
				return nil
			}
			now, err := t.readVersion()
			if err == nil {
				t.set(key, binary.BigEndian.AppendUint64(binary.BigEndian.AppendUint64(nil, uint64(oldest)), uint64(now)))
			}
			return err
		}); err == nil {
			kept = oldest != 0
		}
	}
}

// TrimPast removes the history that no transaction needs any more, or that is too much.
func (d *DB) TrimPast() error {
	if c := d.CachedCatalog(); c == nil || d.IsBranch() {
		return nil
	}
	var forced bool
	err := d.quiet().update(func(t *Txn) error {
		forced = false
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		view, all := t.tr.Snapshot(), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}
		if !c.long.On { // late transactions may have left something
			if kvs, err := view.GetRange(prefixRange(d.ks.pasts()), fdb.RangeOptions{Limit: 1}).GetSliceWithError(); err != nil || len(kvs) == 0 {
				return err
			}
			t.clearRange(prefixRange(d.ks.pasts()))
			return t.tr.AddReadConflictKey(d.ks.long())
		}
		now, err := t.readVersion()
		if err != nil {
			return err
		}
		b, err := t.tr.Get(d.ks.pastSince()).Get()
		if err != nil || len(b) < 8 {
			return err
		}
		since := int64(binary.BigEndian.Uint64(b))
		kvs, err := view.GetRange(prefixRange(d.ks.leases()), all).GetSliceWithError()
		if err != nil {
			return err
		}
		needed := now - KeptPast
		for _, kv := range kvs {
			if len(kv.Value) != 16 || int64(binary.BigEndian.Uint64(kv.Value[8:])) < now-leaseLength {
				t.clear(kv.Key)
				continue
			}
			needed = min(needed, int64(binary.BigEndian.Uint64(kv.Value)))
		}
		from, to := fdb.PastPart(since), fdb.PastPart(needed-fdb.PastLifetime)
		size, err := view.GetEstimatedRangeSizeBytes(prefixRange(d.ks.pasts())).Get()
		if err != nil {
			return err
		}
		if most := c.long.MaxHistory; most > 0 && size > most {
			// The last two parts are for transactions that are not long.
			last := fdb.PastPart(now) - 1
			var parts []fdb.FutureInt64
			for n := from; n < last; n++ {
				parts = append(parts, view.GetEstimatedRangeSizeBytes(prefixRange(d.ks.past(n))))
			}
			for i, f := range parts {
				n, err := f.Get()
				if err != nil {
					return err
				}
				if size <= most {
					break
				}
				if size -= n; from+int64(i)+1 > to {
					to, forced = from+int64(i)+1, true
				}
			}
		}
		if to <= from {
			return nil
		}
		t.clearRange(fdb.KeyRange{Begin: fdb.Key(d.ks.pasts()), End: fdb.Key(d.ks.past(to))})
		t.set(d.ks.pastSince(), binary.BigEndian.AppendUint64(nil, uint64(fdb.PastBegin(to))))
		return nil
	})
	if err == nil && forced {
		slog.Warn("gave up history that long transactions may need, because there was more than fundb_long_transactions_max_history")
	}
	return err
}

// LongState is what there is for long transactions.
type LongState struct {
	Long
	History int64         // bytes, estimated
	Reach   time.Duration // how old a transaction can be
	Oldest  time.Duration // how old the oldest one is, 0 if there is none
}

// LongState returns the state of the instance.
func (d *DB) LongState() (s LongState, err error) {
	err = d.update(func(t *Txn) error {
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		if s = (LongState{Long: c.long}); !s.On {
			return nil
		}
		now, err := t.readVersion()
		if err != nil {
			return err
		}
		view := t.tr.Snapshot()
		size := view.GetEstimatedRangeSizeBytes(prefixRange(d.ks.pasts()))
		leases := view.GetRange(prefixRange(d.ks.leases()), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll})
		b, err := view.Get(d.ks.pastSince()).Get()
		if err != nil {
			return err
		}
		if len(b) >= 8 {
			s.Reach = max(0, time.Duration(now-fdb.PastLifetime-int64(binary.BigEndian.Uint64(b)))*time.Microsecond)
		}
		if s.History, err = size.Get(); err != nil {
			return err
		}
		kvs, err := leases.GetSliceWithError()
		for _, kv := range kvs {
			if len(kv.Value) == 16 && int64(binary.BigEndian.Uint64(kv.Value[8:])) >= now-leaseLength {
				s.Oldest = max(s.Oldest, time.Duration(now-int64(binary.BigEndian.Uint64(kv.Value)))*time.Microsecond)
			}
		}
		return err
	})
	return s, err
}

// PastKeys counts the entries of the history, for tests.
func (d *DB) PastKeys() (n int, err error) {
	err = d.update(func(t *Txn) error {
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(d.ks.pasts()), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		n = len(kvs)
		return err
	})
	return n, err
}
