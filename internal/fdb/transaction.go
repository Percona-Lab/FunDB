package fdb

// #define FDB_API_VERSION 900
// #include <foundationdb/fdb_c.h>
//
// // These return at once and never call Go.
// #cgo noescape fdb_transaction_get
// #cgo nocallback fdb_transaction_get
// #cgo noescape fdb_transaction_get_range
// #cgo nocallback fdb_transaction_get_range
// #cgo noescape fdb_transaction_set
// #cgo nocallback fdb_transaction_set
// #cgo noescape fdb_transaction_clear_range
// #cgo nocallback fdb_transaction_clear_range
// #cgo noescape fdb_transaction_atomic_op
// #cgo nocallback fdb_transaction_atomic_op
// #cgo noescape fdb_transaction_add_conflict_range
// #cgo nocallback fdb_transaction_add_conflict_range
import "C"

import (
	"runtime"
	"slices"
	"sync"
)

// Transaction is a transaction. Several goroutines may use it. It ends with
// Cancel, also after Commit; if that is forgotten, it ends some time after nobody
// has it any more.
type Transaction struct{ *transaction }

type transaction struct {
	*core
	forgotten runtime.Cleanup
	under     *under // nil without layers
	past      *Past  // nil if the transaction ends after five seconds
	over      []*Over
}

// core is what the C library has. Its results do not refer to the transaction, or
// else that would never be collected.
type core struct {
	mu    sync.Mutex
	ptr   *C.FDBTransaction // nil after Cancel
	first *pending
}

// CreateTransaction begins a transaction.
func (d Database) CreateTransaction() (Transaction, error) {
	c := &core{}
	if err := check(C.fdb_database_create_transaction(d.ptr, &c.ptr)); err != nil {
		return Transaction{}, err
	}
	t := &transaction{core: c}
	t.forgotten = runtime.AddCleanup(t, (*core).end, c)
	return Transaction{t}, nil
}

// Exists tells whether t is a transaction at all.
func (t Transaction) Exists() bool { return t.transaction != nil }

// Cancel ends the transaction and releases its memory. Reads under way fail, and so
// do those that were finished but not looked at. It may be called again.
func (t Transaction) Cancel() {
	t.forgotten.Stop()
	t.end()
	if t.past != nil {
		t.past.end()
	}
}

func (c *core) end() {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.ptr == nil {
		return
	}
	for p := c.first; p != nil; p = p.next {
		C.fdb_future_destroy(p.ptr)
		p.ptr = nil
	}
	C.fdb_transaction_destroy(c.ptr)
	c.ptr, c.first = nil, nil
}

// remove returns a result that somebody wants to read, or nil if it is gone.
func (c *core) remove(p *pending) *C.FDBFuture {
	c.mu.Lock()
	defer c.mu.Unlock()
	f := p.ptr
	if f == nil {
		return nil
	}
	if p.prev != nil {
		p.prev.next = p.next
	} else {
		c.first = p.next
	}
	if p.next != nil {
		p.next.prev = p.prev
	}
	p.ptr, p.prev, p.next = nil, nil, nil
	return f
}

// ask starts a request.
func ask[T any](t *transaction, take func(*C.FDBFuture) (T, error), start func(*C.FDBTransaction) *C.FDBFuture) *future[T] {
	p := &pending{core: t.core}
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.ptr != nil {
		p.ptr = start(t.ptr)
		if p.next = t.first; p.next != nil {
			p.next.prev = p
		}
		t.first = p
	}
	return &future[T]{of: t, pending: p, take: take}
}

// change does something that has no result.
func (t *transaction) change(do func(*C.FDBTransaction)) {
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.ptr != nil {
		do(t.ptr)
	}
}

func flag(b bool) C.fdb_bool_t {
	if b {
		return 1
	}
	return 0
}

func (t *transaction) get(key Key, snapshot bool) FutureByteSlice {
	if suffix, sums, covered := t.suffix(key); covered {
		return t.layered(suffix, sums, snapshot)
	}
	if _, at := t.overOf(key); at != nil {
		return t.getOver(key, at, snapshot)
	}
	return t.single(key, snapshot)
}

func (t *transaction) single(key Key, snapshot bool) FutureByteSlice {
	if t.past != nil {
		return t.past.get(t, key, snapshot)
	}
	return t.read(key, snapshot)
}

func (t *transaction) read(key Key, snapshot bool) FutureByteSlice {
	return ask(t, takeValue, func(p *C.FDBTransaction) *C.FDBFuture {
		return C.fdb_transaction_get(p, pointer(key), C.int(len(key)), flag(snapshot))
	})
}

// Get reads the value of a key.
func (t Transaction) Get(key KeyConvertible) FutureByteSlice { return t.get(key.FDBKey(), false) }

// GetReadVersion returns the version that the transaction reads.
func (t Transaction) GetReadVersion() FutureInt64 {
	if t.past != nil {
		return t.past.started()
	}
	return t.readVersion()
}

