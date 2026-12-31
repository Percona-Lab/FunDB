package store

import (
	"encoding/binary"
	"errors"
	"slices"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Every server has in memory what the prepared transactions of the instance have locked.
// It learns about changes from their events, see prepared.go, but only when a transaction
// wants to know, and then with one read for all that ask at the same time.

// lockSet is what a prepared transaction has locked: single keys and ranges, without the
// prefix of the keyspace.
type lockSet struct {
	// changed are keys that it writes or has read FOR UPDATE, relied those that it has only
	// read. Both are in order.
	changed, relied []string
	ranges          []lockRange
}

type lockRange struct {
	begin, end string
	changed    bool // some of the keys in it are
}

// mostLocks is how many keys a transaction locks one by one. Of more, neighbours are locked
// together, with what is between them.
const mostLocks = 20_000

// squeeze returns ranges instead of keys if there are too many of them.
func squeeze(keys []string, changed bool) ([]string, []lockRange) {
	if len(keys) <= mostLocks {
		return keys, nil
	}
	each := len(keys)/mostLocks*4 + 1
	var list []lockRange
	for i := 0; i < len(keys); {
		of, _ := partOf(fdb.Bytes(keys[i]))
		j := i + 1
		for ; j < len(keys) && j < i+each; j++ {
			if p, _ := partOf(fdb.Bytes(keys[j])); p != of {
				break
			}
		}
		list = append(list, lockRange{strings.Clone(keys[i]), keys[j-1] + "\x00", changed})
		i = j
	}
	return nil, list
}

// finish puts the set in order and makes it small, unless it has to be exact.
func (l *lockSet) finish(exact bool) {
	slices.Sort(l.changed)
	slices.Sort(l.relied)
	l.changed, l.relied = slices.Compact(l.changed), slices.Compact(l.relied)
	l.relied = slices.DeleteFunc(l.relied, func(k string) bool {
		_, found := slices.BinarySearch(l.changed, k)
		return found
	})
	if !exact {
		var more []lockRange
		l.changed, more = squeeze(l.changed, true)
		l.ranges = append(l.ranges, more...)
		l.relied, more = squeeze(l.relied, false)
		l.ranges = append(l.ranges, more...)
	}
	slices.SortFunc(l.ranges, func(a, b lockRange) int { return strings.Compare(a.begin, b.begin) })
	joined := l.ranges[:0]
	for _, r := range l.ranges {
		if n := len(joined) - 1; n >= 0 && joined[n].changed == r.changed && r.begin <= joined[n].end {
			joined[n].end = max(joined[n].end, r.end)
			continue
		}
		joined = append(joined, r)
	}
	l.ranges = joined
}

func (l *lockSet) encode() []byte {
	var b []byte
	last := ""
	add := func(k string) {
		n := 0
		for n < len(k) && n < len(last) && k[n] == last[n] {
			n++
		}
		b = binary.AppendUvarint(b, uint64(n))
		b = binary.AppendUvarint(b, uint64(len(k)-n))
		b = append(b, k[n:]...)
		last = k
	}
	for _, list := range [][]string{l.changed, l.relied} {
		b = binary.AppendUvarint(b, uint64(len(list)))
		for _, k := range list {
			add(k)
		}
	}
	b = binary.AppendUvarint(b, uint64(len(l.ranges)))
	for _, r := range l.ranges {
		add(r.begin)
		add(r.end)
		if r.changed {
			b = append(b, 1)
		} else {
			b = append(b, 0)
		}
	}
	return b
}

var errPreparedBroken = errors.New("the record of a prepared transaction cannot be read")

func decodeLocks(b []byte) (l *lockSet, err error) {
	defer func() {
		if recover() != nil { // it is too short
			l, err = nil, errPreparedBroken
		}
	}()
	number := func() int {
		n, size := binary.Uvarint(b)
		if size <= 0 {
			panic(errPreparedBroken)
		}
		b = b[size:]
		return int(n)
	}
	last := ""
	next := func() string {
		same, more := number(), number()
		last = last[:same] + string(b[:more])
		b = b[more:]
		return last
	}
	l = &lockSet{}
	for _, list := range []*[]string{&l.changed, &l.relied} {
		for n := number(); n > 0; n-- {
			*list = append(*list, next())
		}
	}
	for n := number(); n > 0; n-- {
		r := lockRange{begin: next(), end: next()}
		r.changed = b[0] == 1
		b = b[1:]
		l.ranges = append(l.ranges, r)
	}
	return l, nil
}

// size is about how much memory the set takes.
func (l *lockSet) size() (n int64) {
	const each = 100 // to find a key
	for _, list := range [][]string{l.changed, l.relied} {
		for _, k := range list {
			n += int64(len(k)) + each
		}
	}
	for _, r := range l.ranges {
		n += int64(len(r.begin)+len(r.end)) + each
	}
	return n
}

// changes tells whether the set has a changed key in a range.
func (l *lockSet) changes(begin, end string) bool {
	if i, _ := slices.BinarySearch(l.changed, begin); i < len(l.changed) && l.changed[i] < end {
		return true
	}
	return slices.ContainsFunc(l.ranges, func(r lockRange) bool { return r.changed && r.begin < end && begin < r.end })
}

// preparedLocks are those of all prepared transactions as of a version.
type preparedLocks struct {
	mu      sync.Mutex
	version int64 // 0 if nothing is known yet
	wanted  int64
	loading chan struct{} // closed when what is being read has arrived
	fault   error         // of the last attempt

	all    map[int64]*preparedEntry
	keys   map[string][]int64 // who has locked a key
	ranges map[part]*rangeIndex
	bytes  int64
	held   map[int64]time.Time // tables that a DDL statement waits for, see holdTable

	waiting   int
	following bool
}

type preparedEntry struct {
	locks *lockSet
	gone  chan struct{} // closed when it has ended
}

// rangeIndex finds the ranges that contain a key.
type rangeIndex struct {
	list []ownedRange // ordered by where they begin
	most []string     // the largest end of all up to there
}

type ownedRange struct {
	lockRange
	id int64
}

func (x *rangeIndex) measure(from int) {
	x.most = x.most[:min(from, len(x.most))]
	for i := len(x.most); i < len(x.list); i++ {
		end := x.list[i].end
		if i > 0 {
			end = max(end, x.most[i-1])
		}
		x.most = append(x.most, end)
	}
}

func (x *rangeIndex) find(key string) (int64, bool) {
	i := sort.Search(len(x.list), func(i int) bool { return x.list[i].begin > key })
	for i--; i >= 0 && x.most[i] > key; i-- {
		if x.list[i].end > key {
			return x.list[i].id, true
		}
	}
	return 0, false
}

func (m *preparedLocks) reset() {
	for _, e := range m.all {
		close(e.gone)
	}
	m.all, m.keys, m.ranges, m.held, m.bytes = map[int64]*preparedEntry{}, map[string][]int64{}, map[part]*rangeIndex{}, map[int64]time.Time{}, 0
}

func (m *preparedLocks) add(id int64, l *lockSet) {
	if m.all[id] != nil {
		return
	}
	m.all[id] = &preparedEntry{l, make(chan struct{})}
	m.bytes += l.size()
	for _, list := range [][]string{l.changed, l.relied} {
		for _, k := range list {
			m.keys[k] = append(m.keys[k], id)
		}
	}
	for _, r := range l.ranges {
		p, _ := partOf(fdb.Bytes(r.begin))
		x := m.ranges[p]
		if x == nil {
			x = &rangeIndex{}
			m.ranges[p] = x
		}
		i := sort.Search(len(x.list), func(i int) bool { return x.list[i].begin > r.begin })
		x.list = slices.Insert(x.list, i, ownedRange{r, id})
		x.measure(i)
	}
}

func (m *preparedLocks) remove(id int64) {
	e := m.all[id]
	if e == nil {
		return
	}
	delete(m.all, id)
	close(e.gone)
	m.bytes -= e.locks.size()
	for _, list := range [][]string{e.locks.changed, e.locks.relied} {
		for _, k := range list {
			if ids := m.keys[k]; len(ids) == 1 {
				delete(m.keys, k)
			} else {
				m.keys[k] = slices.DeleteFunc(slices.Clone(ids), func(o int64) bool { return o == id })
			}
		}
	}
	seen := map[part]bool{}
	for _, r := range e.locks.ranges {
		p, _ := partOf(fdb.Bytes(r.begin))
		if x := m.ranges[p]; x != nil && !seen[p] {
			seen[p] = true
			if x.list = slices.DeleteFunc(x.list, func(o ownedRange) bool { return o.id == id }); len(x.list) == 0 {
				delete(m.ranges, p)
			} else {
				x.measure(0)
			}
		}
	}
}

// holder returns a prepared transaction that has locked a key.
func (m *preparedLocks) holder(key string) (int64, bool) {
	if ids := m.keys[key]; len(ids) > 0 {
		return ids[0], true
	}
	if len(m.ranges) == 0 {
		return 0, false
	}
	p, _ := partOf(fdb.Bytes(key))
	if x := m.ranges[p]; x != nil {
		return x.find(key)
	}
	return 0, false
}

// changing returns a prepared transaction that has changed something in a range.
func (m *preparedLocks) changing(begin, end string) (int64, bool) {
	for id, e := range m.all {
		if e.locks.changes(begin, end) {
			return id, true
		}
	}
	return 0, false
}

// preparedMemory is for how many versions events are read. Whoever has not looked for
// longer begins anew. Events remain for twice as long.
const preparedMemory = 30_000_000

// reach returns when m has everything up to a version.
func (d *DB) reach(v int64) error {
	m := &d.prepared
	m.mu.Lock()
	defer m.mu.Unlock()
	for tries := 0; m.version < v; tries++ {
		if m.fault != nil && tries > 0 {
			return m.fault
		}
		m.wanted = max(m.wanted, v)
		if ch := m.loading; ch != nil {
			m.mu.Unlock()
			<-ch
			m.mu.Lock()
			continue
		}
		ch, from, to := make(chan struct{}), m.version, m.wanted
		m.loading = ch
		m.mu.Unlock()
		news, at, err := d.readPrepared(from, to)
		m.mu.Lock()
		if m.fault = err; err == nil {
			m.take(news)
			m.version = at
		}
		m.loading = nil
		close(ch)
		if err != nil {
			return err
		}
	}
	return nil
}

// preparedNews is what has happened to prepared transactions.
type preparedNews struct {
	all  bool // these are all that there are
	list []preparedEvent
}

const (
	preparedBegun = 1 + iota
	preparedEnded
	preparedHold // a DDL statement waits for a table
)

type preparedEvent struct {
	kind  byte
	id    int64
	until int64 // of preparedHold, in milliseconds
	locks *lockSet
}

func (m *preparedLocks) take(n preparedNews) {
	if n.all || m.all == nil {
		// Those who wait for one that is still there would only look again.
		m.reset()
	}
	for _, e := range n.list {
		switch e.kind {
		case preparedBegun:
			m.add(e.id, e.locks)
		case preparedEnded:
			m.remove(e.id)
		case preparedHold:
			m.held[e.id] = time.UnixMilli(e.until)
		}
	}
}

// readPrepared reads what has happened between two versions, or everything if from is too
// long ago. It returns the version that this is of.
func (d *DB) readPrepared(from, to int64) (n preparedNews, at int64, err error) {
	h := d.handles[0]
	for try := 1; ; try++ {
		tr, err := h.CreateTransaction()
		if err != nil {
			return n, 0, err
		}
		if try == 1 {
			tr.SetReadVersion(to)
			at = to
		} else if at, err = tr.GetReadVersion().Get(); err != nil {
			tr.Cancel()
			return n, 0, err
		}
		n.all = from == 0 || at-from > preparedMemory || at < from
		if n.all {
			n.list, err = d.allPrepared(tr.Snapshot())
		} else {
			n.list, err = d.preparedSince(tr.Snapshot(), from)
		}
		tr.Cancel()
		var fe fdb.Error
		if err == nil || !errors.As(err, &fe) || try == 5 {
			return n, at, err
		}
	}
}

func (d *DB) preparedSince(view fdb.Snapshot, from int64) (list []preparedEvent, err error) {
	prefix := d.ks.key("j", "e")
	stamp := lastStamp(from)
	r := fdb.KeyRange{Begin: appendKey(appendKey(prefix, stamp[:]...), 0), End: appendKey(prefix, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff)}
	kvs, err := view.GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
	if err != nil {
		return nil, err
	}
	apart := map[int][]fdb.FutureByteSlice{}
	ended := map[int64]bool{}
	for _, kv := range kvs {
		b := kv.Value
		if len(b) < 9 {
			return nil, errPreparedBroken
		}
		e := preparedEvent{kind: b[0], id: int64(binary.BigEndian.Uint64(b[1:]))}
		switch b = b[9:]; e.kind {
		case preparedEnded:
			ended[e.id] = true
		case preparedHold:
			e.until = int64(binary.BigEndian.Uint64(b))
		case preparedBegun:
			if parts, n := binary.Uvarint(b); n <= 0 {
				return nil, errPreparedBroken
			} else if parts == 0 {
				if e.locks, err = decodeLocks(b[n:]); err != nil {
					return nil, err
				}
			} else {
				var reads []fdb.FutureByteSlice
				for i := range parts {
					reads = append(reads, view.Get(d.ks.key("j", "l", e.id, int64(i))))
				}
				apart[len(list)] = reads
			}
		}
		list = append(list, e)
	}
	for i, reads := range apart {
		var b []byte
		for _, r := range reads {
			v, err := r.Get()
			if err != nil {
				return nil, err
			}
			b = append(b, v...)
		}
		if ended[list[i].id] {
			list[i].locks = &lockSet{}
		} else if list[i].locks, err = decodeLocks(b); err != nil {
			return nil, err
		}
	}
	return list, nil
}

func (d *DB) allPrepared(view fdb.Snapshot) (list []preparedEvent, err error) {
	prefix := d.ks.key("j", "l")
	it := view.GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).Iterator()
	var b []byte
	last := int64(0)
	end := func() (err error) {
		if last != 0 {
			e := preparedEvent{kind: preparedBegun, id: last}
			if e.locks, err = decodeLocks(b); err == nil {
				list = append(list, e)
			}
		}
		return err
	}
	// Large ones store their locks before they are prepared.
	known := map[int64]bool{}
	records := view.GetRange(prefixRange(d.ks.key("j", "p")), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll})
	kvs, err := records.GetSliceWithError()
	if err != nil {
		return nil, err
	}
	for _, kv := range kvs {
		if id, _, ok := tupleInt(kv.Key[len(d.ks.key("j", "p")):]); ok {
			known[id] = true
		}
	}
	for it.Advance() {
		kv, err := it.Get()
		if err != nil {
			return nil, err
		}
		id, _, ok := tupleInt(kv.Key[len(prefix):])
		if !ok || !known[id] {
			continue
		}
		if id != last {
			if err := end(); err != nil {
				return nil, err
			}
			last, b = id, nil
		}
		b = append(b, kv.Value...)
	}
	return list, end()
}

