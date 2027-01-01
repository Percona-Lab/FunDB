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

// manyLocks is from when on it is worth a look whether a row has really changed.
const manyLocks = 1000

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

// tell notes whose transaction h is. Once h has locks, others may read that.
func (h *lockHolder) tell(session uint64) {
	if h.session != session {
		h.session = session
	}
}

type rowLock struct {
	owner *lockHolder
	queue []*lockWaiter
}

type lockWaiter struct {
	holder  *lockHolder
	since   time.Time
	granted chan struct{}
	look    chan struct{} // tells it to look for a deadlock now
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
	w := &lockWaiter{h, time.Now(), make(chan struct{}), make(chan struct{}, 1)}
	k.queue = append(k.queue, w)
	h.waiting = k
	return k, w, nil
}

// limits is what ends waiting for a lock.
type limits struct {
	wait       time.Duration
	stop, gone <-chan struct{}
	// circle, if not nil, looks for a deadlock among several servers. looks tells how
	// long that takes.
	circle func() bool
	looks  *atomic.Int64
}

// lookShare limits what looking for deadlocks costs: it takes one part in so many of
// the time that is spent waiting.
const lookShare = 5

// wait returns when h has the lock or gives up.
func (l *lockTable) wait(h *lockHolder, k *rowLock, w *lockWaiter, end limits) error {
	if end.wait == 0 {
		end.wait = lockWaitTimeout
	}
	timer := time.NewTimer(end.wait)
	defer timer.Stop()
	var look <-chan time.Time
	begin := time.Now()
	if end.circle != nil {
		t := time.NewTimer(lookShare * time.Duration(end.looks.Load()))
		defer t.Stop()
		look = t.C
	}
	why := error(nil)
	for why == nil {
		found := false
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
			found = true
		case <-w.look:
			found = true
		}
		if found && end.circle != nil {
			// The wait that closes a circle finds it when it looks for the first
			// time. Later looks are for what that has missed.
			at := time.Now()
			if end.circle() {
				why = errDeadlock
			}
			took := time.Since(at)
			end.looks.Store((end.looks.Load()*7 + int64(took)) / 8)
			look = time.After(max(at.Sub(begin), lookShare*took))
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

// look makes the transaction id, which waits for the lock with a name, look for a deadlock.
func (l *lockTable) look(id txnID, name string) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if k := l.locks[name]; k != nil {
		for _, w := range k.queue {
			if w.holder.id == id {
				select {
				case w.look <- struct{}{}:
				default:
				}
			}
		}
	}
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
				if slices.ContainsFunc(t.Leaves(), func(l *Table) bool { return l.locksAt(key) }) {
					list[i].Table = t
				}
			}
		}
	}
	return list
}

// locksAt reports whether key is that of a row of t or of an entry in one of its unique indexes.
func (t *Table) locksAt(key string) bool {
	return len(t.rowPrefix) > 0 && strings.HasPrefix(key, string(t.rowPrefix)) ||
		slices.ContainsFunc(t.Indexes, func(ix *Index) bool { return ix.Unique && strings.HasPrefix(key, string(ix.prefix)) })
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
	t.held.tell(t.Session)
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
	if !wait && t.meets() {
		if locked, err := t.lockedByPrepared(key); err != nil {
			return err
		} else if locked {
			return ErrLockNoWait
		}
	}
	_, changed, err := t.acquire(fdb.Text(key), wait)
	if err != nil {
		return err
	}
	return t.checkStale(changed, key)
}

// lockNew locks keys that are to be inserted, those of rows and of entries in unique
// indexes: whoever has just written one of them decides whether it is a duplicate.
func (t *Txn) lockNew(keys []fdb.Key) error {
	if t.LockMode == LockOptimistic {
		return nil
	}
	if t.sharesLocks() {
		for i, a := range t.askLocks(keys) {
			if err := t.awaitLock(a, keys[i]); err != nil {
				return err
			}
		}
		return nil
	}
	for _, k := range keys {
		if err := t.lockRow(k, true); err != nil {
			return err
		}
	}
	return nil
}

