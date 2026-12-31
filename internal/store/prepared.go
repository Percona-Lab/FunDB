package store

import (
	"bytes"
	"cmp"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"math/rand/v2"
	"slices"
	"strings"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A prepared transaction (XA PREPARE) has stored what it is going to do, and what nobody may
// change until then:
//
//	(ks, "t", "o")               there are, or can be, prepared transactions; in the catalog
//	(ks, "t", "u")               when a server last had one, in seconds
//	(ks, "t", "x", gtrid, bqual) the id of the transaction with this XID
//	(ks, "t", "p", id)           Prepared (JSON)
//	(ks, "t", "d", id, n)        its changes, in parts
//	(ks, "t", "l", id, n)        its locks, in parts
//	(ks, "t", "t", table, id)    a table that it has used
//	(ks, "t", "e") stamp         an event: one was prepared or has ended
//	(ks, "t", "b", id)           never there; makes sure that an attempt cannot succeed any more
//	(ks, "t", "c") key           never there; for conflicts, see shadow
//
// The commit of the first phase is one small transaction of FoundationDB that writes the
// record. It has the conflicts that the transaction itself would have had, so it succeeds
// if that one could have committed. From then on, others must not write what it relies on,
// nor touch what it is going to change. Each transaction that writes looks for that, see
// apart. So the second phase, whenever it comes, only has to write the changes: it is an
// ordinary commit of a transaction that nobody can conflict with.
//
// None of this is looked at while the mark in the catalog is not there.

// XID is the name of a transaction that somebody else coordinates.
type XID struct {
	Format int64  `json:"format"`
	Global []byte `json:"global"`
	Branch []byte `json:"branch"`
}

// Equal tells whether two XIDs are the same.
func (x XID) Equal(o XID) bool {
	return x.Format == o.Format && bytes.Equal(x.Global, o.Global) && bytes.Equal(x.Branch, o.Branch)
}

// Key is the same for XIDs that cannot exist at the same time.
func (x XID) Key() string { return fmt.Sprintf("%d:%s%s", len(x.Global), x.Global, x.Branch) }

// Errors about prepared transactions.
var (
	ErrNoXID             = errors.New("unknown XID")
	ErrXIDExists         = errors.New("the XID already exists")
	ErrPreparedTemporary = errors.New("a prepared transaction cannot have changed temporary tables")
	ErrPreparedTooMany   = errors.New("there are too many prepared transactions")
	ErrTenantPrepared    = errors.New("the tenant has prepared transactions")
)

// Prepared is the record of a prepared transaction.
type Prepared struct {
	ID      int64           `json:"id"`
	XID     XID             `json:"xid"`
	User    string          `json:"user,omitempty"`
	Created time.Time       `json:"created"`
	Tables  []preparedTable `json:"tables,omitempty"`
	Rows    int             `json:"rows"`  // changes
	Bytes   int64           `json:"bytes"` // of what it writes
	Parts   int             `json:"parts"`
	Locks   int             `json:"locks"` // parts
	// Logged tells that the changes are there for the binary log, too.
	Logged   bool           `json:"logged,omitempty"`
	Unlogged bool           `json:"unlogged,omitempty"` // sql_log_bin was off
	Origins  []preparedFrom `json:"origins,omitempty"`
}

type preparedTable struct {
	ID     int64  `json:"id"`
	Schema string `json:"schema"`
	Name   string `json:"name"`
	Rows   int64  `json:"rows,omitempty"` // that are added
	Part   bool   `json:"part,omitempty"` // of a table with partitions, which comes before it
}

type preparedFrom struct {
	Changes int     `json:"changes"`
	Origin  *Origin `json:"origin,omitempty"`
	Server  uint32  `json:"server,omitempty"`
}

// TableNames lists the tables that the transaction has used.
func (p *Prepared) TableNames() (list []string) {
	for _, t := range p.Tables {
		if !t.Part {
			list = append(list, t.Schema+"."+t.Name)
		}
	}
	return list
}

func (k keyspace) prepares() fdb.Key            { return k.key("t", "o") }
func (k keyspace) preparesUsed() fdb.Key        { return k.key("t", "u") }
func (k keyspace) xid(x XID) fdb.Key            { return k.key("t", "x", x.Global, x.Branch) }
func (k keyspace) prepared(id int64) fdb.Key    { return k.key("t", "p", id) }
func (k keyspace) preparedMay(id int64) fdb.Key { return k.key("t", "b", id) }
func (k keyspace) preparedPart(kind string, id int64, n int) fdb.Key {
	return k.key("t", kind, id, int64(n))
}
func (k keyspace) preparedOn(table, id int64) fdb.Key { return k.key("t", "t", table, id) }

const (
	// preparesIdle is after what time without prepared transactions the mark goes.
	preparesIdle = 10 * time.Minute
	preparesNote = time.Minute // how often a server tells that it has them
	// inlineLocks is how large locks can be to be part of the event, which saves a read.
	inlineLocks = 8 << 10
)

// AllowPrepared makes sure that every transaction from now on looks for prepared ones, or
// fails. It is to be called before a transaction that is going to be prepared.
func (d *DB) AllowPrepared() error {
	now := time.Now()
	if c := d.catalog.Load(); c != nil && c.prepares {
		if last := d.preparesNoted.Load(); now.Unix()-last < int64(preparesNote/time.Second) || !d.preparesNoted.CompareAndSwap(last, now.Unix()) {
			return nil
		}
		return d.update(func(t *Txn) error {
			t.set(d.ks.preparesUsed(), binary.BigEndian.AppendUint64(nil, uint64(now.Unix())))
			return nil
		})
	}
	return (&DB{engine: d.engine}).ddl(func(t *Txn, c *Catalog) error {
		if c.prepares {
			return nil
		}
		t.set(d.ks.prepares(), []byte{1})
		t.set(d.ks.preparesUsed(), binary.BigEndian.AppendUint64(nil, uint64(now.Unix())))
		// Commit reads the definitions of all tables that a transaction changes.
		return t.tr.AddWriteConflictRange(prefixRange(d.ks.tables()))
	})
}

// PrepareOptions are what Prepare has to know besides the transaction.
type PrepareOptions struct {
	User string
	// Loose is for READ COMMITTED: of ranges that were read, only those are locked on which
	// a constraint depends.
	Loose bool
	// Most is how many prepared transactions there may be, and MostMemory how much every
	// server may need to remember their locks. 0 is for any number.
	Most, MostMemory int64
	// Exact keeps neighbours from being locked along with many rows.
	Exact bool
	// Also, if not nil, writes something in the same step.
	Also func(*Txn) error
	// Origin, if not nil, is the transaction of a source that has prepared it, and Server the
	// one where that was. The binary log gets them now, and the changes with the commit.
	Origin *Origin
	Server uint32
}

// Prepare stores what the transaction has done, so that FinishPrepared can commit it at any
// time, on any server. After an error, nothing is left of it.
func (t *Txn) Prepare(x XID, o PrepareOptions) (err error) {
	d := &DB{engine: t.db.engine}
	if t.aged() {
		if err := t.Refresh(); err != nil {
			return err
		}
	}
	c, err := t.Catalog()
	for err == nil && !c.prepares {
		if err = d.AllowPrepared(); err == nil {
			if err = t.Refresh(); err == nil {
				c, err = t.Catalog()
			}
		}
	}
	if err != nil {
		return err
	}
	if n, size := d.preparedCount(); o.Most > 0 && n >= o.Most || o.MostMemory > 0 && size >= o.MostMemory {
		return ErrPreparedTooMany
	}
	p := &preparing{t: t, d: d, c: c, x: x, o: o}
	if err := p.collect(); err != nil {
		return err
	}
	version, err := p.store()
	if err != nil {
		return err
	}
	t.unlock(version)
	t.db.usage.commit(int64(t.written))
	t.Account.commit(int64(t.written))
	return nil
}

// preparing is one call of Prepare.
type preparing struct {
	t    *Txn
	d    *DB
	c    *Catalog
	x    XID
	o    PrepareOptions
	rec  Prepared
	list []write
	body [][]byte
	set  lockSet
	lock []byte
	used []*Table
	keys []fdb.Key // what it writes, for storeSteps
}

// collect finds out what there is to store.
func (p *preparing) collect() error {
	t, base := p.t, len(p.d.ks.key())
	p.rec = Prepared{ID: rand.Int64N(1<<62) + 1, XID: p.x, User: p.o.User, Created: time.Now().UTC(), Bytes: int64(t.written), Unlogged: t.Unlogged, Logged: t.logs()}
	at, parts := map[int64]int{}, map[int64]*Table{}
	for _, tab := range t.used {
		if tab.Temporary {
			continue
		}
		at[tab.ID] = len(p.rec.Tables)
		p.used = append(p.used, tab)
		p.rec.Tables = append(p.rec.Tables, preparedTable{ID: tab.ID, Schema: tab.Schema, Name: tab.Name})
		if tab.divided != nil {
			for _, part := range tab.Leaves() {
				parts[part.ID] = tab
			}
		}
	}
	// place returns where a table or a part is in the record. It has only the parts that matter.
	place := func(id int64) (int, bool) {
		i, known := at[id]
		if tab := parts[id]; !known && tab != nil {
			i, known = len(p.rec.Tables), true
			at[id] = i
			p.rec.Tables = append(p.rec.Tables, preparedTable{ID: id, Schema: tab.Schema, Name: tab.Name, Part: true})
		}
		return i, known
	}
	var single []rowChange // not counted yet
	for _, n := range t.tallies {
		if i, ok := place(n.table.ID); ok {
			p.rec.Tables[i].Rows = n.rows
			single = append(single, n.single...)
		}
	}
	inOrder(t.log)
	for i, w := range t.log {
		if i+1 < len(t.log) && bytes.Equal(t.log[i+1].key, w.key) {
			continue
		}
		if q, ok := ofRows(w.key[base:]); ok {
			if _, known := place(q.table); !known {
				return ErrPreparedTemporary
			}
			if q.kind != 'b' {
				p.set.changed = append(p.set.changed, fdb.Text(w.key[base:]))
			}
		}
		p.list = append(p.list, w)
	}
	for _, k := range t.guarded {
		if ofPrepared(k[base:]) {
			p.set.changed = append(p.set.changed, fdb.Text(k[base:]))
		}
	}
	for _, s := range t.reads {
		if s.begin == nil || !ofPrepared(s.begin[base:]) {
			continue
		}
		if q, _ := partOf(s.begin[base:]); t.temporary(q.table) {
			continue
		}
		begin := fdb.Text(s.begin[base:])
		if s.end == nil || bytes.Equal(s.end, after(s.begin)) {
			p.set.relied = append(p.set.relied, begin)
		} else if !p.o.Loose || s.firm {
			p.set.ranges = append(p.set.ranges, lockRange{begin: begin, end: fdb.Text(s.end[base:])})
		}
	}
	p.set.finish(p.o.Exact)
	p.lock = p.set.encode()
	for _, m := range append(slices.Clone(t.origins), originMark{changes: len(t.changes)}) {
		if len(t.origins) > 0 && p.o.Origin == nil {
			p.rec.Origins = append(p.rec.Origins, preparedFrom{m.changes, m.origin, m.server})
		}
	}
	return p.encode(place, single)
}

// encode makes the parts of the body: the writes, the rows for the binary log, and rows that
// have still to be counted.
func (p *preparing) encode(place func(int64) (int, bool), single []rowChange) error {
	t, base := p.t, len(p.d.ks.key())
	var b []byte
	flush := func(all bool) {
		for len(b) >= logPart || all && len(b) > 0 {
			n := min(len(b), logPart)
			p.body = append(p.body, b[:n:n])
			b = b[n:]
		}
	}
	bytesOf := func(x []byte) {
		b = binary.AppendUvarint(b, uint64(len(x)))
		b = append(b, x...)
	}
	b = binary.AppendUvarint(b, uint64(len(p.list)))
	for _, w := range p.list {
		if w.val == nil {
			b = append(b, 0)
			bytesOf(w.key[base:])
		} else {
			b = append(b, 1)
			bytesOf(w.key[base:])
			bytesOf(w.val)
		}
		flush(false)
	}
	var changes []rowChange
	if p.rec.Logged {
		changes = t.changes
	}
	p.rec.Rows = len(t.changes)
	b = binary.AppendUvarint(b, uint64(len(changes)))
	for i := range changes {
		c := &changes[i]
		if c.packed == noRows {
			return fdb.Error{Code: ErrNotCommitted}
		}
		row, old := []byte(nil), []byte(nil)
		if c.packed != nil {
			row, old = c.packed.row, c.packed.old
		} else {
			if c.row != nil {
				row = c.table.EncodeRow(c.row, t.packing())
			}
			if c.old != nil {
				old = c.table.EncodeRow(c.old, t.packing())
			}
		}
		n, known := place(c.table.ID)
		if !known {
			return ErrPreparedTemporary
		}
		b = binary.AppendUvarint(b, uint64(n))
		bytesOf(c.key[base:])
		for _, x := range [][]byte{row, old} {
			if x == nil {
				b = append(b, 0)
				continue
			}
			b = append(b, 1)
			bytesOf(x)
		}
		flush(false)
	}
	b = binary.AppendUvarint(b, uint64(len(single)))
	for _, c := range single {
		n, _ := place(c.table.ID)
		b = binary.AppendUvarint(b, uint64(n))
		bytesOf(c.key[base:])
		b = binary.AppendVarint(b, int64(c.added))
		flush(false)
	}
	flush(true)
	p.rec.Parts = len(p.body)
	p.rec.Locks = (len(p.lock) + logPart - 1) / logPart
	return nil
}

// ready waits as long as the transaction could not commit either.
func (p *preparing) ready() error {
	for _, tab := range p.used {
		if tab.Rewrite != nil && tab.Rewrite.Closing {
			return p.t.awaitRewrite(tab)
		}
		if l := p.c.pendingOn(tab.ID); l != nil && !l.Open {
			return p.t.awaitLarge(l.ID)
		}
	}
	return p.d.awaitHold(p.used, p.t.Stop)
}

// store commits the record. It returns the version from which on it is there.
func (p *preparing) store() (version int64, err error) {
	if err := p.ready(); err != nil {
		return 0, err
	}
	size := 0
	for _, b := range p.body {
		size += len(b)
	}
	// The commit can need more, because of the binary log and the history. It can do that in
	// steps, but not in a branch.
	weight, most := size+2*len(p.lock), largest*2/3
	for _, list := range [][]string{p.set.changed, p.set.relied} {
		for _, k := range list {
			weight += 4 * (len(k) + 20) // conflicts
		}
	}
	if p.t.db.IsBranch() && size+p.t.weight > largest/3 {
		return 0, &TooLarge{Bytes: int64(size), Limit: largest / 3, Why: "this is the limit for a prepared transaction in a branch"}
	}
	if weight > most || p.t.tr.Detached() {
		return p.storeSteps(size, most)
	}
	v, err := p.t.readVersion()
	if err != nil {
		return 0, err
	}
	return p.commit(v, true)
}

// commit runs the transaction that writes the record. all tells that it also has the changes,
// the locks and the conflicts.
func (p *preparing) commit(v int64, all bool) (version int64, err error) {
	t := p.t
	tr, err := t.handle.CreateTransaction()
	if err != nil {
		return 0, err
	}
	if v > 0 {
		tr.SetReadVersion(v)
	}
	w := &Txn{db: p.d, tr: tr, handle: t.handle}
	w.start()
	defer w.Close()
	if err := p.write(w, all); err != nil {
		return 0, err
	}
	if err = tr.Commit().Get(); err == nil {
		version, err = tr.GetCommittedVersion()
		return version, err
	}
	var fe fdb.Error
	if errors.As(err, &fe) && (fe.Code == ErrCommitUnknownResult || fe.Code == ErrTransactionTimedOut) {
		return p.d.isPrepared(p.rec.ID)
	}
	return 0, err
}

// isPrepared finds out whether an attempt has succeeded, and makes sure that it does not do so
// later.
func (d *DB) isPrepared(id int64) (version int64, err error) {
	there := false
	err = d.persist(func() error {
		return d.update(func(t *Txn) error {
			b, err := t.tr.Get(d.ks.prepared(id)).Get()
			if err != nil {
				return err
			}
			if there = b != nil; !there {
				t.clear(d.ks.preparedMay(id))
			}
			version, err = t.readVersion()
			return err
		})
	})
	if err == nil && !there {
		err = fdb.Error{Code: ErrNotCommitted}
	}
	return version, err
}

func (p *preparing) write(w *Txn, all bool) error {
	t, d, tr := p.t, p.d, w.tr
	taken := tr.Get(d.ks.xid(p.x))
	for _, k := range []fdb.Key{d.ks.prepares(), d.ks.preparedMay(p.rec.ID)} {
		if err := tr.AddReadConflictKey(k); err != nil {
			return err
		}
	}
	for _, tab := range p.used {
		if err := tr.AddReadConflictKey(d.ks.table(tab.Schema, tab.Name)); err != nil {
			return err
		}
		tr.Set(d.ks.preparedOn(tab.ID, p.rec.ID), nil)
	}
	if all {
		for _, s := range t.reads {
			if s.begin != nil {
				if err := tr.AddReadConflictRange(s.keys()); err != nil {
					return err
				}
			}
		}
		if err := t.apart(tr, func(add func(fdb.Key)) {
			for _, x := range p.list {
				add(x.key)
			}
		}); err != nil {
			return err
		}
		for i, b := range p.body {
			tr.Set(d.ks.preparedPart("d", p.rec.ID, i), b)
		}
	}
	if all { // else nobody else can commit anything to the tables
		for _, list := range [][]string{p.set.changed, p.set.relied} {
			for _, k := range list {
				if err := tr.AddWriteConflictKey(d.ks.shadow(k)); err != nil {
					return err
				}
			}
		}
		for _, r := range p.set.ranges {
			if err := tr.AddWriteConflictRange(fdb.KeyRange{Begin: d.ks.shadow(r.begin), End: d.ks.shadow(r.end)}); err != nil {
				return err
			}
		}
		for i := range p.rec.Locks {
			tr.Set(d.ks.preparedPart("l", p.rec.ID, i), p.lock[i*logPart:min((i+1)*logPart, len(p.lock))])
		}
	}
	event := []byte{}
	if len(p.lock) <= inlineLocks {
		event = append(binary.AppendUvarint(event, 0), p.lock...)
	} else {
		event = binary.AppendUvarint(event, uint64(p.rec.Locks))
	}
	d.notePrepared(tr, preparedBegun, p.rec.ID, event)
	b, err := json.Marshal(&p.rec)
	if err != nil {
		return err
	}
	tr.Set(d.ks.prepared(p.rec.ID), b)
	tr.Set(d.ks.xid(p.x), binary.BigEndian.AppendUint64(nil, uint64(p.rec.ID)))
	if p.o.Origin != nil {
		w.origins = []originMark{{0, p.o.Origin, p.o.Server}}
		if err := w.appendLog(); err != nil {
			return err
		}
	}
	if p.o.Also != nil {
		if err := p.o.Also(w); err != nil {
			return err
		}
	}
	if b, err := taken.Get(); err != nil {
		return err
	} else if b != nil {
		return ErrXIDExists
	}
	return nil
}

// notePrepared has tr tell all servers what it does.
func (d *DB) notePrepared(tr fdb.Transaction, kind byte, id int64, more []byte) {
	prefix := d.ks.key("t", "e")
	k := append(append(fdb.Key{}, prefix...), make([]byte, 10)...)
	k = binary.LittleEndian.AppendUint32(k, uint32(len(prefix)))
	b := binary.BigEndian.AppendUint64([]byte{kind}, uint64(id))
	tr.SetVersionstampedKey(k, append(b, more...))
}

// storeSteps does the same for a transaction that is too large for one of FoundationDB, in the
// way in which large ones commit, see large.go.
func (p *preparing) storeSteps(size, most int) (version int64, err error) {
	t := p.t
	if t.limitLarge() == 0 {
		return 0, &TooLarge{Bytes: int64(size), Limit: int64(most)}
	}
	if limit := t.limitLarge(); int64(size) > limit {
		return 0, &TooLarge{Bytes: int64(size), Limit: limit}
	}
	l := &large{t: t, d: p.d, id: p.rec.ID, relies: reliances{t: t}, used: p.used, prepares: p}
	base := len(p.d.ks.key())
	for i, b := range p.body {
		l.writes = append(l.writes, write{p.d.ks.preparedPart("d", p.rec.ID, i), b})
	}
	for i := range p.rec.Locks {
		l.writes = append(l.writes, write{p.d.ks.preparedPart("l", p.rec.ID, i), p.lock[i*logPart : min((i+1)*logPart, len(p.lock))]})
	}
	var own []write
	for _, w := range p.list {
		if _, ok := ofRows(w.key[base:]); ok {
			own = append(own, w)
			p.keys = append(p.keys, w.key)
		}
	}
	if err := l.relies.divide(t.reads, own); err != nil {
		return 0, err
	}
	l.bytes = int64(size)
	l.entry = &pending{ID: l.id, Bytes: l.bytes}
	for _, tab := range p.used {
		l.entry.Tables = append(l.entry.Tables, pendingTable{tab.ID, tab.Schema, tab.Name, false})
	}
	if err := l.run(); err != nil {
		LargeFailed.Add(1)
		if !errors.Is(err, errLargeStop) {
			go p.d.persist(func() error { return p.d.dropLarge(l.id) })
		}
		return 0, err
	}
	return p.d.isPrepared(p.rec.ID)
}

// findPrepared returns the record of an XID, nil if there is none.
func (d *DB) findPrepared(view fdb.Snapshot, x XID) (*Prepared, error) {
	b, err := view.Get(d.ks.xid(x)).Get()
	if err != nil || len(b) != 8 {
		return nil, err
	}
	if b, err = view.Get(d.ks.prepared(int64(binary.BigEndian.Uint64(b)))).Get(); err != nil || b == nil {
		return nil, err
	}
	p := &Prepared{}
	return p, json.Unmarshal(b, p)
}

// IsPrepared tells whether there is a prepared transaction with an XID, or one that differs
// from it only in the format.
func (d *DB) IsPrepared(x XID) (found bool, err error) {
	if c := d.catalog.Load(); c != nil && !c.prepares {
		return false, nil
	}
	err = d.update(func(t *Txn) error {
		p, err := d.findPrepared(t.tr.Snapshot(), x)
		found = p != nil
		return err
	})
	return found, err
}

// PreparedList returns all prepared transactions, the oldest first.
func (d *DB) PreparedList() (list []*Prepared, err error) {
	err = d.update(func(t *Txn) error {
		list = nil
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(d.ks.key("t", "p")), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			p := &Prepared{}
			if err := json.Unmarshal(kv.Value, p); err != nil {
				return err
			}
			list = append(list, p)
		}
		return nil
	})
	slices.SortFunc(list, func(a, b *Prepared) int { return cmp.Or(a.Created.Compare(b.Created), cmp.Compare(a.ID, b.ID)) })
	return list, err
}