func (t *transaction) readVersion() FutureInt64 {
	return ask(t, takeInt64, func(p *C.FDBTransaction) *C.FDBFuture { return C.fdb_transaction_get_read_version(p) })
}

// SetReadVersion has it read a version that is known already.
func (t Transaction) SetReadVersion(version int64) {
	t.change(func(p *C.FDBTransaction) { C.fdb_transaction_set_read_version(p, C.int64_t(version)) })
}

// Commit makes the changes permanent.
func (t Transaction) Commit() FutureNil {
	return FutureNil{ask(t.transaction, takeNothing, func(p *C.FDBTransaction) *C.FDBFuture { return C.fdb_transaction_commit(p) })}
}

// GetCommittedVersion returns the version of the changes after Commit.
func (t Transaction) GetCommittedVersion() (int64, error) {
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.ptr == nil {
		return 0, Error{Code: errCancelled}
	}
	var v C.int64_t
	err := check(C.fdb_transaction_get_committed_version(t.ptr, &v))
	return int64(v), err
}

// OnError waits as long as FoundationDB advises and starts the transaction over. It
// fails with err if that is not worth a retry.
func (t Transaction) OnError(err Error) FutureNil {
	return FutureNil{ask(t.transaction, takeNothing, func(p *C.FDBTransaction) *C.FDBFuture {
		return C.fdb_transaction_on_error(p, C.fdb_error_t(err.Code))
	})}
}

// Set writes a key.
func (t Transaction) Set(key KeyConvertible, value []byte) {
	k := key.FDBKey()
	t.noteSet(k)
	t.wipe(k)
	if t.past != nil {
		t.past.note(k, append([]byte{}, value...))
	}
	t.set(k, value)
}

func (t *transaction) set(k Key, value []byte) {
	t.change(func(p *C.FDBTransaction) {
		C.fdb_transaction_set(p, pointer(k), C.int(len(k)), pointer(value), C.int(len(value)))
	})
}

// Clear removes a key.
func (t Transaction) Clear(key KeyConvertible) {
	k := key.FDBKey()
	t.noteClear(k)
	t.wipe(k)
	if t.past != nil {
		t.past.note(k, nil)
	}
	t.clear(k)
}

func (t *transaction) clear(k Key) {
	t.change(func(p *C.FDBTransaction) { C.fdb_transaction_clear(p, pointer(k), C.int(len(k))) })
}

// ClearRange removes all keys of a range. With layers it removes only the own ones,
// so it is for ranges that nobody reads any more.
func (t Transaction) ClearRange(r ExactRange) {
	b, e := r.FDBRangeKeys()
	begin, end := b.FDBKey(), e.FDBKey()
	if from, _, covered := t.suffix(begin); covered {
		t.clearRange(join(t.under.Gone, from), join(t.under.Gone, end[len(t.under.Own):]))
	}
	t.clearRange(begin, end)
}

func (t *transaction) clearRange(begin, end Key) {
	t.change(func(p *C.FDBTransaction) {
		C.fdb_transaction_clear_range(p, pointer(begin), C.int(len(begin)), pointer(end), C.int(len(end)))
	})
}

func (t Transaction) atomic(op C.FDBMutationType, key KeyConvertible, value []byte) {
	k := key.FDBKey()
	if _, sums, covered := t.suffix(k); covered && (!sums || op != C.FDB_MUTATION_TYPE_ADD) {
		panic("this atomic operation does not know about layers")
	}
	t.change(func(p *C.FDBTransaction) {
		C.fdb_transaction_atomic_op(p, pointer(k), C.int(len(k)), pointer(value), C.int(len(value)), op)
	})
}

// Add adds a little-endian number to the stored one.
func (t Transaction) Add(key KeyConvertible, value []byte) {
	t.atomic(C.FDB_MUTATION_TYPE_ADD, key, value)
}

// Max stores the larger of two little-endian numbers.
func (t Transaction) Max(key KeyConvertible, value []byte) {
	t.atomic(C.FDB_MUTATION_TYPE_MAX, key, value)
}

// CompareAndClear removes a key if it has this value.
func (t Transaction) CompareAndClear(key KeyConvertible, value []byte) {
	t.atomic(C.FDB_MUTATION_TYPE_COMPARE_AND_CLEAR, key, value)
}

// SetVersionstampedKey puts the version of the commit into the key.
func (t Transaction) SetVersionstampedKey(key KeyConvertible, value []byte) {
	t.atomic(C.FDB_MUTATION_TYPE_SET_VERSIONSTAMPED_KEY, key, value)
}

