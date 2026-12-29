package store

import (
	"errors"
	"hash/maphash"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
)

// Row locks make transactions of this server wait for each other instead of
// conflicting. They are a courtesy only: whether a transaction may commit is
// decided by FoundationDB, which also sees the transactions of other servers.

// Errors of statements that wait for row locks.
var (
	// ErrStale tells that a row was changed after the transaction's read
	// version. The statement has to run again after Refresh.
	ErrStale       = errors.New("row changed after the transaction's read version")
	ErrLockTimeout = errors.New("lock wait timeout")
	ErrInterrupted = errors.New("interrupted")
	ErrLockNoWait  = errors.New("row is locked")
)

// lockWaitTimeout is the default of MySQL's innodb_lock_wait_timeout.
const lockWaitTimeout = 50 * time.Second

type rowLock struct {
	owner *Txn
	queue []*lockWaiter
}

type lockWaiter struct {
	txn     *Txn
	granted chan struct{}
}

type lockTable struct {
	mu    sync.Mutex
	locks map[string]*rowLock

	// changed holds the version of the last commit that held a lock on any of
	// the keys that share a slot.
	seed    maphash.Seed
	changed [1 << 20]atomic.Int64
}

func newLockTable() *lockTable {
	return &lockTable{locks: map[string]*rowLock{}, seed: maphash.MakeSeed()}
}

func (l *lockTable) slot(key string) *atomic.Int64 {
	return &l.changed[maphash.String(l.seed, key)%uint64(len(l.changed))]
}

// acquire locks key for t, which waits for at most one lock at a time.
func (l *lockTable) acquire(t *Txn, key string, wait bool) (waited bool, err error) {
	l.mu.Lock()
	k := l.locks[key]
	switch {
	case k == nil:
		l.locks[key] = &rowLock{owner: t}
		t.locks = append(t.locks, key)
		fallthrough
	case k.owner == t:
		l.mu.Unlock()
		return false, nil
	case !wait:
		l.mu.Unlock()
		return false, ErrLockNoWait
	}
	for o := k.owner; o.waiting != nil; {
		if o = o.waiting.owner; o == t {
			l.mu.Unlock()
			t.victim = true
			return false, fdb.Error{Code: ErrNotCommitted} // deadlock
		}
	}
	w := &lockWaiter{t, make(chan struct{})}
	k.queue = append(k.queue, w)
	t.waiting = k
	l.mu.Unlock()

	limit := t.LockWait
	if limit == 0 {
		limit = lockWaitTimeout
	}
	timer := time.NewTimer(limit)
	defer timer.Stop()
	select {
	case <-w.granted:
	case <-timer.C:
		if err := l.giveUp(t, k, w); err != nil {
			return true, ErrLockTimeout
		}
	case <-t.Stop:
		if err := l.giveUp(t, k, w); err != nil {
			return true, ErrInterrupted
		}
	}
	t.locks = append(t.locks, key)
	return true, nil
}

// giveUp ends waiting, unless the lock was granted in the last moment.
func (l *lockTable) giveUp(t *Txn, k *rowLock, w *lockWaiter) error {
	l.mu.Lock()
	defer l.mu.Unlock()
	if k.owner == t {
		return nil
	}
	k.queue = slices.DeleteFunc(k.queue, func(o *lockWaiter) bool { return o == w })
	t.waiting = nil
	return ErrInterrupted
}

