package store

import (
	"errors"
	"hash/maphash"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Row locks make transactions wait for each other instead of conflicting. They
// are a courtesy only: whether a transaction may commit is decided by
// FoundationDB. So nothing is wrong if a lock is lost, or held twice.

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

// LockMode is how transactions deal with others that change the same rows.
type LockMode int8

const (
	// LockLocal makes them wait for those of the same server.
	LockLocal LockMode = iota
	// LockOptimistic never waits: of two transactions the second to commit
	// fails.
	LockOptimistic
	// LockPessimistic makes them wait for those of all servers; see Peers.
	LockPessimistic
)

// txnID identifies a transaction among those of all servers.
type txnID struct{ server, number uint64 }

func (a txnID) less(b txnID) bool {
	return a.server < b.server || a.server == b.server && a.number < b.number
}

// lockHolder is a transaction, of this server or of another, as the lock table
// sees it. The table guards everything but id.
type lockHolder struct {
	id      txnID
	session uint64   // Txn.Session, 0 for one of another server
	locks   []string // keys of locked rows
	waiting *rowLock
	victim  bool // of a deadlock
}

type rowLock struct {
	owner *lockHolder
	queue []*lockWaiter
}

type lockWaiter struct {
	holder  *lockHolder
	since   time.Time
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

var errDeadlock = fdb.Error{Code: ErrNotCommitted}

// request locks key for h, which waits for at most one lock at a time. If
// somebody else has it, h joins the queue if it is to wait.
func (l *lockTable) request(h *lockHolder, key string, wait bool) (*rowLock, *lockWaiter, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	k := l.locks[key]
	switch {
	case k == nil:
		l.locks[key] = &rowLock{owner: h}
		h.locks = append(h.locks, key)
		return nil, nil, nil
	case k.owner == h:
		return nil, nil, nil
	case !wait:
		return nil, nil, ErrLockNoWait
	}
	for o := k.owner; o.waiting != nil; {
		if o = o.waiting.owner; o == h {
			h.victim = true
			return nil, nil, errDeadlock
		}
	}
	w := &lockWaiter{h, time.Now(), make(chan struct{})}
	k.queue = append(k.queue, w)
	h.waiting = k
	return k, w, nil
}

// limits is what ends waiting for a lock.
type limits struct {
	wait       time.Duration
	stop, gone <-chan struct{}
	// circle, if not nil, looks for a deadlock among several servers.
	circle func() bool
}

// How long to wait before looking for a deadlock, and until the next time.
const (
	firstCircle = 30 * time.Millisecond
	nextCircle  = 500 * time.Millisecond
)

// wait returns when h has the lock or gives up.
func (l *lockTable) wait(h *lockHolder, k *rowLock, w *lockWaiter, end limits) error {
	if end.wait == 0 {
		end.wait = lockWaitTimeout
	}
	timer := time.NewTimer(end.wait)
	defer timer.Stop()
	var look <-chan time.Time
	if end.circle != nil {
		t := time.NewTimer(firstCircle)
		defer t.Stop()
		look = t.C
	}
	why := error(nil)
	for why == nil {
		select {
		case <-w.granted:
			return nil
		case <-timer.C:
			why = ErrLockTimeout
		case <-end.stop:
			why = ErrInterrupted
		case <-end.gone:
			why = ErrInterrupted
		case <-look:
			if end.circle() {
				why = errDeadlock
			}
			look = time.After(nextCircle)
		}
	}
	// Unless the lock was granted in the last moment:
	l.mu.Lock()
	defer l.mu.Unlock()
	if k.owner == h {
		return nil
	}
	k.queue = slices.DeleteFunc(k.queue, func(o *lockWaiter) bool { return o == w })
	h.waiting = nil
	h.victim = why == errDeadlock
	return why
}

// LockWait is a transaction that waits for another one's row lock.
type LockWait struct {
	Waiting, Blocking uint64 // Txn.Session, 0 for a transaction of another server
	Since             time.Time
	Table             *Table // nil if not known, as for locks that servers share
}

// LockWaits lists who waits for locks that this server keeps.
func (d *DB) LockWaits(c *Catalog) (list []LockWait) {
	l := d.locks
	var keys []string
	l.mu.Lock()
	for key, k := range l.locks {
		for _, w := range k.queue {
			list, keys = append(list, LockWait{Waiting: w.holder.session, Blocking: k.owner.session, Since: w.since}), append(keys, key)
		}
	}
	l.mu.Unlock()
	if len(list) == 0 {
		return nil
	}
	for _, s := range c.Schemas {
		for _, t := range s.Tables {
			for i, key := range keys {
				if len(t.rowPrefix) > 0 && strings.HasPrefix(key, string(t.rowPrefix)) {
					list[i].Table = t
				}
			}
		}
	}
	return list
}

// release passes on h's locks. version is that of its commit, or 0.
func (l *lockTable) release(h *lockHolder, version int64) {
	l.mu.Lock()
	defer l.mu.Unlock()
	for _, key := range h.locks {
		if version > 0 {
			s := l.slot(key)
			for v := s.Load(); v < version && !s.CompareAndSwap(v, version); v = s.Load() {
			}
		}
		k := l.locks[key]
		if len(k.queue) == 0 {
			delete(l.locks, key)
			continue
		}
		w := k.queue[0]
		k.queue = k.queue[1:]
		k.owner, w.holder.waiting = w.holder, nil
		w.holder.locks = append(w.holder.locks, key)
		close(w.granted)
	}
	h.locks = nil
}

// acquire locks the row with the given key in the way of t's lock mode. It
// returns the version of the last commit that is known to have changed it.
func (t *Txn) acquire(key string, wait bool) (waited bool, changed int64, err error) {
	switch {
	case t.LockMode == LockOptimistic:
		return false, 0, nil
	case t.sharesLocks():
		return t.db.peers.acquire(t, lockName(key), wait)
	}
	l := t.db.locks
	t.held.session = t.Session
	k, w, err := l.request(&t.held, key, wait)
	if w != nil {
		done := t.waits()
		err = l.wait(&t.held, k, w, limits{wait: t.LockWait, stop: t.Stop})
		done(true)
	}
	return w != nil, l.slot(key).Load(), err
}

// unlock gives up all row locks. version is that of t's commit, or 0.
func (t *Txn) unlock(version int64) {
	if len(t.held.locks) > 0 {
		t.db.locks.release(&t.held, version)
	}
	if len(t.asked) > 0 {
		for _, p := range t.asked {
			p.release(t.held.id.number, version)
		}
		t.asked = nil
	}
	t.held.victim = false
}

// lockRow locks a row that the statement is about to read or has just read.
func (t *Txn) lockRow(key fdb.Key, wait bool) error {
	_, changed, err := t.acquire(string(key), wait)
	if err != nil {
		return err
	}
	return t.checkStale(changed)
}

// lockNew locks the rows with the given keys, which are to be inserted: whoever
// has just written one of them decides whether it is a duplicate.
func (t *Txn) lockNew(keys []fdb.Key) error {
	if t.sharesLocks() && len(keys) > 1 {
		for _, a := range t.askLocks(keys) {
			if !a.taken(t.Stop) {
				continue
			}
			if _, changed, err := t.db.peers.acquire(t, a.name, true); err != nil {
				return err
			} else if err := t.checkStale(changed); err != nil {
				return err
			}
		}
		return nil
	}
	for _, k := range keys {
		if waited, changed, err := t.acquire(string(k), true); err != nil {
			return err
		} else if waited {
			if err := t.checkStale(changed); err != nil {
				return err
			}
		}
	}
	return nil
}

// sharesLocks reports whether t's row locks are those of all servers.
func (t *Txn) sharesLocks() bool { return t.LockMode == LockPessimistic && t.db.peers != nil }

// askLocks asks for locks of rows that the statement is going to need, so that
// the questions travel at the same time as each other and as the reads. That is
// safe because what is read does not depend on when: a change after the
// transaction's read version is noticed when the lock is there.
func (t *Txn) askLocks(keys []fdb.Key) []lockAsked {
	names := make([]string, len(keys))
	for i, k := range keys {
		names[i] = lockName(string(k))
	}
	return t.db.peers.ask(t, names)
}

// awaitLock returns when t has a lock that it has asked for.
func (t *Txn) awaitLock(a lockAsked) error {
	taken := a.taken(t.Stop)
	changed := a.q.changed
	if taken {
		var err error
		if _, changed, err = t.db.peers.acquire(t, a.name, true); err != nil {
			return err
		}
	}
	return t.checkStale(changed)
}

// checkStale tells whether what was changed at a version is too new for t.
func (t *Txn) checkStale(changed int64) error {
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
type span struct {
	begin, end fdb.Key
	noted      bool // by FoundationDB, when it was read
}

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
		if !s.noted {
			if err := t.tr.AddReadConflictRange(fdb.KeyRange{Begin: s.begin, End: s.end}); err != nil {
				return err
			}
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