// FinishOptions are for FinishPrepared.
type FinishOptions struct {
	// Stop ends waiting, as in Txn.
	Stop <-chan struct{}
	// Also, if not nil, writes something in the same step.
	Also func(*Txn) error
	// AnyFormat tells that the format of the XID does not matter.
	AnyFormat bool
	// Origin and Server are those of the transaction of a source that has ended it.
	Origin  *Origin
	Server  uint32
	Account *Usage
	Work    *Work
}

// FinishPrepared commits a prepared transaction or removes it.
func (d *DB) FinishPrepared(x XID, commit bool, o FinishOptions) error {
	d = &DB{engine: d.engine}
	f := &finishing{d: d, o: o, commit: commit, token: rand.Uint64()}
	if err := d.update(func(t *Txn) (err error) {
		f.rec, err = d.findPrepared(t.tr.Snapshot(), x)
		if err == nil {
			f.since, err = t.readVersion()
		}
		return err
	}); err != nil {
		return err
	}
	if f.rec == nil || !f.rec.XID.Equal(x) && !o.AnyFormat {
		return ErrNoXID
	}
	if commit {
		if err := f.load(); err != nil {
			return err
		}
	}
	for try, unknown := 1, false; ; try++ {
		err := f.try()
		if err == nil {
			_ = d.lookPrepared() // those who wait here need not look
			return nil
		}
		var fe fdb.Error
		if errors.Is(err, ErrNoXID) && unknown {
			done, e := f.done()
			if e != nil || done {
				return e
			}
			return err
		}
		if !errors.As(err, &fe) || !retryStep(fe) || try == 10*maxRetries {
			return err
		}
		unknown = unknown || fe.Code == ErrCommitUnknownResult || fe.Code == ErrTransactionTimedOut
		select {
		case <-o.Stop:
			return ErrInterrupted
		case <-time.After(time.Duration(min(try, 100)) * time.Millisecond):
		}
	}
}