// release passes on t's locks. version is that of its commit, or 0.
func (l *lockTable) release(t *Txn, version int64) {
	if len(t.locks) == 0 {
		return
	}
	if version > 0 {
		for _, key := range t.locks {
			s := l.slot(key)
			for v := s.Load(); v < version && !s.CompareAndSwap(v, version); v = s.Load() {
			}
		}
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	for _, key := range t.locks {
		k := l.locks[key]
		if len(k.queue) == 0 {
			delete(l.locks, key)
			continue
		}
		w := k.queue[0]
		k.queue = k.queue[1:]
		k.owner, w.txn.waiting = w.txn, nil
		close(w.granted)
	}
	t.locks = nil
}

// lockRow locks a row that the statement is about to read or has just read.
func (t *Txn) lockRow(key fdb.Key, wait bool) error {
	if _, err := t.db.locks.acquire(t, string(key), wait); err != nil {
		return err
	}
	return t.checkStale(key)
}

func (t *Txn) checkStale(key fdb.Key) error {
	changed := t.db.locks.slot(string(key)).Load()
	if changed == 0 {
		return nil
	}
	v, err := t.readVersion()
	if err == nil && changed > v {
		err = ErrStale
	}
	return err
}

func (t *Txn) readVersion() (int64, error) {
	if t.readAt == 0 {
		v, err := t.tr.GetReadVersion().Get()
		if err != nil {
			return 0, err
		}
		t.readAt = v
	}
	return t.readAt, nil
}

// span is a range of keys whose content the transaction relies on.
type span struct{ begin, end fdb.Key }

func (t *Txn) relyOn(s *span) {
	t.spansMu.Lock()
	t.spans = append(t.spans, s)
	t.spansMu.Unlock()
}

func after(k fdb.Key) fdb.Key { return append(k[:len(k):len(k)], 0) }

// ForgetReads drops what the current statement has read so far, because it
// will run again.
func (t *Txn) ForgetReads() { t.spans, t.using = nil, nil }

// use notes that the current statement depends on the definition of tab.
func (t *Txn) use(tab *Table) {
	t.spansMu.Lock()
	if !slices.Contains(t.using, tab) {
		t.using = append(t.using, tab)
	}
	t.spansMu.Unlock()
}

// KeepReads makes the transaction depend on what the statement has read.
func (t *Txn) KeepReads() error {
	for _, tab := range t.using {
		if !slices.Contains(t.used, tab) {
			t.used = append(t.used, tab)
		}
	}
	t.using = nil
	for _, s := range t.spans {
		if s.begin == nil {
			continue // nothing consumed
		}
		if err := t.tr.AddReadConflictRange(fdb.KeyRange{Begin: s.begin, End: s.end}); err != nil {
			return err
		}
		if t.keep {
			t.reads = append(t.reads, s)
		}
	}
	t.spans = nil
	return nil
}

// Refresh moves the transaction to a newer read version, provided that nothing
// it relies on has changed. Reads that are not locking keep the old snapshot.
func (t *Txn) Refresh() error {
	t.ForgetReads()
	at := int64(0)
	if len(t.reads) > 0 {
		// Let FoundationDB check the reads by committing them without any
		// write. They are then valid just before the version of that commit.
		// Other transactions can commit at the very same version, after the
		// check, so continuing at that version would miss their writes.
		v, err := t.readVersion()
		if err != nil {
			return err
		}
		check, err := t.handle.CreateTransaction()
		if err != nil {
			return err
		}
		defer check.Cancel()
		check.SetReadVersion(v)
		for _, s := range t.reads {
			if err := check.AddReadConflictRange(fdb.KeyRange{Begin: s.begin, End: s.end}); err != nil {
				return err
			}
		}
		if err := check.AddWriteConflictKey(t.db.ks.nothing()); err != nil {
			return err
		}
		if err := check.Commit().Get(); err != nil {
			return err
		}
		if at, err = check.GetCommittedVersion(); err != nil {
			return err
		}
		at--
	}
	tr, err := t.handle.CreateTransaction()
	if err != nil {
		return err
	}
	if t.plain && !t.split {
		t.split, t.snap = true, t.tr
	} else {
		t.tr.Cancel()
	}
	if at > 0 {
		tr.SetReadVersion(at)
	}
	t.tr, t.readAt = tr, at
	t.version = tr.Snapshot().Get(metadataVersionKey)
	t.catalog = nil
	for _, s := range t.reads {
		if err := tr.AddReadConflictRange(fdb.KeyRange{Begin: s.begin, End: s.end}); err != nil {
			return err
		}
	}
	for _, w := range t.log {
		if w.val == nil {
			tr.Clear(w.key)
		} else {
			tr.Set(w.key, w.val)
		}
	}
	return nil
}

type write struct {
	key fdb.Key
	val []byte // nil: cleared
}

// rowChange is a row written by the transaction, or deleted if row is nil.
type rowChange struct {
	table *Table
	key   fdb.Key
	row   Row
	old   Row  // what the transaction found there, nil if nothing; not set in behind
	added int8 // to the number of rows
}

// snapshot returns the transaction for reads that are not locking. It shows
// the data as of the first such read plus the transaction's own changes.
func (t *Txn) snapshot() (fdb.Snapshot, error) {
	t.snapMu.Lock()
	defer t.snapMu.Unlock()
	t.plain = true
	if !t.split {
		return t.tr.Snapshot(), nil
	}
	if len(t.behind) == 0 {
		return t.snap.Snapshot(), nil
	}
	// The snapshot may hold other versions of the changed rows than those
	// the changes were based on, so replace their index entries as a whole.
	old := make([]fdb.FutureByteSlice, len(t.behind))
	for i, c := range t.behind {
		if len(c.table.Indexes) > 0 {
			old[i] = t.snap.Snapshot().Get(c.key)
		}
	}
	entries := map[string]map[string]bool{} // of each row, as they are in snap
	for i, c := range t.behind {
		k := string(c.key)
		if old[i] != nil && entries[k] == nil {
			entries[k] = map[string]bool{}
			v, err := old[i].Get()
			if err != nil {
				return fdb.Snapshot{}, err
			}
			if v != nil {
				if v, err = c.table.complete(t.snap.Snapshot(), c.key, v); err != nil {
					return fdb.Snapshot{}, err
				}
				row, err := c.table.DecodeRow(c.key, v)
				if err != nil {
					return fdb.Snapshot{}, err
				}
				for _, ix := range c.table.Indexes {
					e, _, _ := c.table.indexEntry(ix, row)
					entries[k][string(e)] = true
				}
			}
		}
	}
	for _, c := range t.behind {
		k := string(c.key)
		for e := range entries[k] {
			t.snap.Clear(fdb.Key(e))
			delete(entries[k], e)
		}
		if c.row == nil {
			t.snap.Clear(c.key)
			continue
		}
		val, parts := storedRow(c.table.EncodeRow(c.row))
		t.snap.Set(c.key, val)
		for i, p := range parts {
			t.snap.Set(c.table.partKey(c.key, i), p)
		}
		for _, ix := range c.table.Indexes {
			e, v, _ := c.table.indexEntry(ix, c.row)
			t.snap.Set(e, v)
			entries[k][string(e)] = true
		}
	}
	t.behind = nil
	return t.snap.Snapshot(), nil
}