// awaitPrepared waits until a prepared transaction has ended, and returns ErrStale then.
func (t *Txn) awaitPrepared(id int64, wait bool) error {
	if !wait {
		return ErrLockNoWait
	}
	d, m := t.db, &t.db.prepared
	m.mu.Lock()
	e := m.all[id]
	if e == nil {
		m.mu.Unlock()
		return ErrStale
	}
	m.waiting++
	if !m.following {
		m.following = true
		go d.followPrepared()
	}
	m.mu.Unlock()
	defer func() {
		m.mu.Lock()
		m.waiting--
		m.mu.Unlock()
	}()
	done := t.waits()
	defer done(true)
	limit := t.LockWait
	if limit == 0 {
		limit = lockWaitTimeout
	}
	timer := time.NewTimer(limit)
	defer timer.Stop()
	select {
	case <-e.gone:
		return ErrStale
	case <-timer.C:
		return ErrLockTimeout
	case <-t.Stop:
		return ErrInterrupted
	}
}

// followPrepared looks for the end of prepared transactions as long as somebody waits:
// often while they end quickly, and less if nothing happens.
func (d *DB) followPrepared() {
	const least, most = time.Millisecond, 50 * time.Millisecond
	m := &d.prepared
	pause := least
	for {
		time.Sleep(pause)
		m.mu.Lock()
		if m.waiting == 0 {
			m.following = false
			m.mu.Unlock()
			return
		}
		before := len(m.all)
		m.mu.Unlock()
		_ = d.lookPrepared()
		m.mu.Lock()
		if pause = min(pause*3/2, most); len(m.all) != before {
			pause = least
		}
		m.mu.Unlock()
	}
}

