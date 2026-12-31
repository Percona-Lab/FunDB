package store

import (
	"bytes"
	"cmp"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"math"
	"math/rand/v2"
	"runtime"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// FoundationDB accepts transactions of up to 10 MB. As an option of the instance, larger
// ones commit in steps:
//
//	(ks, "u", "p")               the ones under way (JSON), part of the catalog
//	(ks, "u", "d", id, key)      what the transaction writes to a key, see fdb.Over
//	(ks, "u", "b", id)           there as long as id may go on
//	(ks, "u", "s", id)           a sign of life, see Caretaker
//	(ks, "u", "f", table)        version of the last one that changed the table
//	(ks, "u", "w")               written again and again to see how busy the cluster is
//
//  1. All changes are stored aside, where nobody looks.
//  2. The history, see long.go, tells whether others have changed what the transaction
//     relies on. That is repeated for what has happened in the meantime until it goes fast.
//  3. A mark in the catalog has those wait who are about to commit to the same tables,
//     while the history is checked for the last time.
//  4. One small transaction changes the mark so that everybody sees what is stored aside
//     instead of the old values: the commit.
//  5. In the background the changes move to where they belong.
//
// If the server ends before 4, nothing has happened, and otherwise the Caretaker of any
// server goes on with 5.

// largest is the limit of FoundationDB for one transaction.
const largest = 10_000_000

// pending is a large transaction in the catalog.
type pending struct {
	ID int64 `json:"id"`
	// Open tells that it is committed.
	Open   bool           `json:"open,omitempty"`
	Bytes  int64          `json:"bytes"`
	Speed  float64        `json:"speed"` // bytes per second when they were stored
	Tables []pendingTable `json:"tables"`

	over *fdb.Over
}

type pendingTable struct {
	ID      int64  `json:"id"`
	Schema  string `json:"schema"`
	Name    string `json:"name"`
	Written bool   `json:"written,omitempty"`
}

// TooLarge is the error for a transaction that is larger than it may be.
type TooLarge struct {
	Bytes int64
	Limit int64  // 0 if it is that of FoundationDB
	Why   string // why it must not be larger, if there is a reason
	// Memory tells that both are about the memory that the changes need.
	Memory bool
}

func (e *TooLarge) Error() string { return "transaction is too large" }
func (e *TooLarge) Unwrap() error { return fdb.Error{Code: ErrTransactionTooLarge} }

func (k keyspace) pending() fdb.Key           { return k.key("u", "p") }
func (k keyspace) staged(id int64) []byte     { return k.key("u", "d", id) }
func (k keyspace) stagedMay(id int64) fdb.Key { return k.key("u", "b", id) }
func (k keyspace) stagedSign(id int64) fdb.Key {
	return k.key("u", "s", id)
}
func (k keyspace) flipped(table int64) fdb.Key { return k.key("u", "f", table) }

// ofLarge tells whether a key without the prefix of its keyspace is one of the above.
func ofLarge(suffix []byte) bool { return bytes.HasPrefix(suffix, []byte{0x02, 'u', 0}) }

func (d *DB) decodePending(b []byte) (list []*pending, over []*fdb.Over, err error) {
	if b == nil {
		return nil, nil, nil
	}
	if err := json.Unmarshal(b, &list); err != nil {
		return nil, nil, fmt.Errorf("list of large transactions: %w", err)
	}
	for _, p := range list {
		if p.Open {
			p.over = d.overOf(p)
			over = append(over, p.over)
		}
	}
	return list, over, nil
}

func (d *DB) overOf(p *pending) *fdb.Over {
	var tables []int64
	for _, t := range p.Tables {
		if t.Written {
			tables = append(tables, t.ID)
		}
	}
	slices.Sort(tables)
	return &fdb.Over{Base: d.ks.key(), Prefix: d.ks.staged(p.ID), Covers: func(suffix []byte) bool {
		q, ok := ofRows(suffix)
		if len(tables) < 8 {
			return ok && slices.Contains(tables, q.table)
		}
		_, covered := slices.BinarySearch(tables, q.table)
		return ok && covered
	}}
}

// ofRows returns what a key belongs to if it is one of a row or of an index.
func ofRows(suffix []byte) (part, bool) {
	p, ok := partOf(suffix)
	return p, ok && (p.kind == 'r' || p.kind == 'b' || p.kind == 'i')
}

// pendingOn returns the large transaction that a table has.
func (c *Catalog) pendingOn(table int64) *pending {
	for _, p := range c.pending {
		if slices.ContainsFunc(p.Tables, func(t pendingTable) bool { return t.ID == table }) {
			return p
		}
	}
	return nil
}

func (c *Catalog) pendingID(id int64) int {
	return slices.IndexFunc(c.pending, func(p *pending) bool { return p.ID == id })
}

// Assume has t read as the catalog tells, which it takes for the present one until
// Catalog says something else.
func (t *Txn) Assume(c *Catalog) {
	if t.catalog == nil && c != nil && (len(c.over) > 0 || len(t.tr.Over()) > 0) {
		t.tr.SetOver(c.over)
	}
}

// setOver has t see the large transactions in the catalog.
func (t *Txn) setOver(c *Catalog) {
	if len(c.over) == 0 && len(t.tr.Over()) == 0 {
		return
	}
	t.tr.SetOver(c.over)
	for _, w := range t.log { // after Refresh
		t.tr.Wipe(w.key)
	}
}

// awaitLarge waits until a large transaction has committed or failed, and returns the
// error for one that has used the state before.
func (t *Txn) awaitLarge(id int64) error {
	for begin := time.Now(); time.Since(begin) < rewriteTimeout; {
		select {
		case <-t.Stop:
			return ErrInterrupted
		case <-time.After(rewriteWait):
		}
		gone := false
		if err := t.db.update(func(x *Txn) error {
			b, err := x.tr.Snapshot().Get(t.db.ks.pending()).Get()
			if err != nil {
				return err
			}
			list, _, err := t.db.decodePending(b)
			gone = !slices.ContainsFunc(list, func(p *pending) bool { return p.ID == id && !p.Open })
			return err
		}); err != nil {
			return err
		}
		if gone {
			break
		}
	}
	return fdb.Error{Code: ErrNotCommitted}
}

// largeBusy is errTableBusy because of a large transaction.
type largeBusy struct{ *pending }

func (largeBusy) Error() string        { return errTableBusy.Error() }
func (largeBusy) Is(target error) bool { return target == errTableBusy }

// helpLarge moves the changes of a large transaction as fast as possible if err says that
// somebody waits for it, and returns whether it did.
func (d *DB) helpLarge(err error) bool {
	var b largeBusy
	if !errors.As(err, &b) || !b.Open {
		return false
	}
	return (&DB{engine: d.engine, stopped: d.stopped}).moveLarge(b.ID, &governor{rate: fastest}) == nil
}

// disturbs returns largeBusy if a DDL statement has changed a table that has a large
// transaction.
func (t *Txn) disturbs(c *Catalog) error {
	if len(c.pending) == 0 {
		return nil
	}
	for _, p := range c.pending {
		for _, tab := range p.Tables {
			key := t.db.ks.table(tab.Schema, tab.Name)
			if slices.ContainsFunc(t.touched, func(k fdb.Key) bool { return bytes.Equal(k, key) }) {
				return largeBusy{p}
			}
		}
	}
	return nil
}

func (t *Txn) putPending(list []*pending) error {
	if len(list) == 0 {
		t.clear(t.db.ks.pending())
		return nil
	}
	b, err := json.Marshal(list)
	if err == nil {
		t.set(t.db.ks.pending(), b)
	}
	return err
}

// limitLarge returns how large transactions may be, 0 if the limit is that of FoundationDB.
func (t *Txn) limitLarge() int64 {
	c := t.catalog
	if c == nil {
		c = t.db.catalog.Load()
	}
	if t.finishing != 0 && !t.db.IsBranch() {
		return math.MaxInt64 // it has nothing to look up in the history
	}
	if c == nil || !t.long || !c.long.On || !c.long.Large || t.db.IsBranch() {
		return 0
	}
	return cmp.Or(c.long.MaxLarge, math.MaxInt64)
}

// heavy tells whether t is certain to be too large for FoundationDB, or nearly so, if
// there is another way.
func (t *Txn) heavy() bool {
	if t.tr.Detached() {
		return true
	}
	return t.weight > largest*2/3 && t.limitLarge() > 0
}

// Full fails if the transaction is larger than it may be with what the batch has. If
// that is up to FoundationDB, it is not known before the commit.
func (b *Batch) Full() error {
	size := int64(b.tx.written + b.size)
	if b.tx.weight+b.weight <= largest {
		return nil
	}
	most := b.tx.limitLarge()
	if most > 0 && size > most {
		return &TooLarge{Bytes: size, Limit: most}
	}
	if most > 0 && b.tx.Lasts() {
		return b.tx.tr.Detach()
	}
	return nil
}

// Footprint estimates how much memory the changes of the transaction need with those that
// the batch has.
func (b *Batch) Footprint() int64 {
	const each = 250 // to find a key, to know what the transaction relies on, and for locks
	return int64(b.tx.written + b.size + each*(len(b.tx.log)+len(b.overlay)))
}

// Size returns how many bytes of keys and values the batch has.
func (b *Batch) Size() int { return b.size }

// StopLarge lets tests end large transactions of this server as if it had failed: if fn
// returns true, nothing happens any more. The stages are "staged", "marked", "open" and
// "moving".
func (d *DB) StopLarge(fn func(stage string) bool) { d.largeStop.Store(&fn) }

var errLargeStop = errors.New("stopped by a test")

func (d *DB) stopsAt(stage string) error {
	if f := d.largeStop.Load(); f != nil && (*f)(stage) {
		return errLargeStop
	}
	return nil
}

// Counters of a server.
var (
	LargeCommits atomic.Int64 // large transactions
	LargeBytes   atomic.Int64 // what they have written
	LargeFailed  atomic.Int64
)

// large commits one transaction.
type large struct {
	t      *Txn
	d      *DB // without limits for DDL statements
	id     int64
	writes []write // the last one for each key, in order
	direct []write // for the transaction that commits
	bytes  int64
	entry  *pending
	used   []*Table
	relies reliances
	speed  float64     // bytes per second
	log    *bodyWriter // nil if the binary log is off
	// prepares is the transaction if it is not to be committed, but prepared. The writes are
	// its record then, and where they belong.
	prepares *preparing
	placed   []*placedRows
}

// commitLarge commits a transaction in steps. If it is not possible, it returns why.
func (t *Txn) commitLarge() error {
	c, err := t.Catalog()
	if err != nil {
		return err
	}
	l := &large{t: t, d: &DB{engine: t.db.engine}, id: rand.Int64N(1<<62) + 1, relies: reliances{t: t}}
	if err := l.prepare(c); err != nil {
		return err
	}
	if err := l.run(); err != nil {
		LargeFailed.Add(1)
		if errors.Is(err, errLargeStop) {
			return err
		}
		go l.d.persist(func() error { return l.d.dropLarge(l.id) }) // or a Caretaker will
		return err
	}
	LargeCommits.Add(1)
	LargeBytes.Add(l.bytes)
	t.db.usage.commit(l.bytes)
	t.Account.commit(l.bytes)
	return nil
}

// prepare sorts what the transaction writes and relies on.
func (l *large) prepare(c *Catalog) error {
	t := l.t
	fail := func(why string) error { return &TooLarge{Bytes: int64(t.written), Why: why} }
	tables := map[int64]*Table{}
	for _, tab := range t.used {
		if !tab.Temporary {
			tables[tab.ID] = tab
			for _, part := range tab.Leaves() {
				tables[part.ID] = part
			}
			l.used = append(l.used, tab)
		}
	}
	if t.logs() {
		for _, tab := range l.used {
			if tab.LogCopy == LogCopying {
				return fail("table " + tab.Name + " is being copied to the binary log")
			}
		}
		l.log = t.newBodyWriter(c, l.id)
	}
	for _, n := range t.tallies {
		if len(n.single) > 0 {
			return fail("the rows of table " + n.table.Name + " are being counted")
		}
	}
	// The log is not needed as it was: whatever happens, the transaction is over.
	inOrder(t.log)
	base := len(t.db.ks.key())
	written := map[int64]bool{}
	size, kept := 0, t.log[:0]
	for i, w := range t.log {
		if i+1 < len(t.log) && bytes.Equal(t.log[i+1].key, w.key) {
			continue
		}
		p, ok := ofRows(w.key[base:])
		if tab := tables[p.table]; !ok || tab == nil {
			l.direct = append(l.direct, w)
			size += len(w.key) + len(w.val)
			continue
		}
		written[p.table] = true
		kept = append(kept, w)
		l.bytes += int64(len(w.key) + len(w.val))
	}
	l.writes, t.log = kept, nil
	if size > largest/2 {
		return fail("temporary tables are limited to that in one transaction")
	}
	for id := range written {
		for _, ix := range tables[id].FullText {
			if ix.Vector != nil {
				l.takeVectors(tables[id], ix)
			}
		}
	}
	l.entry = &pending{ID: l.id, Bytes: l.bytes}
	guarded := t.guardedIDs()
	for _, tab := range l.used {
		at := len(l.entry.Tables)
		l.entry.Tables = append(l.entry.Tables, pendingTable{tab.ID, tab.Schema, tab.Name, written[tab.ID]})
		if tab.divided == nil {
			continue
		}
		for _, part := range tab.Leaves() {
			if written[part.ID] {
				l.entry.Tables[at].Written = true
			} else if !guarded[part.ID] {
				continue
			}
			l.entry.Tables = append(l.entry.Tables, pendingTable{part.ID, tab.Schema, tab.Name, written[part.ID]})
		}
	}
	if t.finishing != 0 { // nobody could change anything
		return nil
	}
	return l.relies.divide(t.reads, l.writes)
}

// guardedIDs returns the ids of the tables or parts of tables with guarded rows.
func (t *Txn) guardedIDs() map[int64]bool {
	guarded, base := map[int64]bool{}, len(t.db.ks.key())
	for _, k := range t.guarded {
		if p, ok := ofRows(k[base:]); ok {
			guarded[p.table] = true
		}
	}
	return guarded
}

// apart has the transaction wait for prepared ones that have locked what it writes. With
// marked it does not wait, as nobody can prepare anything any more for its tables.
func (l *large) apart(marked bool) error {
	if !l.t.meets() {
		return nil
	}
	tr, err := l.t.handle.CreateTransaction()
	if err != nil {
		return err
	}
	defer tr.Cancel()
	v, err := tr.GetReadVersion().Get()
	if err != nil {
		return err
	}
	base := len(l.d.ks.key())
	var list []string
	if l.prepares != nil {
		for _, k := range l.prepares.keys {
			list = append(list, fdb.Text(k[base:]))
		}
	} else {
		for _, w := range l.writes {
			list = append(list, fdb.Text(w.key[base:]))
		}
	}
	for _, k := range l.t.guarded {
		list = append(list, fdb.Text(k[base:]))
	}
	return l.t.unlocked(v, list, !marked)
}

// validate checks what the transaction relies on, unless it was prepared before.
func (l *large) validate(v int64) (int64, error) {
	if l.t.finishing != 0 {
		return v, nil
	}
	return l.relies.validate(v)
}

// inOrder sorts writes by key and otherwise keeps the order. It needs little memory.
func inOrder(list []write) {
	order := make([]int32, len(list))
	for i := range order {
		order[i] = int32(i)
	}
	slices.SortFunc(order, func(a, b int32) int {
		if x := bytes.Compare(list[a].key, list[b].key); x != 0 {
			return x
		}
		return int(a - b)
	})
	for i := range list { // along each circle of the permutation
		if order[i] < 0 {
			continue
		}
		first, at := list[i], i
		for {
			from := int(order[at])
			order[at] = -1
			if from == i {
				list[at] = first
				break
			}
			list[at], at = list[from], from
		}
	}
}

func (t *Txn) stopped() error {
	select {
	case <-t.Stop:
		return ErrInterrupted
	default:
		return nil
	}
}

func (l *large) run() error {
	t := l.t
	v, err := t.readVersion()
	if err != nil {
		return err
	}
	begin, times := time.Now(), []any{"keys", len(l.writes), "bytes", l.bytes}
	phase := func(name string) {
		times = append(times, name, time.Since(begin).Round(time.Millisecond))
		begin = time.Now()
	}
	defer func() { slog.Info("large transaction", append(times, "error", err)...) }()
	stop := l.d.keepSign(l.id)
	defer func() {
		if err != nil {
			stop()
		}
	}()
	if err = l.apart(false); err != nil {
		return err
	}
	if err = l.place(); err != nil {
		return err
	}
	if err = l.stage(); err != nil {
		return err
	}
	l.t.changes = nil
	phase("stored")
	if err = l.d.stopsAt("staged"); err != nil {
		return err
	}
	// Each check has less to look at, as long as that is faster than others write.
	for last := time.Duration(0); ; {
		begin := time.Now()
		if v, err = l.validate(v); err != nil {
			return err
		}
		if err = l.replace(); err != nil {
			return err
		}
		took := time.Since(begin)
		if took < ddlWait || last > 0 && took > last*2/3 {
			break
		}
		last = took
	}
	phase("checked")
	if err = l.mark(); err != nil {
		return err
	}
	phase("marked")
	if err = l.d.stopsAt("marked"); err != nil {
		return err
	}
	if err = l.apart(true); err != nil {
		return err
	}
	if err = l.replace(); err != nil {
		return err
	}
	if _, err = l.validate(v); err != nil {
		return err
	}
	if err = l.open(); err != nil {
		return err
	}
	phase("open")
	for _, p := range l.placed {
		n := map[int64]int{}
		for _, id := range p.homes {
			n[id]++
		}
		p.x.note(n)
	}
	l.writes, l.placed, l.relies = nil, nil, reliances{}
	if l.prepares != nil {
		stop()
		return nil
	}
	go func() {
		defer stop()
		if l.d.stopsAt("open") != nil {
			return
		}
		begin := time.Now()
		defer func() { slog.Info("moved a large transaction", "bytes", l.bytes, "time", time.Since(begin)) }()
		if err := l.d.moveLarge(l.id, l.d.gently(l.speed)); err != nil && !errors.Is(err, errLargeStop) {
			slog.Warn("cannot move the changes of a large transaction; a server will try again", "error", err)
		}
	}()
	return nil
}

// keepSign gives signs of life until the function is called that it returns.
func (d *DB) keepSign(id int64) (stop func()) {
	ended := make(chan struct{})
	go func() {
		tick := time.NewTicker(time.Second)
		defer tick.Stop()
		for {
			select {
			case <-ended:
				return
			case <-tick.C:
			}
			_ = d.update(func(t *Txn) error {
				b, err := t.tr.Get(d.ks.stagedMay(id)).Get()
				if err == nil && b != nil {
					t.set(d.ks.stagedSign(id), newMark())
				}
				return err
			})
		}
	}()
	return sync.OnceFunc(func() { close(ended) })
}

// stage stores the changes aside.
func (l *large) stage() error {
	d := l.d
	if err := d.persist(func() error {
		return d.update(func(t *Txn) error {
			t.set(d.ks.stagedMay(l.id), []byte{1})
			t.set(d.ks.stagedSign(l.id), newMark())
			return nil
		})
	}); err != nil {
		return err
	}
	const least, usual = 64 << 10, 250 * time.Millisecond
	var (
		mu    sync.Mutex
		next  int
		size  = 4 * least // of a transaction
		fault error
		wg    sync.WaitGroup
	)
	// First what the transaction writes, then its events for the binary log.
	take := func() (list []write, log []fdb.KeyValue) {
		mu.Lock()
		defer mu.Unlock()
		if fault == nil {
			fault = l.t.stopped()
		}
		if fault != nil {
			return nil, nil
		}
		if next == len(l.writes) && l.log != nil {
			log, fault = l.log.next(size)
			return nil, log
		}
		from, n := next, 0
		for next < len(l.writes) && n < size {
			n += len(l.writes[next].key) + len(l.writes[next].val) + 100
			next++
		}
		return l.writes[from:next], nil
	}
	begin := time.Now()
	for range min(8, runtime.GOMAXPROCS(0)) {
		wg.Go(func() {
			for list, log := take(); len(list)+len(log) > 0; list, log = take() {
				begin := time.Now()
				err := l.put(list, log)
				took := time.Since(begin)
				mu.Lock()
				if err != nil && fault == nil {
					fault = err
				}
				// Larger ones cost less, but a cluster that is busy gets small ones.
				if took < usual/2 {
					size = min(size*5/4, largest/5)
				} else if took > usual {
					size = max(size/2, least)
				}
				mu.Unlock()
			}
		})
	}
	wg.Wait()
	stored := l.bytes
	if l.log != nil {
		stored += l.log.bytes
	}
	l.speed = float64(stored) / time.Since(begin).Seconds()
	l.entry.Speed = l.speed
	return fault
}

func (l *large) put(list []write, log []fdb.KeyValue) error {
	tr, err := l.t.handle.CreateTransaction()
	if err != nil {
		return err
	}
	defer tr.Cancel()
	ks := l.d.ks
	base, prefix := len(ks.key()), ks.staged(l.id)
	for try := 1; ; try++ {
		may := tr.Get(ks.stagedMay(l.id))
		for _, w := range list {
			if l.prepares != nil {
				tr.SetQuietly(w.key, w.val)
				continue
			}
			tr.SetQuietly(appendKey(prefix, w.key[base:]...), fdb.OldValue(w.val))
		}
		for _, kv := range log {
			tr.SetQuietly(kv.Key, kv.Value)
		}
		b, err := may.Get()
		if err == nil && b == nil {
			return fdb.Error{Code: ErrNotCommitted} // a Caretaker took the server for dead
		}
		if err == nil {
			err = tr.Commit().Get()
		}
		var fe fdb.Error
		if err == nil || !errors.As(err, &fe) || try == maxRetries {
			return err
		}
		if e := tr.OnError(fe).Get(); e != nil {
			return err
		}
	}
}

// step is a transaction that changes the catalog. It waits as long as others are at work
// on the tables.
func (l *large) step(fn func(*Txn, *Catalog) error) error {
	for unknown := 0; ; {
		err := l.d.ddlNow(func(t *Txn, c *Catalog) error {
			t.steps = true
			return fn(t, c)
		})
		var fe fdb.Error
		if errors.As(err, &fe) && fe.Code == ErrCommitUnknownResult && unknown < maxPersist {
			unknown++ // fn finds out
			continue
		}
		if !errors.Is(err, errTableBusy) {
			return err
		}
		if l.d.helpLarge(err) {
			continue
		}
		if err := l.t.stopped(); err != nil {
			return err
		}
		time.Sleep(ddlWait)
	}
}

// may fails if somebody else has removed what the transaction has stored.
func (l *large) may(t *Txn) error {
	b, err := t.tr.Get(l.d.ks.stagedMay(l.id)).Get()
	if err == nil && b == nil {
		err = fdb.Error{Code: ErrNotCommitted}
	}
	return err
}

// mark has those wait who are about to commit something to the tables.
func (l *large) mark() error {
	return l.step(func(t *Txn, c *Catalog) error {
		if c.pendingID(l.id) >= 0 {
			return nil // it was done
		}
		if err := l.may(t); err != nil {
			return err
		}
		if !l.logsStill(c) {
			return fdb.Error{Code: ErrNotCommitted}
		}
		for _, tab := range l.used {
			now := c.Table(tab.Schema, tab.Name)
			if now == nil || !bytes.Equal(now.encoded, tab.encoded) {
				return fdb.Error{Code: ErrNotCommitted}
			}
			if now.Rewrite != nil {
				return errTableBusy
			}
			if p := c.pendingOn(now.ID); p != nil {
				return largeBusy{p}
			}
			// Those who do not know of the mark cannot commit any more.
			t.set(l.d.ks.table(tab.Schema, tab.Name), now.encoded)
		}
		return t.putPending(append(slices.Clone(c.pending), l.entry))
	})
}

// logsStill tells whether the binary log is as it was when the transaction wrote to it.
func (l *large) logsStill(c *Catalog) bool {
	if l.prepares != nil {
		return c.Binlog.On == l.prepares.c.Binlog.On
	}
	if on := c.Binlog.On && !l.t.Unlogged; !on || l.log == nil {
		return !on && l.log == nil
	}
	return c.Binlog.Epoch == l.log.c.Binlog.Epoch
}

// open commits the transaction.
func (l *large) open() error {
	return l.step(func(t *Txn, c *Catalog) error {
		at := c.pendingID(l.id)
		if at < 0 {
			if l.prepares != nil {
				if b, err := t.tr.Get(l.d.ks.prepared(l.id)).Get(); err != nil || b != nil {
					return err // it was done
				}
			}
			return fdb.Error{Code: ErrNotCommitted}
		}
		if c.pending[at].Open {
			return nil // it was done
		}
		if err := l.may(t); err != nil {
			return err
		}
		if l.prepares != nil {
			if err := l.prepares.write(t, false); err != nil {
				return err
			}
			t.clear(l.d.ks.stagedMay(l.id))
			t.clear(l.d.ks.stagedSign(l.id))
			return t.putPending(slices.Delete(slices.Clone(c.pending), at, at+1))
		}
		if !l.logsStill(c) {
			return fdb.Error{Code: ErrNotCommitted}
		}
		if l.t.closing != nil {
			if err := l.t.closing(t); err != nil {
				return err
			}
		}
		if l.log != nil {
			t.statements, t.ready = l.t.statements, slices.Clone(l.log.items)
		}
		list := slices.Clone(c.pending)
		open := *l.entry
		open.Open = true
		list[at] = &open
		ks := l.d.ks
		guarded := l.t.guardedIDs()
		for _, tab := range open.Tables {
			if !tab.Written && !guarded[tab.ID] {
				continue
			}
			for _, prefix := range [][]byte{ks.rows(tab.ID), ks.big(tab.ID), ks.indexes(tab.ID)} {
				if err := t.tr.AddWriteConflictRange(prefixRange(prefix)); err != nil {
					return err
				}
			}
			t.dirty = true
			t.tr.SetVersionstampedValue(ks.flipped(tab.ID), make([]byte, 14))
		}
		for _, n := range l.t.tallies {
			if n.rows != 0 {
				if err := t.addCount(n.table.ID, rand.IntN(countSlots), n.rows); err != nil {
					return err
				}
			}
		}
		for _, w := range l.direct {
			if w.val == nil {
				t.clear(w.key)
			} else {
				t.set(w.key, w.val)
			}
		}
		return t.putPending(list)
	})
}

// dropLarge removes a large transaction that has not committed.
func (d *DB) dropLarge(id int64) error {
	return d.ddlNow(func(t *Txn, c *Catalog) error {
		t.steps = true
		if at := c.pendingID(id); at >= 0 {
			if c.pending[at].Open {
				return nil
			}
			if err := t.putPending(slices.Delete(slices.Clone(c.pending), at, at+1)); err != nil {
				return err
			}
		}
		t.forgetLarge(id)
		if b, err := t.tr.Get(d.ks.prepared(id)).Get(); err != nil {
			return err
		} else if b == nil {
			t.clearRange(prefixRange(d.ks.key("t", "d", id)))
			t.clearRange(prefixRange(d.ks.key("t", "l", id)))
		}
		// If the log has begun anew since, this one's may be under the number before.
		for e := range int64(2) {
			t.clearRange(prefixRange(d.ks.epoch(c.Binlog.Epoch-e, "b", id)))
		}
		return nil
	})
}

func (t *Txn) forgetLarge(id int64) {
	ks := t.db.ks
	t.clear(ks.stagedMay(id))
	t.clear(ks.stagedSign(id))
	t.clearRange(prefixRange(ks.staged(id)))
}

// gently returns what limits the speed so that others hardly notice. speed is about how
// fast the cluster can write, 0 if that is not known. A small part of that is always used,
// so that there is an end.
func (d *DB) gently(speed float64) *governor {
	g := &governor{db: d, wrote: d.ks.key("u", "w"), start: speed / 16, least: speed / 16}
	g.allow(DefaultSlowdown)
	return g
}

// moveLarge moves the changes of a large transaction to where they belong. Several servers
// may do it at the same time, and in the meantime everybody may read and write.
func (d *DB) moveLarge(id int64, g *governor) error {
	ks := d.ks
	all := prefixRange(ks.staged(id))
	gone := false
	var points []fdb.Key
	var version []byte
	if err := d.persist(func() error {
		return d.update(func(t *Txn) error {
			c, err := t.Catalog()
			if err != nil {
				return err
			}
			at := c.pendingID(id)
			if gone = at < 0 || !c.pending[at].Open; gone {
				return nil
			}
			view := t.tr.Snapshot()
			for _, tab := range c.pending[at].Tables {
				if tab.Written {
					if version, err = view.Get(ks.flipped(tab.ID)).Get(); err != nil {
						return err
					}
				}
			}
			points, err = view.GetRangeSplitPoints(all, max(c.pending[at].Bytes/64, maxStep/16)).Get()
			if err != nil {
				return err
			}
			g.probed = nil
			for _, p := range points[:max(len(points)-1, 0)] {
				if p = p[len(ks.staged(id)):]; len(p) > 2 {
					g.probed = append(g.probed, appendKey(ks.key(), p...))
				}
			}
			return nil
		})
	}); err != nil || gone {
		return err
	}
	if len(points) < 2 {
		points = []fdb.Key{all.Begin.FDBKey(), all.End.FDBKey()}
	}
	var (
		stop   = make(chan struct{})
		ended  = make(chan struct{})
		wg     sync.WaitGroup
		next   atomic.Int64
		mu     sync.Mutex
		fault  error
		finish = sync.OnceFunc(func() { close(stop) })
	)
	go func() {
		defer close(ended)
		if g.db != nil {
			g.run(stop)
		}
	}()
	first := rand.IntN(len(points)) // others may be at work elsewhere
	for range 8 {
		wg.Go(func() {
			for i := int(next.Add(1)); i < len(points); i = int(next.Add(1)) {
				at := (first + i) % (len(points) - 1)
				if err := d.moveRange(id, version, points[at], points[at+1], g, stop); err != nil {
					mu.Lock()
					if fault == nil {
						fault = err
					}
					mu.Unlock()
					finish()
					return
				}
			}
		})
	}
	wg.Wait()
	finish()
	<-ended
	if fault == errLargeGone {
		return nil
	}
	if fault != nil {
		return fault
	}
	return d.persist(func() error { return d.closeLarge(id) })
}

var errLargeGone = errors.New("the changes have been moved")

func (d *DB) moveRange(id int64, version []byte, from, to fdb.Key, g *governor, stop <-chan struct{}) error {
	ks := d.ks
	base, prefix := ks.key(), len(ks.staged(id))
	// weight is how much a step writes for each byte it moves. It is not known before,
	// as the history gets the old values.
	weight := 4.0
	for faults := 0; ; {
		size := g.wait(stop)
		if size == 0 {
			return nil
		}
		if err := d.stopsAt("moving"); err != nil {
			return err
		}
		var next fdb.Key
		moved, tries := 0, 0
		var last *Txn
		err := d.update(func(t *Txn) error {
			if next, moved, last = nil, 0, t; tries > 0 {
				weight *= 2 // others change the same keys
			}
			tries++
			c, err := t.Catalog()
			if err != nil {
				return err
			}
			if err := t.tr.AddReadConflictKey(ks.pending()); err != nil {
				return err
			}
			if d.closed != nil {
				if err := d.closed(t); err != nil {
					return err
				}
			}
			if at := c.pendingID(id); at < 0 || !c.pending[at].Open {
				return errLargeGone
			}
			t.moving = version
			it := t.tr.Snapshot().GetRange(fdb.KeyRange{Begin: from, End: to}, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).Iterator()
			for it.Advance() {
				kv, err := it.Get()
				if err != nil {
					return err
				}
				// Whoever writes the key removes what is stored aside, and wins.
				if err := t.tr.AddReadConflictKey(kv.Key); err != nil {
					return err
				}
				key := appendKey(base, kv.Key[prefix:]...)
				if v := fdb.FromOldValue(kv.Value); v == nil {
					t.tr.ClearQuietly(key)
				} else {
					t.tr.SetQuietly(key, v)
				}
				t.tr.ClearQuietly(kv.Key)
				t.touched = append(t.touched, key)
				t.dirty = true
				t.written += len(kv.Key) + len(kv.Value)
				if moved += len(kv.Key) + len(kv.Value); float64(moved) >= float64(size)/weight {
					next = after(kv.Key)
					break
				}
			}
			return nil
		})
		if err != nil {
			var fe fdb.Error
			if !errors.As(err, &fe) || faults == maxPersist {
				return err
			}
			faults++
			if weight *= 2; fe.Code == ErrTransactionTooLarge {
				weight *= 2
				continue
			}
			select {
			case <-stop:
				return nil
			case <-time.After(time.Duration(faults) * 100 * time.Millisecond):
			}
			continue
		}
		faults = 0
		if moved > 0 {
			weight = (weight + max(float64(last.written)/float64(moved), 1)) / 2
		}
		g.did(size, last.written)
		if next == nil {
			return nil
		}
		from = next
	}
}

// closeLarge ends a large transaction whose changes have all been moved.
func (d *DB) closeLarge(id int64) error {
	return d.ddlNow(func(t *Txn, c *Catalog) error {
		t.steps = true
		at := c.pendingID(id)
		if at < 0 {
			return nil
		}
		// There are never more than at the beginning.
		left, err := t.tr.Snapshot().GetRange(prefixRange(d.ks.staged(id)), fdb.RangeOptions{Limit: 1}).GetSliceWithError()
		if err != nil {
			return err
		}
		if len(left) > 0 {
			return errors.New("not all changes of a large transaction have been moved")
		}
		// Those who still look for them write a history that others would not understand.
		for _, x := range c.pending[at].Tables {
			if tab := c.Table(x.Schema, x.Name); tab != nil && tab.ID == x.ID && x.Written {
				t.set(d.ks.table(x.Schema, x.Name), tab.encoded)
			}
		}
		t.forgetLarge(id)
		return t.putPending(slices.Delete(slices.Clone(c.pending), at, at+1))
	})
}

// LargeState tells how much there is to be moved.
type LargeState struct {
	Transactions int
	Bytes        int64 // when they began
}

// LargeState returns what the catalog says.
func (d *DB) LargeState() (s LargeState) {
	if c := d.CachedCatalog(); c != nil {
		for _, p := range c.pending {
			s.Transactions++
			s.Bytes += p.Bytes
		}
	}
	return s
}

// LargeKeys counts what large transactions have stored, for tests.
func (d *DB) LargeKeys() (n int, err error) {
	err = d.update(func(t *Txn) error {
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(d.ks.key("u")), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		n = 0
		for _, kv := range kvs {
			if !bytes.HasPrefix(kv.Key, d.ks.key("u", "f")) && !bytes.Equal(kv.Key, d.ks.key("u", "w")) {
				n++
			}
		}
		return err
	})
	return n, err
}