// newKeys returns what an INSERT of rows has to lock: for each the key of the row, which is
// in keys, and those of its entries in unique indexes. leaves has the part for each row if
// tab has parts.
func (t *Txn) newKeys(tab *Table, leaves []*Table, keys []fdb.Key, rows []Row) []fdb.Key {
	if t.LockMode == LockOptimistic || !slices.ContainsFunc(tab.Indexes, func(ix *Index) bool { return ix.Unique }) {
		return keys
	}
	all := make([]fdb.Key, 0, 2*len(keys))
	for i, row := range rows {
		if leaves != nil {
			tab = leaves[i]
		}
		all = append(all, keys[i])
		for _, ix := range tab.Indexes {
			if k := tab.uniqueEntry(ix, row); k != nil {
				all = append(all, k)
			}
		}
	}
	return all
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
func (t *Txn) awaitLock(a lockAsked, key fdb.Key) error {
	taken := a.taken(t.Stop)
	changed := a.q.changed
	if taken {
		var err error
		if _, changed, err = t.db.peers.acquire(t, a.name, true); err != nil {
			return err
		}
	}
	return t.checkStale(changed, key)
}

// checkStale tells whether what was changed at a version is too new for t.
func (t *Txn) checkStale(changed int64, key fdb.Key) error {
	t.locked++
	if changed == 0 {
		return nil
	}
	v, err := t.readVersion()
	if err != nil || changed <= v {
		return err
	}
	// It may have been another row with the same slot. That is rare, but not for somebody
	// with very many rows, who would begin again and again.
	if t.locked > manyLocks {
		_, err := t.unchanged([]*span{{begin: key, end: after(key)}}, v)
		var fe fdb.Error
		if !errors.As(err, &fe) || fe.Code != ErrNotCommitted {
			return err
		}
	}
	return ErrStale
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
	begin, end fdb.Key // a single key if end is nil
	noted      bool    // by FoundationDB, when it was read
	firm       bool    // a constraint depends on it, see PrepareOptions
}

// keys returns what s covers.
func (s *span) keys() fdb.KeyRange {
	if s.end == nil {
		return fdb.KeyRange{Begin: s.begin, End: after(s.begin)}
	}
	return fdb.KeyRange{Begin: s.begin, End: s.end}
}

func (t *Txn) relyOn(s *span) {
	t.spansMu.Lock()
	t.spans = append(t.spans, s)
	t.spansMu.Unlock()
}

// guard notes a row that a statement has read FOR UPDATE.
func (t *Txn) guard(k fdb.Key) {
	if t.keep || t.meets() {
		t.spansMu.Lock()
		t.guards = append(t.guards, k)
		t.spansMu.Unlock()
	}
}

// keepGuards makes others that rely on such rows conflict with t, if it commits
// anything, although it may not write the rows.
func (t *Txn) keepGuards(list []fdb.Key) error {
	for _, k := range list {
		if err := t.tr.AddWriteConflictKey(k); err != nil {
			return err
		}
	}
	return nil
}

func after(k fdb.Key) fdb.Key { return append(k[:len(k):len(k)], 0) }

// ForgetReads drops what the current statement has read so far, because it
// will run again.
func (t *Txn) ForgetReads() { t.spans, t.using, t.guards = nil, nil, nil }

// use notes that the current statement depends on the definition of tab.
func (t *Txn) use(tab *Table) {
	if tab = tab.Whole(); tab.main != nil {
		tab = tab.main
	}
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
			if err := t.tr.AddReadConflictRange(s.keys()); err != nil {
				return err
			}
		}
		if t.keep {
			t.reads = append(t.reads, s)
		}
	}
	t.spans = nil
	if len(t.guards) > 0 {
		if err := t.keepGuards(t.guards); err != nil {
			return err
		}
		t.guarded, t.guards = append(t.guarded, t.guards...), nil
	}
	return nil
}

// Refresh moves the transaction to a newer read version, provided that nothing
// it relies on has changed. Reads that are not locking keep the old snapshot.
func (t *Txn) Refresh() error {
	t.ForgetReads()
	at := int64(0)
	if len(t.reads) > 0 {
		// If they are unchanged, they are valid just before the version of that
		// commit. Other transactions can commit at the very same version, after
		// the check, so continuing at that version would miss their writes.
		v, err := t.readVersion()
		if err != nil {
			return err
		}
		if at, err = t.unchanged(t.reads, v); err != nil {
			return err
		}
		at--
	}
	tr, err := t.transaction(t.handle, max(at, 0))
	if err != nil {
		return err
	}
	if t.plain && !t.split {
		t.split, t.snap, t.snapCatalog = true, t.tr, t.catalog
	} else {
		t.tr.Cancel()
	}
	alone := t.tr.Detached()
	t.extend(tr)
	t.tr, t.readAt, t.begun = tr, at, time.Now()
	if alone && t.Lasts() {
		if err := tr.Detach(); err != nil {
			return err
		}
	}
	t.version = tr.Snapshot().Get(metadataVersionKey)
	t.catalog = nil
	for _, s := range t.reads {
		if err := tr.AddReadConflictRange(s.keys()); err != nil {
			return err
		}
	}
	if err := t.keepGuards(t.guarded); err != nil {
		return err
	}
	for _, w := range t.log {
		tr.Put(fdb.Text(w.key), w.val)
	}
	return nil
}

// RecordChanged tells that a transaction wants to lock or change a row that
// somebody has changed since its snapshot, see Pinned. It ends the transaction.
type RecordChanged struct{ Table string }

func (e *RecordChanged) Error() string {
	return "Record has changed since last read in table '" + e.Table + "'; try restarting transaction"
}

func (e *RecordChanged) Unwrap() error { return fdb.Error{Code: ErrNotCommitted} }