// retryStep tells whether a step may succeed at another time.
func retryStep(e fdb.Error) bool {
	return e.Code != ErrTransactionTooLarge && e.Code != ErrValueTooLarge
}

// finishing is one call of FinishPrepared.
type finishing struct {
	d      *DB
	o      FinishOptions
	rec    *Prepared
	commit bool
	token  uint64
	since  int64 // a version at which it was still there

	writes  []write
	changes []preparedChange
	single  []preparedChange
}

type preparedChange struct {
	table    int // in rec.Tables
	key      fdb.Key
	row, old []byte
	added    int
}

// load reads what the transaction is going to do.
func (f *finishing) load() error {
	const step = 32 // parts at once
	var b []byte
	for from := 0; from < f.rec.Parts; from += step {
		to := min(from+step, f.rec.Parts)
		var part []byte
		if err := f.d.persist(func() error {
			return f.d.update(func(t *Txn) error {
				part = nil
				kvs, err := t.tr.Snapshot().GetRange(fdb.KeyRange{Begin: f.d.ks.preparedPart("d", f.rec.ID, from), End: f.d.ks.preparedPart("d", f.rec.ID, to)},
					fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
				if err != nil {
					return err
				}
				if len(kvs) != to-from {
					return ErrNoXID // somebody else was faster
				}
				for _, kv := range kvs {
					part = append(part, kv.Value...)
				}
				return nil
			})
		}); err != nil {
			return err
		}
		if b == nil {
			b = part
		} else {
			b = append(b, part...)
		}
	}
	return f.decode(b)
}

func (f *finishing) decode(b []byte) (err error) {
	defer func() {
		if recover() != nil {
			err = errPreparedBroken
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
	next := func() (x []byte) {
		n := number()
		x, b = b[:n:n], b[n:]
		return x
	}
	flag := func() bool {
		x := b[0]
		b = b[1:]
		return x != 0
	}
	base := f.d.ks.key()
	for n := number(); n > 0; n-- {
		w := write{}
		set := flag()
		if w.key = appendKey(base, next()...); set {
			w.val = next()
		}
		f.writes = append(f.writes, w)
	}
	for n := number(); n > 0; n-- {
		c := preparedChange{table: number(), key: appendKey(base, next()...)}
		if flag() {
			c.row = next()
		}
		if flag() {
			c.old = next()
		}
		f.changes = append(f.changes, c)
	}
	for n := number(); n > 0; n-- {
		c := preparedChange{table: number(), key: appendKey(base, next()...)}
		added, size := binary.Varint(b)
		c.added, b = int(added), b[size:]
		f.single = append(f.single, c)
	}
	return nil
}

// try is one attempt to commit. Conflicts can only be with changed definitions that do not
// matter, and with others who do the same.
func (f *finishing) try() error {
	t, err := f.d.Begin()
	if err != nil {
		return err
	}
	defer t.Close()
	t.Long()
	t.Several()
	t.LockMode, t.Stop, t.Account, t.Work, t.Unlogged = LockOptimistic, f.o.Stop, f.o.Account, f.o.Work, f.rec.Unlogged
	t.finishing, t.closing = f.rec.ID, f.close
	c, err := t.Catalog()
	if err != nil {
		return err
	}
	if t.dirty = true; f.commit {
		if err := f.replay(t, c); err != nil {
			return err
		}
	}
	if f.o.Origin != nil {
		t.origins = []originMark{{len(t.changes), f.o.Origin, f.o.Server}}
	}
	return t.Commit()
}

// replay has t do what the transaction did.
func (f *finishing) replay(t *Txn, c *Catalog) error {
	tables := make([]*Table, len(f.rec.Tables))
	parts := map[part]bool{}
	for i, x := range f.rec.Tables {
		tab := c.holder(x.ID)
		if tab == nil {
			slog.Warn("a table of a prepared transaction is gone", "schema", x.Schema, "table", x.Name)
			continue
		}
		tables[i] = tab
		t.use(tab)
		parts[part{kind: 'r', table: tab.ID}], parts[part{kind: 'b', table: tab.ID}] = true, true
		for _, id := range tab.indexIDs() {
			parts[part{kind: 'i', table: tab.ID, index: id}] = true
		}
		for _, ix := range tab.everyIndex() {
			if ix.Vector != nil && ix.built() {
				t.places(tab)
			}
		}
		if tab.divided != nil {
			continue // its parts count
		}
		if tab.Counting == Counted {
			t.tallies = append(t.tallies, tally{table: tab, rows: x.Rows})
		} else if tab.Counting == CountBuilding {
			t.tallies = append(t.tallies, tally{table: tab})
		}
	}
	if err := t.KeepReads(); err != nil {
		return err
	}
	base := len(f.d.ks.key())
	for _, w := range f.writes {
		// An index can have been given up that was being built, or the copy of a table.
		if p, ok := ofRows(w.key[base:]); ok && !parts[p] {
			continue
		} else if !ok && !f.d.stillTouched(tables, w.key) {
			continue
		}
		t.log = append(t.log, w)
		t.put(fdb.Text(w.key), w.val)
	}
	for _, s := range f.single {
		for i := range t.tallies {
			if n := &t.tallies[i]; tables[s.table] != nil && n.table == tables[s.table] {
				if n.table.Counting == Counted {
					n.rows += int64(s.added)
				} else {
					n.single = append(n.single, rowChange{table: n.table, key: s.key, added: s.added})
				}
			}
		}
	}
	if t.logs() {
		for _, x := range f.changes {
			if tab := tables[x.table]; tab != nil {
				t.changes = append(t.changes, rowChange{table: tab, key: x.key, packed: &packedRows{x.row, x.old}})
			}
		}
		if len(t.changes) == len(f.changes) && len(f.rec.Origins) > 1 {
			for _, o := range f.rec.Origins[:len(f.rec.Origins)-1] {
				t.origins = append(t.origins, originMark{o.Changes, o.Origin, o.Server})
			}
		}
	}
	return nil
}

// stillTouched tells whether a key is a mark for the copy of a table that is still being made.
func (d *DB) stillTouched(tables []*Table, k fdb.Key) bool {
	for _, tab := range tables {
		if tab != nil && tab.Rewrite != nil && bytes.HasPrefix(k, d.ks.job(tab.Rewrite.ID)) {
			return true
		}
	}
	return false
}

// close removes the record as part of the commit.
func (f *finishing) close(t *Txn) error {
	ks, id := f.d.ks, f.rec.ID
	b, err := t.tr.Get(ks.prepared(id)).Get()
	if err != nil {
		return err
	}
	if b == nil {
		return ErrNoXID
	}
	t.dirty = true
	t.tr.Clear(ks.prepared(id))
	t.tr.Clear(ks.xid(f.rec.XID))
	for _, tab := range f.rec.Tables {
		t.tr.Clear(ks.preparedOn(tab.ID, id))
	}
	t.clearRange(prefixRange(ks.key("t", "d", id)))
	t.clearRange(prefixRange(ks.key("t", "l", id)))
	how := byte('R')
	if f.commit {
		how = 'C'
	}
	f.d.notePrepared(t.tr, preparedEnded, id, binary.BigEndian.AppendUint64([]byte{how}, f.token))
	if f.o.Also != nil {
		return f.o.Also(t)
	}
	return nil
}

// done finds out whether it was this call that has ended the transaction.
func (f *finishing) done() (own bool, err error) {
	prefix := f.d.ks.key("t", "e")
	stamp := lastStamp(f.since)
	err = f.d.update(func(t *Txn) error {
		own = false
		kvs, err := t.tr.Snapshot().GetRange(fdb.KeyRange{Begin: appendKey(prefix, stamp[:]...), End: appendKey(prefix, bytes.Repeat([]byte{0xff}, 9)...)},
			fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		for _, kv := range kvs {
			if b := kv.Value; len(b) == 18 && b[0] == preparedEnded && int64(binary.BigEndian.Uint64(b[1:])) == f.rec.ID {
				own = binary.BigEndian.Uint64(b[10:]) == f.token
			}
		}
		return err
	})
	return own, err
}

// preparedBusy is errTableBusy because of a prepared transaction.
type preparedBusy struct{ table int64 }

func (preparedBusy) Error() string        { return "a prepared transaction has used the table" }
func (preparedBusy) Is(target error) bool { return target == errTableBusy }

// disturbsPrepared returns preparedBusy if a DDL statement has changed a table that a prepared
// transaction has used.
func (t *Txn) disturbsPrepared(c *Catalog) error {
	if !c.prepares || t.harmless {
		return nil
	}
	changed := map[string]bool{}
	for _, k := range t.touched {
		if bytes.HasPrefix(k, t.db.ks.tables()) {
			changed[string(k)] = true
		}
	}
	if len(changed) == 0 {
		return nil
	}
	var tables []*Table
	for _, s := range c.Schemas {
		for _, tab := range s.Tables {
			if changed[string(t.db.ks.table(tab.Schema, tab.Name))] {
				tables = append(tables, tab)
			}
		}
	}
	return t.freeOfPrepared(c, tables...)
}

// freeOfPrepared returns preparedBusy if a prepared transaction has used one of the tables.
func (t *Txn) freeOfPrepared(c *Catalog, tables ...*Table) error {
	if !c.prepares {
		return nil
	}
	reads := make([]fdb.RangeResult, len(tables))
	for i, tab := range tables {
		reads[i] = t.tr.GetRange(prefixRange(t.db.ks.key("t", "t", tab.ID)), fdb.RangeOptions{Limit: 1})
	}
	for i, r := range reads {
		if kvs, err := r.GetSliceWithError(); err != nil {
			return err
		} else if len(kvs) > 0 {
			return preparedBusy{tables[i].ID}
		}
	}
	return nil
}

// AwaitNonePrepared waits like a DDL statement until there are no prepared transactions.
func (d *DB) AwaitNonePrepared() error {
	for begin := time.Now(); ; {
		any := false
		if err := d.update(func(t *Txn) (err error) {
			any, err = t.anyPrepared(d.ks)
			return err
		}); err != nil || !any {
			return err
		}
		if d.patience != nil && time.Since(begin) >= d.patience() {
			return ErrLockTimeout
		}
		if err := d.pause(ddlWait); err != nil {
			return err
		}
	}
}

// anyPrepared tells whether there are prepared transactions, and has t fail if that changes.
func (t *Txn) anyPrepared(k keyspace) (bool, error) {
	kvs, err := t.tr.GetRange(prefixRange(k.key("t", "p")), fdb.RangeOptions{Limit: 1}).GetSliceWithError()
	return len(kvs) > 0, err
}

const (
	// A DDL statement that waits has new transactions wait for a moment, so that there is one
	// at which none is prepared. It does so once in a while, as an old one can stay for long.
	holdFor   = 500 * time.Millisecond
	holdEvery = 5 * time.Second
)

// holdTable has transactions wait that are about to be prepared and have used a table.
func (d *DB) holdTable(id int64) error {
	return d.update(func(t *Txn) error {
		t.dirty = true
		d.notePrepared(t.tr, preparedHold, id, binary.BigEndian.AppendUint64(nil, uint64(time.Now().Add(holdFor).UnixMilli())))
		return nil
	})
}

func (d *DB) awaitHold(tables []*Table, stop <-chan struct{}) error {
	m := &d.prepared
	until := time.Time{}
	m.mu.Lock()
	for _, tab := range tables {
		if at, held := m.held[tab.ID]; held && at.After(until) {
			until = at
		}
	}
	m.mu.Unlock()
	if wait := min(time.Until(until), holdFor); wait > 0 {
		select {
		case <-stop:
			return ErrInterrupted
		case <-time.After(wait):
		}
	}
	return nil
}

// preparedCount is about how many there are, and what their locks need in memory.
func (d *DB) preparedCount() (n, bytes int64) {
	d.prepared.mu.Lock()
	defer d.prepared.mu.Unlock()
	return int64(len(d.prepared.all)), d.prepared.bytes
}

// tendPrepared removes old events, and the mark in the catalog when nobody uses XA any more.
func (d *DB) tendPrepared() error {
	d = &DB{engine: d.engine}
	idle := false
	if err := d.update(func(t *Txn) error {
		idle = false
		c, err := t.Catalog()
		if err != nil || !c.prepares {
			return err
		}
		v, err := t.readVersion()
		if err != nil {
			return err
		}
		prefix := d.ks.key("t", "e")
		old := fdb.KeyRange{Begin: appendKey(prefix), End: appendKey(prefix, binary.BigEndian.AppendUint64(nil, uint64(max(v-2*preparedMemory, 0)))...)}
		view := t.tr.Snapshot()
		events := view.GetRange(old, fdb.RangeOptions{Limit: 1})
		some := view.GetRange(prefixRange(d.ks.key("t", "p")), fdb.RangeOptions{Limit: 1})
		used, err := view.Get(d.ks.preparesUsed()).Get()
		if err != nil {
			return err
		}
		if kvs, err := events.GetSliceWithError(); err != nil {
			return err
		} else if len(kvs) > 0 {
			t.clearRange(old)
		}
		kvs, err := some.GetSliceWithError()
		idle = len(kvs) == 0 && len(used) == 8 && time.Since(time.Unix(int64(binary.BigEndian.Uint64(used)), 0)) > preparesIdle
		return err
	}); err != nil || !idle {
		return err
	}
	return d.ddlNow(func(t *Txn, c *Catalog) error {
		if any, err := t.anyPrepared(d.ks); err != nil || any || !c.prepares {
			return err
		}
		t.clear(d.ks.prepares())
		return nil
	})
}

// PreparedState is about the prepared transactions of an instance.
type PreparedState struct {
	Count  int
	Bytes  int64
	Oldest time.Time // when that one was prepared
}

// PreparedState reads it, unless XA is not in use.
func (d *DB) PreparedState() (s PreparedState, err error) {
	if c := d.CachedCatalog(); c == nil || !c.prepares {
		return s, nil
	}
	list, err := d.PreparedList()
	for i, p := range list {
		if i == 0 {
			s.Oldest = p.Created
		}
		s.Count++
		s.Bytes += p.Bytes
	}
	return s, err
}

// PreparedKeys counts what prepared transactions have stored, without events, for tests.
func (d *DB) PreparedKeys() (n int, err error) {
	err = d.update(func(t *Txn) error {
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(d.ks.key("t")), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		n = 0
		for _, kv := range kvs {
			if k := string(kv.Key); !strings.HasPrefix(k, string(d.ks.key("t", "e"))) && k != string(d.ks.prepares()) && k != string(d.ks.preparesUsed()) {
				n++
			}
		}
		return err
	})
	return n, err
}

// AgePrepared makes the prepared transactions older, for tests.
func (d *DB) AgePrepared(seconds int) error {
	list, err := d.PreparedList()
	if err != nil {
		return err
	}
	return d.update(func(t *Txn) error {
		for _, p := range list {
			p.Created = p.Created.Add(-time.Duration(seconds) * time.Second)
			b, err := json.Marshal(p)
			if err != nil {
				return err
			}
			t.set(d.ks.prepared(p.ID), b)
		}
		return nil
	})
}