// lookPrepared reads what has happened up to now.
func (d *DB) lookPrepared() error {
	tr, err := d.handles[0].CreateTransaction()
	if err != nil {
		return err
	}
	defer tr.Cancel()
	v, err := tr.GetReadVersion().Get()
	if err != nil {
		return err
	}
	return d.reach(v)
}

// ofPrepared tells whether prepared transactions lock a key without the prefix of the keyspace.
func ofPrepared(suffix []byte) bool {
	p, ok := partOf(suffix)
	return ok && (p.kind == 'r' || p.kind == 'i')
}

// shadow is a key that is never stored. A prepared transaction conflicts there with others
// that write what it has locked, and with nobody else.
func (k keyspace) shadow(suffix string) fdb.Key {
	return appendKey(k.key("j", "c"), fdb.Bytes(suffix)...)
}

// apart makes sure that no prepared transaction has locked one of the keys that t has
// written, or read FOR UPDATE, and that none does so before tr commits. Else it waits, and
// returns the error of a transaction that has to start over.
func (t *Txn) apart(tr fdb.Transaction, keys func(func(fdb.Key))) error {
	v, err := t.readVersion()
	if err != nil {
		return err
	}
	temporary := map[int64]bool{}
	for _, tab := range t.used {
		if tab.Temporary {
			temporary[tab.ID] = true
		}
	}
	base := len(t.db.ks.key())
	var list []string
	add := func(k fdb.Key) {
		if p, ok := ofRows(k[base:]); ok && p.kind != 'b' && !temporary[p.table] {
			list = append(list, fdb.Text(k[base:]))
		}
	}
	keys(add)
	for _, k := range t.guarded {
		add(k)
	}
	if len(list) == 0 {
		return nil
	}
	for _, k := range list {
		if err := tr.AddReadConflictKey(t.db.ks.shadow(k)); err != nil {
			return err
		}
	}
	return t.unlocked(v, list, true)
}

