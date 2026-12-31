package store

import (
	"bytes"
	"crypto/rand"
	"encoding/json"
	"errors"
	"log/slog"
	"math"
	"slices"
	"sync"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A branch becomes independent in two steps. First, some server copies everything
// that it still sees through its layers to its own keys, while it is in use. As the
// layers below never change, a key that was copied, changed or removed stays right,
// so it does not matter in which order this happens or who else does it.
//
// Then one transaction makes a normal tenant of it. Servers notice that at different
// times, and until then they still use the layers. But they look into the
// snapshot's list with every transaction, and find there that nothing below the
// branch's own keys counts any more. So all of them agree from that version on.

// promotion is how far the copying is. It is also a lease: only Owner copies, until
// somebody else finds that it has not been heard of since Until.
type promotion struct {
	Owner string    `json:"owner"`
	Until time.Time `json:"until"`
	// Next is where to go on, without the prefix of the keyspace. Everything
	// before is done.
	Next    []byte `json:"next,omitempty"`
	Percent int    `json:"percent"`
}

const (
	promotionLease = 15 * time.Second
	promotionSaves = 2 * time.Second
	adoptPieces    = 256 // for the workers, if they are of these sizes then:
	minPiece       = 1 << 20
	maxPiece       = 64 << 20
	adoptWorkers   = 16
)

// DefaultSlowdown is by how many percent others may get slower while a branch is
// copied, and AnySlowdown stands for no limit.
const (
	DefaultSlowdown = 10
	AnySlowdown     = -1
)

var errNotOwner = errors.New("another server promotes the branch")

func (k keyspace) promotion(id int64) fdb.Key { return k.key("z", "p", id) }

// unit is a range of keys to copy. tab and index are 0 if it is not about them.
type unit struct {
	tab, index int64
	fdb.KeyRange
}

// units are the ranges of what a branch has in its snapshot, in order.
func (d *DB) units(c *Catalog, below int64) (list []unit) {
	single := func(tab int64, k fdb.Key) { list = append(list, unit{tab, 0, fdb.KeyRange{Begin: k, End: after(k)}}) }
	prefix := func(tab, index int64, k []byte) { list = append(list, unit{tab, index, prefixRange(k)}) }
	for _, k := range []fdb.Key{d.ks.nextID(), d.ks.compat()} {
		single(0, k)
	}
	for _, k := range []fdb.Key{d.ks.schemas(), d.ks.tables(), d.ks.routines(), d.ks.events(), d.ks.accounts(), d.ks.dictionaries(), d.ks.systems()} {
		prefix(0, 0, k)
	}
	for _, s := range c.Schemas {
		for _, t := range s.Tables {
			ids := []int64{t.ID}
			if t.Rewrite != nil {
				ids = append(ids, t.Rewrite.ID)
			}
			for _, id := range ids {
				if id >= below {
					continue
				}
				single(id, d.ks.autoIncrement(id))
				single(id, d.ks.autoIncrement(-id))
				for _, k := range [][]byte{d.ks.big(id), d.ks.counts(id), d.ks.rows(id)} {
					prefix(id, 0, k)
				}
				for _, x := range t.everyIndex() {
					if x.ID < branchIndexes {
						prefix(id, x.ID, d.ks.index(id, x.ID))
					}
				}
			}
			if !t.Divided() {
				continue
			}
			for _, l := range t.Leaves() {
				if l.ID >= below {
					continue
				}
				for _, k := range [][]byte{d.ks.big(l.ID), d.ks.counts(l.ID), d.ks.rows(l.ID)} {
					prefix(l.ID, 0, k)
				}
				for _, x := range l.everyIndex() {
					if x.ID < branchIndexes {
						prefix(l.ID, x.ID, d.ks.index(l.ID, x.ID))
					}
				}
			}
		}
	}
	slices.SortFunc(list, func(a, b unit) int { return bytes.Compare(a.Begin.FDBKey(), b.Begin.FDBKey()) })
	return list
}

// in tells whether the unit still belongs to something.
func (u *unit) in(c *Catalog) bool {
	if u.tab == 0 {
		return true
	}
	for _, s := range c.Schemas {
		for _, t := range s.Tables {
			if t.ID == u.tab || t.Rewrite != nil && t.Rewrite.ID == u.tab {
				return u.index == 0 || slices.ContainsFunc(t.everyIndex(), func(x *Index) bool { return x.ID == u.index })
			}
		}
	}
	l := c.holder(u.tab)
	return l != nil && (u.index == 0 || slices.ContainsFunc(l.everyIndex(), func(x *Index) bool { return x.ID == u.index }))
}

// StartPromotion has a branch become an independent tenant. Servers do that in the
// background, which may make others slowdown percent slower. That is the default if it is nil. need is what it
// will store then, about, and the error ErrTooSmall if that is more than it may. If it
// has begun already, only that changes.
func (d *DB) StartPromotion(name string, slowdown *int) (need int64, err error) {
	list, err := d.Tenants()
	if err != nil {
		return 0, err
	}
	x := findTenant(list, name)
	if x == nil || x.Branch == nil || x.State == TenantDropping {
		return 0, ErrNoBranch
	}
	if x.Branch.Promoting {
		if slowdown == nil {
			return 0, ErrPromoting
		}
		return 0, d.ChangeTenant(name, func(y *Tenant) error {
			if y.ID != x.ID || y.Branch == nil {
				return ErrNoBranch
			}
			y.Branch.Slowdown = *slowdown
			return nil
		})
	}
	b := d.Tenant(x)
	err = b.update(func(t *Txn) error {
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		var sizes []fdb.FutureInt64
		for _, u := range b.units(c, x.Branch.Below) {
			sizes = append(sizes, t.tr.Snapshot().GetEstimatedRangeSizeBytes(u.KeyRange))
		}
		need = 0
		for _, f := range sizes {
			n, err := f.Get()
			if err != nil {
				return err
			}
			need += n
		}
		return nil
	})
	if err != nil {
		return 0, err
	}
	return need, d.ChangeTenant(name, func(y *Tenant) error {
		switch {
		case y.ID != x.ID || y.Branch == nil:
			return ErrNoBranch
		case y.State == TenantPreparing:
			return ErrTenantClosed
		case y.Limits.Storage > 0 && need > y.Limits.Storage:
			return ErrTooSmall
		}
		if y.Branch.Promoting, y.Branch.Slowdown = true, DefaultSlowdown; slowdown != nil {
			y.Branch.Slowdown = *slowdown
		}
		return nil
	})
}

// ErrTooSmall is returned if a branch may not store all that it would have to.
var ErrTooSmall = errors.New("the data is larger than what the branch may store")

// promotion returns how far that of a branch is.
func (t *Txn) promotion(id int64) (p promotion, err error) {
	b, err := t.tr.Get(t.db.ks.promotion(id)).Get()
	if err == nil && b != nil {
		err = json.Unmarshal(b, &p)
	}
	return p, err
}

// PromotionPercent returns how much of a branch is copied.
func (d *DB) PromotionPercent(id int64) (percent int, err error) {
	err = d.update(func(t *Txn) error {
		p, err := t.promotion(id)
		percent = p.Percent
		return err
	})
	return percent, err
}

// PromoteBranches makes the branches independent for which that was asked. It
// returns when that is done or done is closed. Every server may call it.
func (d *DB) PromoteBranches(done <-chan struct{}) error {
	list, err := d.Tenants()
	if err != nil {
		return err
	}
	var failed []error
	for _, x := range list {
		if x.Branch == nil || !x.Branch.Promoting || x.State == TenantDropping {
			continue
		}
		switch err := d.promote(x, done); {
		case errors.Is(err, errNotOwner), errors.Is(err, ErrTenantClosed):
		case errors.Is(err, ErrSnapshotLost):
			slog.Warn("cannot promote a branch, because its snapshot is gone", "branch", x.Name)
			if err := d.ChangeTenant(x.Name, func(y *Tenant) error {
				if y.ID == x.ID && y.Branch != nil {
					y.Branch.Promoting = false
				}
				return nil
			}); err != nil {
				failed = append(failed, err)
			}
		case err != nil:
			failed = append(failed, err)
		}
	}
	return errors.Join(failed...)
}

func (d *DB) promote(x *Tenant, done <-chan struct{}) error {
	owner := rand.Text()
	var at promotion
	speed := &governor{db: d, wrote: d.ks.key("z", "p", x.ID, "probe")}
	save := func(first, last bool) error { // at has what is new
		return d.update(func(t *Txn) error {
			p, err := t.promotion(x.ID)
			if err != nil {
				return err
			}
			if first && time.Now().After(p.Until) {
				at = p
			} else if p.Owner != owner {
				return errNotOwner
			}
			if at.Owner, at.Until = owner, time.Now().Add(promotionLease); last {
				at.Until = time.Now() // somebody else may go on at once
			}
			now, err := d.alive(t, x.ID)
			if err != nil {
				return err
			}
			if now.Branch != nil {
				speed.allow(now.Branch.Slowdown)
			}
			b, err := json.Marshal(at)
			if err == nil {
				t.set(d.ks.promotion(x.ID), b)
			}
			return err
		})
	}
	if err := save(true, false); err != nil {
		return err
	}
	slog.Info("promoting a branch", "branch", x.Name, "percent", at.Percent)
	b := d.Tenant(x)
	b.batch = true

	pieces, err := b.pieces(x.Branch.Below)
	if err != nil {
		return err
	}
	total, passed := int64(1), int64(0)
	from := 0
	for i, p := range pieces {
		total += p.size
		if at.Next != nil && bytes.Compare(p.End.FDBKey(), append(b.ks.key(), at.Next...)) <= 0 {
			passed += p.size
			from = i + 1
		}
	}
	var (
		mu       sync.Mutex
		finished = make([]bool, len(pieces))
		low      = from // all before are finished
		next     = from
		failure  error
		wg       sync.WaitGroup
		stop     = make(chan struct{})
		stopOnce sync.Once
	)
	end := func(err error) {
		stopOnce.Do(func() { failure = err; close(stop) })
	}
	parent := d.instance(x.Branch.Parent).key()
	for _, p := range pieces {
		speed.probed = append(speed.probed, appendKey(parent, p.Begin.FDBKey()[len(b.ks.key()):]...))
	}
	governed := make(chan struct{})
	defer close(governed)
	go speed.run(governed)
	for range adoptWorkers {
		wg.Go(func() {
			for {
				mu.Lock()
				i := next
				next++
				mu.Unlock()
				if i >= len(pieces) {
					return
				}
				if err := b.adopt(&pieces[i].unit, speed, stop); err != nil {
					end(err)
					return
				}
				mu.Lock()
				for finished[i] = true; low < len(pieces) && finished[low]; low++ {
					passed += pieces[low].size
				}
				mu.Unlock()
			}
		})
	}
	ready := make(chan struct{})
	go func() { wg.Wait(); close(ready) }()
	tick := time.NewTicker(promotionSaves)
	defer tick.Stop()
	note := func() {
		mu.Lock()
		defer mu.Unlock()
		if at.Percent = int(passed * 100 / total); low > 0 {
			at.Next = pieces[low-1].End.FDBKey()[len(b.ks.key()):]
		}
	}
	for busy := true; busy; {
		select {
		case <-ready:
			busy = false
		case <-done:
			end(errNotOwner)
			<-ready
			note()
			if err := save(false, true); err != nil && !errors.Is(err, errNotOwner) {
				return err
			}
			return errNotOwner
		case <-tick.C:
			note()
			if err := save(false, false); err != nil {
				end(err)
			}
		}
	}
	if failure != nil {
		return failure
	}
	if err := d.release(x.ID, b); err != nil {
		return err
	}
	slog.Info("a branch is independent now", "branch", x.Name)
	return nil
}

// alive has t fail if the tenant is about to be removed, or gets so before the commit.
func (d *DB) alive(t *Txn, id int64) (*Tenant, error) {
	b, err := t.tr.Get(d.ks.tenant(id)).Get()
	if err != nil {
		return nil, err
	}
	x := &Tenant{}
	if b == nil || json.Unmarshal(b, x) != nil || x.State == TenantDropping {
		return nil, ErrTenantClosed
	}
	return x, nil
}

type piece struct {
	unit
	size int64
}

// pieces divides the units, in order.
func (d *DB) pieces(below int64) (list []piece, err error) {
	err = d.update(func(t *Txn) error {
		list = nil
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		units := d.units(c, below)
		sizes, points := make([]fdb.FutureInt64, len(units)), make([]fdb.FutureKeyArray, len(units))
		size, total := make([]int64, len(units)), int64(0)
		view := t.tr.Snapshot()
		for i, u := range units {
			sizes[i] = view.GetEstimatedRangeSizeBytes(u.KeyRange)
		}
		for i := range units {
			if size[i], err = sizes[i].Get(); err != nil {
				return err
			}
			total += size[i]
		}
		each := min(max(total/adoptPieces, minPiece), maxPiece)
		for i, u := range units {
			if size[i] > each {
				points[i] = view.GetRangeSplitPoints(u.KeyRange, each)
			}
		}
		for i, u := range units {
			if points[i] == nil {
				list = append(list, piece{u, size[i]})
				continue
			}
			keys, err := points[i].Get()
			if err != nil {
				return err
			}
			begin, count := u.Begin, int64(max(len(keys)-1, 1))
			for j := 1; j < len(keys)-1; j++ {
				list = append(list, piece{unit{u.tab, u.index, fdb.KeyRange{Begin: begin, End: keys[j]}}, size[i] / count})
				begin = keys[j]
			}
			list = append(list, piece{unit{u.tab, u.index, fdb.KeyRange{Begin: begin, End: u.End}}, size[i] / count})
		}
		return nil
	})
	return list, err
}

// adopt copies a unit.
func (d *DB) adopt(u *unit, speed *governor, stop <-chan struct{}) error {
	share := 1 // of a step, less if others change the same keys
	for at := u.Begin; at != nil; {
		size := speed.wait(stop)
		if size == 0 {
			return errNotOwner
		}
		var next fdb.Key
		copied := 0
		again := false
		err := d.update(func(t *Txn) (err error) {
			if next = nil; again { // somebody has changed the same keys
				share *= 4
			}
			again = true
			c, err := t.Catalog()
			if err != nil {
				return err
			}
			// A table that gets dropped at the same time must not come back.
			if err := t.tr.AddReadConflictKey(d.ks.version()); err != nil {
				return err
			}
			if err := d.closed(t); err != nil || !u.in(c) {
				return err
			}
			if next, copied, err = t.tr.Adopt(fdb.KeyRange{Begin: at, End: u.End}, max(size/share, 1)); copied > 0 {
				t.dirty = true
			}
			return err
		})
		var fe fdb.Error
		if errors.As(err, &fe) { // such as a key that changes all the time
			select {
			case <-stop:
			case <-time.After(time.Second):
			}
			continue
		}
		if err != nil {
			return err
		}
		share = max(share/2, 1)
		speed.did(size, copied)
		if at = nil; next != nil {
			at = next
		}
	}
	return nil
}

// release makes a normal tenant of a branch whose own keys are complete.
func (d *DB) release(id int64, b *DB) error {
	return d.update(func(t *Txn) error {
		v, err := t.tr.Get(d.ks.tenant(id)).Get()
		if err != nil {
			return err
		}
		x := &Tenant{}
		if v == nil || json.Unmarshal(v, x) != nil || x.State == TenantDropping {
			return ErrTenantClosed
		}
		if x.Branch == nil {
			return nil // it is done, but the answer got lost
		}
		parent := d.instance(x.Branch.Parent)
		if v, err = t.tr.Get(parent.snapshots()).Get(); err != nil {
			return err
		}
		s, err := decodeSnapshots(v)
		if err != nil {
			return err
		}
		from := s.at(x.Branch.Epoch)
		if from == nil || from.Lost != nil {
			return ErrSnapshotLost
		}
		now := time.Now().UTC().Truncate(time.Second)
		from.Promoted, from.Released = append(from.Promoted, id), &now
		if v, err = json.Marshal(s); err != nil {
			return err
		}
		t.set(parent.snapshots(), v)

		// Its own epochs go on after those in its definitions of indexes.
		if v, err = json.Marshal(&snapshots{Last: s.Last}); err != nil {
			return err
		}
		t.set(b.ks.snapshots(), v)
		// It has no binary log yet, so that nothing waits to be copied there.
		kvs, err := t.tr.GetRange(prefixRange(b.ks.tables()), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			def := &Table{}
			if err := decodeTable(kv.Value, def); err != nil {
				return err
			}
			if def.LogCopy == LogComplete {
				continue
			}
			def.LogCopy = LogComplete
			if v, err = encodeTable(def); err != nil {
				return err
			}
			t.set(kv.Key, v)
		}
		for _, ks := range []keyspace{parent, b.ks} { // as in ddlNow
			if err := t.tr.AddReadConflictKey(ks.version()); err != nil {
				return err
			}
			t.tr.SetVersionstampedValue(ks.version(), make([]byte, 14))
		}
		t.tr.SetVersionstampedValue(metadataVersionKey, make([]byte, 14))
		t.clear(d.ks.promotion(id))
		t.clearRange(prefixRange(d.ks.promotion(id)))
		x.Branch, x.Promoted = nil, &now
		return t.putTenant(x)
	})
}

// Detach has d work without the layers of a branch that has become independent.
func (d *DB) Detach() { d.layers.Store(nil) }

// cleanPromoted removes the marks of removed keys, once no server uses them.
func (d *DB) cleanPromoted(list []*Tenant) error {
	for _, x := range list {
		if x.Promoted == nil || x.State == TenantDropping || time.Since(*x.Promoted) < dropWait {
			continue
		}
		if err := d.update(func(t *Txn) error {
			t.clearRange(prefixRange(d.ks.ofTenant(x.ID).key("y")))
			_, err := d.alive(t, x.ID)
			return err
		}); err != nil && !errors.Is(err, ErrTenantClosed) {
			return err
		}
		if err := d.ChangeTenant(x.Name, func(y *Tenant) error {
			if y.ID == x.ID {
				y.Promoted = nil
			}
			return nil
		}); err != nil && !errors.Is(err, ErrNoTenant) && !errors.Is(err, ErrTenantClosed) {
			return err
		}
	}
	return nil
}

// AdoptAll copies everything without a lease, for tests.
func (d *DB) AdoptAll() error {
	list, err := d.pieces(math.MaxInt64)
	for i := range list {
		if err == nil {
			err = d.adopt(&list[i].unit, &governor{rate: fastest}, nil)
		}
	}
	return err
}