// SetPast does the same for a key from PastKey. As no transaction relies on one, it is no
// conflict, which would count for the size of the transaction.
func (t Transaction) SetPast(key Key, value []byte) {
	t.change(func(p *C.FDBTransaction) {
		C.fdb_transaction_set_option(p, C.FDB_TR_OPTION_NEXT_WRITE_NO_WRITE_CONFLICT_RANGE, nil, 0)
		C.fdb_transaction_atomic_op(p, pointer(key), C.int(len(key)), pointer(value), C.int(len(value)), C.FDB_MUTATION_TYPE_SET_VERSIONSTAMPED_KEY)
	})
}

// SetVersionstampedValue puts the version of the commit into the value.
func (t Transaction) SetVersionstampedValue(key KeyConvertible, value []byte) {
	t.atomic(C.FDB_MUTATION_TYPE_SET_VERSIONSTAMPED_VALUE, key, value)
}

func (t Transaction) conflict(kind C.FDBConflictRangeType, begin, end Key) error {
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.ptr == nil {
		return Error{Code: errCancelled}
	}
	err := check(C.fdb_transaction_add_conflict_range(t.ptr, pointer(begin), C.int(len(begin)), pointer(end), C.int(len(end)), kind))
	if t.past != nil && gone(err) {
		return nil // it cannot commit any more
	}
	return err
}

// AddReadConflictRange has the commit fail if somebody changes the range.
func (t Transaction) AddReadConflictRange(r ExactRange) error {
	b, e := r.FDBRangeKeys()
	return t.conflict(C.FDB_CONFLICT_RANGE_TYPE_READ, b.FDBKey(), e.FDBKey())
}

// AddReadConflictKey does the same for one key.
func (t Transaction) AddReadConflictKey(key KeyConvertible) error {
	k := key.FDBKey()
	return t.conflict(C.FDB_CONFLICT_RANGE_TYPE_READ, k, after(k))
}

// AddWriteConflictRange has others fail that read the range, as if it was changed.
func (t Transaction) AddWriteConflictRange(r ExactRange) error {
	b, e := r.FDBRangeKeys()
	return t.conflict(C.FDB_CONFLICT_RANGE_TYPE_WRITE, b.FDBKey(), e.FDBKey())
}

// AddWriteConflictKey does the same for one key.
func (t Transaction) AddWriteConflictKey(key KeyConvertible) error {
	k := key.FDBKey()
	return t.conflict(C.FDB_CONFLICT_RANGE_TYPE_WRITE, k, after(k))
}

// after returns the next possible key.
func after(k Key) Key { return append(slices.Clip(k), 0) }

// Snapshot reads without conflicts with others who change what was read.
type Snapshot struct{ *transaction }

// Snapshot returns a view for such reads.
func (t Transaction) Snapshot() Snapshot { return Snapshot{t.transaction} }

// Get reads the value of a key.
func (s Snapshot) Get(key KeyConvertible) FutureByteSlice { return s.get(key.FDBKey(), true) }

// GetEstimatedRangeSizeBytes estimates how much there is in a range.
func (s Snapshot) GetEstimatedRangeSizeBytes(r ExactRange) FutureInt64 {
	b, e := r.FDBRangeKeys()
	return s.estimate(b.FDBKey(), e.FDBKey())
}

func (t *transaction) estimate(begin, end Key) FutureInt64 {
	if own, base, covered := t.both(begin, end); covered {
		a, b := t.estimateOwn(own.Begin.FDBKey(), own.End.FDBKey()), t.estimateOwn(base.Begin.FDBKey(), base.End.FDBKey())
		return computed(func() (int64, error) {
			n, err := a.Get()
			if err != nil {
				return 0, err
			}
			m, err := b.Get()
			return n + m, err
		})
	}
	return t.estimateOwn(begin, end)
}

func (t *transaction) estimateOwn(begin, end Key) FutureInt64 {
	return ask(t, takeInt64, func(p *C.FDBTransaction) *C.FDBFuture {
		return C.fdb_transaction_get_estimated_range_size_bytes(p, pointer(begin), C.int(len(begin)), pointer(end), C.int(len(end)))
	})
}

// GetRangeSplitPoints returns keys that divide a range into parts of about size
// bytes, with its begin and end.
func (s Snapshot) GetRangeSplitPoints(r ExactRange, size int64) FutureKeyArray {
	b, e := r.FDBRangeKeys()
	begin, end := b.FDBKey(), e.FDBKey()
	if own, base, covered := s.both(begin, end); covered {
		return s.layeredPoints(s.points(own.Begin.FDBKey(), own.End.FDBKey(), size), s.points(base.Begin.FDBKey(), base.End.FDBKey(), size))
	}
	return s.points(begin, end, size)
}

func (t *transaction) points(begin, end Key, size int64) FutureKeyArray {
	return ask(t, takeKeys, func(p *C.FDBTransaction) *C.FDBFuture {
		return C.fdb_transaction_get_range_split_points(p, pointer(begin), C.int(len(begin)), pointer(end), C.int(len(end)), C.int64_t(size))
	})
}
