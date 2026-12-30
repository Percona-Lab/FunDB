package store

import (
	"encoding/json"
	"errors"
	"log/slog"
	"slices"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A branch is a tenant that begins with what an instance had at a snapshot. Its
// keyspace has only what is different:
//
//	(branch, rest of the key)            what it has written
//	(branch, "y", rest of the key)       what it has removed
//
// Transactions of a branch see the rest through the layers of package fdb, so that
// nothing else has to know that it is one. It has copies of the definitions of the
// tables from then on, whose ids are below that of any new table, and tables that
// the branch or the instance creates later are only its own.
type Branch struct {
	Parent   int64  `json:"parent,omitempty"` // tenant, 0 for the operator's instance
	Snapshot string `json:"snapshot"`
	Epoch    int64  `json:"epoch"`
	Below    int64  `json:"below"` // see Snapshot
	// Expires is when it gets dropped, nil for never.
	Expires *time.Time `json:"expires,omitempty"`
	// Lifetime is for how long it lives after RESET, 0 for ever.
	Lifetime time.Duration `json:"lifetime,omitempty"`
	// Script has the statements that prepare it before anybody can connect.
	Script string `json:"script,omitempty"`
	// Promoting tells that it is about to become independent, see promote.go.
	Promoting bool `json:"promoting,omitempty"`
	// Slowdown is by how many percent others may get slower by that, or AnySlowdown.
	Slowdown int `json:"slowdown,omitempty"`
}

// TenantPreparing is the state of a branch whose script has not finished.
const TenantPreparing TenantState = "PREPARING"

// ErrBranchExists and the others are about branches.
var (
	ErrTenantHasSnapshots = errors.New("the tenant has snapshots with branches")
	ErrNoBranch           = errors.New("no such branch")
	ErrPromoting          = errors.New("the branch is being promoted")
)

// BranchDefaults are the limits of a branch and its snapshot that CREATE BRANCH and
// CREATE SNAPSHOT do not mention.
type BranchDefaults struct {
	Limits     TenantLimits  `json:"limits"`
	Lifetime   time.Duration `json:"lifetime"`
	MaxHistory int64         `json:"max_history"`
}

func (k keyspace) branchDefaults() fdb.Key { return k.key("z", "d") }

func (t *Txn) branchDefaults() (b BranchDefaults, err error) {
	b = BranchDefaults{TenantLimits{Connections: 100, Storage: 10 << 30, Units: 1000, BurstSeconds: DefaultBurstSeconds}, 7 * 24 * time.Hour, DefaultMaxHistory}
	v, err := t.tr.Get(t.db.ks.branchDefaults()).Get()
	if err == nil && v != nil {
		b = BranchDefaults{}
		err = json.Unmarshal(v, &b)
	}
	return b, err
}

// BranchDefaults returns the defaults of the whole installation.
func (d *DB) BranchDefaults() (b BranchDefaults, err error) {
	err = d.update(func(t *Txn) error {
		b, err = t.branchDefaults()
		return err
	})
	return b, err
}

// ChangeBranchDefaults lets fn change them. Branches that exist keep what they have.
func (d *DB) ChangeBranchDefaults(fn func(*BranchDefaults)) error {
	return d.update(func(t *Txn) error {
		b, err := t.branchDefaults()
		if err != nil {
			return err
		}
		fn(&b)
		v, err := json.Marshal(b)
		if err == nil {
			t.set(d.ks.branchDefaults(), v)
		}
		return err
	})
}

// layersOf returns what a branch sees of its parent.
func (d *DB) layersOf(x *Tenant) *fdb.Layers {
	id, b, branch := x.ID, x.Branch, d.ks.ofTenant(x.ID)
	parent := d.instance(b.Parent)
	below, epoch := b.Below, b.Epoch
	return &fdb.Layers{
		Own: branch.key(), Gone: branch.key("y"), Base: parent.key(), History: parent.history, Epoch: epoch,
		Covers: func(suffix []byte) (covered, sums bool) {
			p, ok := partOf(suffix)
			return ok && max(p.table, -p.table) < below && p.index < branchIndexes, p.kind == 'c'
		},
		Record: parent.snapshots(),
		Newest: func(record []byte) (int64, bool, error) {
			s, err := decodeSnapshots(record)
			if err != nil {
				return 0, false, err
			}
			switch x := s.at(epoch); {
			case x != nil && slices.Contains(x.Promoted, id):
				return 0, true, nil
			case x == nil && slices.ContainsFunc(s.Free, func(f freed) bool { return f.Tenant == id }):
				return 0, true, nil
			case x == nil || x.Lost != nil:
				return 0, false, ErrSnapshotLost
			}
			return s.Last, false, nil
		},
	}
}

// instance returns the keyspace of a tenant, or that of d itself for 0.
func (d *DB) instance(id int64) keyspace {
	if id == 0 {
		return d.ks
	}
	return d.ks.ofTenant(id)
}

// IsBranch reports whether d is the instance of a branch.
func (d *DB) IsBranch() bool { return d.layers.Load() != nil }

// branches reads which there are, except for dropped ones. Whoever creates one in
// the meantime makes the commit fail.
func (t *Txn) branches(system *DB) (list []*Tenant, err error) {
	x := &Txn{db: system, tr: t.tr}
	all, err := x.tenants()
	for _, b := range all {
		if b.Branch != nil && b.State != TenantDropping && system.instance(b.Branch.Parent) == t.db.ks {
			list = append(list, b)
		}
	}
	return list, err
}

// onSnapshot fills in the snapshot of a branch, which must not go away before the
// commit.
func (t *Txn) onSnapshot(b *Branch) error {
	v, err := t.tr.Get(t.db.instance(b.Parent).snapshots()).Get()
	if err != nil {
		return err
	}
	s, err := decodeSnapshots(v)
	if err != nil {
		return err
	}
	x := s.named(b.Snapshot)
	switch {
	case x == nil:
		return ErrNoSnapshot
	case x.Lost != nil:
		return ErrSnapshotLost
	}
	b.Snapshot, b.Epoch, b.Below = x.Name, x.Epoch, x.Below
	if b.Expires = nil; b.Lifetime > 0 {
		end := time.Now().UTC().Truncate(time.Second).Add(b.Lifetime)
		b.Expires = &end
	}
	return nil
}

// keepAccounts copies what a branch has changed about accounts, and its mode.
func (t *Txn) keepAccounts(from, to keyspace) error {
	accounts := prefixRange(from.accounts())
	mode := from.compat()
	for _, r := range []fdb.KeyRange{accounts, {Begin: mode, End: after(mode)}} {
		for _, prefix := range [][2][]byte{{from.key(), to.key()}, {from.key("y"), to.key("y")}} {
			at := func(k fdb.KeyConvertible) fdb.Key { return appendKey(prefix[0], k.FDBKey()[len(from.key()):]...) }
			kvs, err := t.tr.GetRange(fdb.KeyRange{Begin: at(r.Begin), End: at(r.End)}, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			if err != nil {
				return err
			}
			for _, kv := range kvs {
				t.set(appendKey(prefix[1], kv.Key[len(prefix[0]):]...), kv.Value)
			}
		}
	}
	return nil
}

// ResetBranch replaces a branch by a new one of the same name, from the same
// snapshot or another one of the same instance. Only what it has changed about
// accounts stays. It is not active until Activate.
func (d *DB) ResetBranch(name, snapshot string) (made *Tenant, err error) {
	err = d.update(func(t *Txn) error {
		list, err := t.tenants()
		if err != nil {
			return err
		}
		old := findTenant(list, name)
		if old == nil || old.Branch == nil {
			return ErrNoBranch
		}
		if old.State == TenantDropping {
			return ErrTenantClosed
		}
		if old.Branch.Promoting {
			return ErrPromoting
		}
		x, b := *old, *old.Branch
		x.State = TenantPreparing
		if x.Branch = &b; snapshot != "" {
			b.Snapshot = snapshot
		}
		if err := t.onSnapshot(&b); err != nil {
			return err
		}
		if err := t.endTenant(old); err != nil {
			return err
		}
		if err := t.newTenant(&x); err != nil {
			return err
		}
		made = &x
		return t.keepAccounts(d.ks.ofTenant(old.ID), d.ks.ofTenant(x.ID))
	})
	return made, err
}

// Activate lets clients connect to a branch that is ready.
func (d *DB) Activate(id int64) error {
	return d.update(func(t *Txn) error {
		b, err := t.tr.Get(d.ks.tenant(id)).Get()
		if err != nil {
			return err
		}
		x := &Tenant{}
		if b == nil || json.Unmarshal(b, x) != nil || x.State != TenantPreparing {
			return ErrTenantClosed
		}
		x.State, x.Changed = TenantActive, time.Now().UTC().Truncate(time.Second)
		return t.putTenant(x)
	})
}

// implicitWait is how long a snapshot for one branch waits for it.
const implicitWait = time.Minute

// CareForBranches drops branches and snapshots whose time is over. Every server may
// call it for the operator's instance.
func (d *DB) CareForBranches() error {
	list, err := d.Tenants()
	if err != nil {
		return err
	}
	now := time.Now()
	for _, x := range list {
		if x.State == TenantDropping || x.Branch == nil || x.Branch.Promoting || x.Branch.Expires == nil || now.Before(*x.Branch.Expires) {
			continue
		}
		slog.Info("dropping a branch whose time is over", "branch", x.Name)
		err := d.ChangeTenant(x.Name, func(x *Tenant) error {
			if x.Branch != nil && !x.Branch.Promoting && x.Branch.Expires != nil && !now.Before(*x.Branch.Expires) {
				x.State = TenantDropping
			}
			return nil
		})
		if err != nil && !errors.Is(err, ErrNoTenant) && !errors.Is(err, ErrTenantClosed) {
			return err
		}
	}
	if err := d.cleanPromoted(list); err != nil {
		return err
	}
	over := func(x *Snapshot) bool {
		return x.Implicit && now.Sub(x.Created) > implicitWait && (x.Released == nil || now.Sub(*x.Released) > implicitWait) || x.Expires != nil && !now.Before(*x.Expires)
	}
	ids, err := d.withSnapshots(list, func(s *snapshots) bool { return slices.ContainsFunc(s.List, over) })
	if err != nil {
		return err
	}
	for _, id := range ids {
		if _, _, err := d.parent(id).dropSnapshots(d, over); err != nil && !errors.Is(err, ErrTenantClosed) {
			return err
		}
	}
	return nil
}

// withSnapshots returns the ids of the instances among the tenants, and 0 for d
// itself, whose snapshots want says yes to.
func (d *DB) withSnapshots(list []*Tenant, want func(*snapshots) bool) (ids []int64, err error) {
	parents := []int64{0}
	for _, x := range list {
		if x.State != TenantDropping && x.Branch == nil {
			parents = append(parents, x.ID)
		}
	}
	err = d.update(func(t *Txn) error {
		ids = nil
		reads := make([]fdb.FutureByteSlice, len(parents))
		for i, id := range parents {
			reads[i] = t.tr.Snapshot().Get(d.instance(id).snapshots())
		}
		for i, f := range reads {
			b, err := f.Get()
			if err != nil {
				return err
			}
			s, err := decodeSnapshots(b)
			if err != nil {
				return err
			}
			if want(s) {
				ids = append(ids, parents[i])
			}
		}
		return nil
	})
	return ids, err
}

// InstanceSnapshots are those of the tenant with that id, or of the operator for 0.
type InstanceSnapshots struct {
	Tenant int64
	List   []SnapshotState
}

// AllSnapshots returns the snapshots of d and of its tenants.
func (d *DB) AllSnapshots(tenants []*Tenant) (out []InstanceSnapshots, err error) {
	ids, err := d.withSnapshots(tenants, func(s *snapshots) bool { return len(s.List) > 0 })
	if err != nil {
		return nil, err
	}
	for _, id := range ids {
		list, err := d.parent(id).Snapshots()
		if err != nil {
			return nil, err
		}
		out = append(out, InstanceSnapshots{id, list})
	}
	return out, nil
}

// Parent returns the instance that has the snapshot of a branch.
func (d *DB) Parent(b *Branch) *DB { return d.parent(b.Parent) }

// parent returns the instance of a tenant that can have snapshots, or d for 0.
func (d *DB) parent(id int64) *DB {
	if id == 0 {
		return d
	}
	return d.Tenant(&Tenant{ID: id})
}

// SnapshotsOf returns the instance in which a tenant's snapshots are made, or d
// itself if the name is "".
func (d *DB) SnapshotsOf(tenant string) (*DB, int64, error) {
	if tenant == "" {
		return d, 0, nil
	}
	list, err := d.Tenants()
	if err != nil {
		return nil, 0, err
	}
	x := findTenant(list, tenant)
	if x == nil || x.State == TenantDropping {
		return nil, 0, ErrNoTenant
	}
	if x.Branch != nil {
		return nil, 0, ErrOfBranch
	}
	return d.parent(x.ID), x.ID, nil
}

// DropImplicit drops the snapshot of a branch that is gone, if it was made for it.
func (d *DB) DropImplicit(b *Branch) error {
	_, _, err := d.parent(b.Parent).dropSnapshots(d, func(x *Snapshot) bool { return x.Implicit && x.Epoch == b.Epoch })
	return err
}

// ImplicitName is the name of a snapshot that is made for a branch now.
func ImplicitName(branch string) string {
	return branch + "@" + time.Now().UTC().Format("20060102-150405.000")
}

// InstanceLong is what the tenant with that id, or the operator for 0, has for long
// transactions.
type InstanceLong struct {
	Tenant int64
	LongState
}

// LongStates returns it for d and those of its tenants that have them on.
func (d *DB) LongStates(tenants []*Tenant) (out []InstanceLong, err error) {
	ids := []int64{0}
	for _, x := range tenants {
		if x.State != TenantDropping && x.Branch == nil {
			ids = append(ids, x.ID)
		}
	}
	on := make([]bool, len(ids))
	if err = d.update(func(t *Txn) error {
		reads := make([]fdb.FutureByteSlice, len(ids))
		for i, id := range ids {
			reads[i] = t.tr.Snapshot().Get(d.instance(id).long())
		}
		for i, f := range reads {
			b, err := f.Get()
			if err != nil {
				return err
			}
			l, err := decodeLong(b)
			if err != nil {
				return err
			}
			on[i] = l.On
		}
		return nil
	}); err != nil {
		return nil, err
	}
	for i, id := range ids {
		if on[i] {
			s, err := d.parent(id).LongState()
			if err != nil {
				return nil, err
			}
			out = append(out, InstanceLong{id, s})
		}
	}
	return out, nil
}