// CheckSnapshot fails with RecordChanged if the transaction is Pinned and what the
// current statement has read for writing is not what the transaction's snapshot
// shows. Without a Refresh there is only one version, and Commit checks it.
func (t *Txn) CheckSnapshot() error {
	if !t.Pinned || !t.split || !slices.ContainsFunc(t.spans, func(s *span) bool { return s.begin != nil }) {
		return nil
	}
	v, err := t.snap.GetReadVersion().Get()
	if err != nil {
		return err
	}
	_, err = t.unchanged(t.spans, v)
	var fe fdb.Error
	if errors.As(err, &fe) && fe.Code == ErrNotCommitted {
		e := &RecordChanged{}
		if len(t.using) > 0 {
			e.Table = t.using[0].Name
		}
		return e
	}
	return err
}

// Confirm returns ErrStale if what the current statement has read for writing is
// not up to date any more. Rows that others have changed are mostly noticed
// when they are locked, but not that there are more or fewer of them.
func (t *Txn) Confirm() error {
	if !slices.ContainsFunc(t.spans, func(s *span) bool { return s.begin != nil }) {
		return nil
	}
	v, err := t.readVersion()
	if err != nil {
		return err
	}
	_, err = t.unchanged(t.spans, v)
	var fe fdb.Error
	if errors.As(err, &fe) && fe.Code == ErrNotCommitted {
		return ErrStale
	}
	return err
}

// unchanged fails if what spans contain has changed since version v. It lets
// FoundationDB check that by committing them without any write, and returns the
// version of that commit. For long transactions, it can look at the history instead.
func (t *Txn) unchanged(spans []*span, v int64) (int64, error) {
	at, err := t.unchangedNow(spans, v)
	if !t.Lasts() {
		return at, err
	}
	var fe fdb.Error
	if errors.As(err, &fe) && (fe.Code == ErrTransactionTooOld || fe.Code == ErrTransactionTooLarge) || err == nil && fdb.EarlyPast {
		return t.unchangedSince(spans, v)
	}
	return at, err
}

func (t *Txn) unchangedNow(spans []*span, v int64) (int64, error) {
	check, err := t.handle.CreateTransaction()
	if err != nil {
		return 0, err
	}
	defer check.Cancel()
	check.SetReadVersion(v)
	for _, s := range spans {
		if s.begin == nil {
			continue // nothing consumed
		}
		if err := check.AddReadConflictRange(s.keys()); err != nil {
			return 0, err
		}
	}
	if err := check.AddWriteConflictKey(t.db.ks.nothing()); err != nil {
		return 0, err
	}
	if err := check.Commit().Get(); err != nil {
		return 0, err
	}
	return check.GetCommittedVersion()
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
	old   Row // what the transaction found there, nil if nothing; not set in behind
	added int // to the number of rows
	count int // how many rows it stands for, 0 is one; key is nil then
	// Of large transactions there is only the encoding of both, or nothing at all if nobody
	// needs them.
	packed *packedRows
}

type packedRows struct{ row, old []byte }

// unpacked has the rows as such.
func (c *rowChange) unpacked() (rowChange, error) {
	x := *c
	if c.packed == nil {
		return x, nil
	}
	if c.packed == noRows {
		return x, fdb.Error{Code: ErrNotCommitted}
	}
	var err error
	if c.packed.row != nil {
		if x.row, err = c.table.DecodeRow(c.key, c.packed.row); err != nil {
			return x, err
		}
	}
	if c.packed.old != nil {
		x.old, err = c.table.DecodeRow(c.key, c.packed.old)
	}
	x.packed = nil
	return x, err
}

// noRows stands for rows that were not needed, unless the instance has got a binary log
// since then.
var noRows = &packedRows{}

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
	for i := range t.behind {
		c := &t.behind[i]
		if len(c.table.Indexes)+len(c.table.FullText) > 0 {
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
				for _, ix := range c.table.everyIndex() {
					c.table.entries(ix, row, func(e fdb.Key, _ []byte) { entries[k][string(e)] = true })
				}
			}
		}
	}
	for _, c := range t.behind {
		k := string(c.key)
		for e := range entries[k] {
			if isLevelOf(c.table, fdb.Key(e)) {
				continue // other rows have it too
			}
			t.snap.Clear(fdb.Key(e))
			delete(entries[k], e)
		}
		c, err := c.unpacked()
		if err != nil {
			return fdb.Snapshot{}, err
		}
		if c.row == nil {
			t.snap.Clear(c.key)
			continue
		}
		val, parts := c.table.storedRow(c.table.EncodeRow(c.row, t.packing()))
		t.snap.Set(c.key, val)
		for i, p := range parts {
			t.snap.Set(c.table.partKey(c.key, i), p)
		}
		for _, ix := range c.table.everyIndex() {
			c.table.entries(ix, c.row, func(e fdb.Key, v []byte) {
				t.snap.Set(e, v)
				entries[k][string(e)] = true
			})
		}
	}
	t.behind = nil
	return t.snap.Snapshot(), nil
}