// unlocked is the part of apart that looks for locks.
func (t *Txn) unlocked(v int64, list []string, wait bool) error {
	if err := t.db.reach(v); err != nil {
		return err
	}
	m := &t.db.prepared
	id, found := int64(0), false
	m.mu.Lock()
	if len(m.all) > 0 {
		for _, k := range list {
			if id, found = m.holder(k); found {
				break
			}
		}
	}
	m.mu.Unlock()
	if !found {
		return nil
	}
	if !wait {
		return fdb.Error{Code: ErrNotCommitted}
	}
	if err := t.awaitPrepared(id, true); err != nil && err != ErrStale {
		return err
	}
	return fdb.Error{Code: ErrNotCommitted}
}

// meets tells whether there can be prepared transactions.
func (t *Txn) meets() bool {
	c := t.catalog
	if c == nil {
		c = t.db.catalog.Load()
	}
	return c != nil && c.prepares && t.finishing == 0
}

// Expects lets the server find out about prepared transactions while a statement runs that
// is going to need it.
func (t *Txn) Expects() {
	if !t.meets() {
		return
	}
	version := t.tr.GetReadVersion()
	go func() {
		if v, err := version.Get(); err == nil {
			_ = t.db.reach(v)
		}
	}()
}

// AwaitPrepared is called when a statement has done its work, before that counts. If it has
// met a row that a prepared transaction has locked, it waits for the end of that one and
// returns ErrStale, as the statement has to run again. m is where the statement began, and b
// what it is going to write. With all it also matters if the statement has only read what
// the other one changes. Without wait it returns ErrLockNoWait instead.
func (t *Txn) AwaitPrepared(m Mark, b *Batch, all, wait bool) error {
	if !t.meets() {
		return nil
	}
	if c, err := t.Catalog(); err != nil || !c.prepares {
		return err
	}
	v, err := t.readVersion()
	if err != nil {
		return err
	}
	if err := t.db.reach(v); err != nil {
		return err
	}
	x := &t.db.prepared
	base := len(t.db.ks.key())
	id, found := int64(0), false
	look := func(k fdb.Key) bool {
		if !found && ofPrepared(k[base:]) {
			id, found = x.holder(fdb.Text(k[base:]))
		}
		return found
	}
	x.mu.Lock()
	if len(x.all) > 0 {
		if b != nil {
			for k := range b.overlay {
				if look(fdb.Bytes(k)) {
					break
				}
			}
		}
		for _, w := range t.log[min(m.log, len(t.log)):] {
			if look(w.key) {
				break
			}
		}
		for _, k := range t.guards {
			if look(k) {
				break
			}
		}
		if all && !found {
			for _, s := range t.spans {
				if s.begin == nil {
					continue
				}
				r := s.keys()
				if id, found = x.changing(fdb.Text(r.Begin.FDBKey()[base:]), fdb.Text(r.End.FDBKey()[base:])); found {
					break
				}
			}
		}
	}
	x.mu.Unlock()
	if !found {
		return nil
	}
	return t.awaitPrepared(id, wait)
}

// lockedByPrepared is for statements that do not wait for the lock of a row.
func (t *Txn) lockedByPrepared(key fdb.Key) (bool, error) {
	v, err := t.readVersion()
	if err != nil {
		return false, err
	}
	if err := t.db.reach(v); err != nil {
		return false, err
	}
	m := &t.db.prepared
	m.mu.Lock()
	defer m.mu.Unlock()
	_, found := m.holder(fdb.Text(key[len(t.db.ks.key()):]))
	return found, nil
}
