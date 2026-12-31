package store

import (
	"cmp"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A tenant is a FunDB instance of its own, with its databases, accounts and
// settings, in the same cluster and maybe the same process as others. It is a
// keyspace that is listed in the keyspace of the operator's instance:
//
//	(ks, "z", "id")                      next tenant id
//	(ks, "z", "v")                       changes with every change of the list
//	(ks, "z", "t", id)                   Tenant (JSON)
//	(ks, "z", "b", id)                   request units that may be used, see usage.go
//	(ks, "z", "s", id, server)           what a server last told, see usage.go
//	(ks, "z", "p", id)                   how far a branch is that becomes independent, see promote.go
//	(ks, "z", "u", id, hour, what)       usage of an hour, added up
//	(ks, "z", "a", id, what)             usage since the tenant was created
//
// The name of the keyspace has the tenant's id, which is never used again, so
// that renaming costs nothing and nobody finds the data of a dropped tenant.
type Tenant struct {
	ID      int64        `json:"id"`
	Name    string       `json:"name"`
	Port    int          `json:"port"`           // 0 if it has a user
	User    string       `json:"user,omitempty"` // logs in at the operator's port; the tenant's only one
	State   TenantState  `json:"state"`
	Limits  TenantLimits `json:"limits"`
	Created time.Time    `json:"created"`
	Changed time.Time    `json:"changed"` // to State
	Branch  *Branch      `json:"branch,omitempty"`
	// Promoted is when a branch became independent. It is nil again once the
	// marks of removed keys are gone.
	Promoted *time.Time `json:"promoted,omitempty"`
}

// TenantState tells what servers do with a tenant.
type TenantState string

const (
	TenantActive    TenantState = "ACTIVE"
	TenantSuspended TenantState = "SUSPENDED" // no connections, the data stays
	TenantDropping  TenantState = "DROPPING"  // its data is about to be removed
)

// TenantLimits apply to all servers together. 0 stands for no limit.
type TenantLimits struct {
	Connections int   `json:"connections,omitempty"`
	Storage     int64 `json:"storage,omitempty"` // bytes, one copy
	// Units is how many request units a tenant earns per second, of which it can
	// save up what it earns in BurstSeconds. It can use up to BurstUnits per
	// second while it has savings.
	Units        int64 `json:"units,omitempty"`
	BurstUnits   int64 `json:"burst_units,omitempty"` // 0: burstFactor times Units
	BurstSeconds int64 `json:"burst_seconds,omitempty"`
}

const (
	// DefaultBurstSeconds is for how long a tenant saves up units.
	DefaultBurstSeconds = 15 * 60
	burstFactor         = 4
)

// Burst returns the largest number of units per second.
func (l *TenantLimits) Burst() int64 {
	if l.BurstUnits == 0 {
		return l.Units * burstFactor
	}
	return max(l.BurstUnits, l.Units)
}

// MostSaved returns how many units a tenant can save up. With less than a second's
// worth it could not use all that it earns.
func (l *TenantLimits) MostSaved() int64 { return l.Units * max(l.BurstSeconds, 1) }

// Errors about tenants.
var (
	ErrTenantExists = errors.New("tenant exists")
	ErrNoTenant     = errors.New("no such tenant")
	ErrTenantClosed = errors.New("tenant is not active")
	ErrPortTaken    = errors.New("another tenant has this port")
	ErrUserTaken    = errors.New("another tenant has this user")
)

// dropWait is how long after DROP TENANT its data is removed. By then no server
// works for it any more.
const dropWait = 20 * time.Second

func (k keyspace) tenants() fdb.Key        { return k.key("z", "t") }
func (k keyspace) tenant(id int64) fdb.Key { return k.key("z", "t", id) }
func (k keyspace) tenantVersion() fdb.Key  { return k.key("z", "v") }
func (k keyspace) tenantID() fdb.Key       { return k.key("z", "id") }

func (k keyspace) ofTenant(id int64) keyspace { return keyspace(fmt.Sprintf("%s/%d", string(k), id)) }

// Tenants returns the list, ordered by id.
func (t *Txn) tenants() (list []*Tenant, err error) {
	kvs, err := t.tr.GetRange(prefixRange(t.db.ks.tenants()), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
	if err != nil {
		return nil, err
	}
	for _, kv := range kvs {
		x := &Tenant{}
		if err := json.Unmarshal(kv.Value, x); err != nil {
			return nil, fmt.Errorf("tenant %s: %w", describe(kv.Key), err)
		}
		list = append(list, x)
	}
	return list, nil
}

// Tenants returns all tenants, ordered by id.
func (d *DB) Tenants() (list []*Tenant, err error) {
	err = d.update(func(t *Txn) error {
		list, err = t.tenants()
		return err
	})
	return list, err
}

// TenantsVersion changes with every change of the list.
func (d *DB) TenantsVersion() (v string, err error) {
	err = d.update(func(t *Txn) error {
		b, err := t.tr.Get(d.ks.tenantVersion()).Get()
		v = string(b)
		return err
	})
	return v, err
}

// TenantByID returns nil if there is no such tenant.
func (d *DB) TenantByID(id int64) (x *Tenant, err error) {
	err = d.update(func(t *Txn) error {
		x = nil
		b, err := t.tr.Snapshot().Get(d.ks.tenant(id)).Get()
		if err != nil || b == nil {
			return err
		}
		x = &Tenant{}
		return json.Unmarshal(b, x)
	})
	return x, err
}

func findTenant(list []*Tenant, name string) *Tenant {
	if i := slices.IndexFunc(list, func(t *Tenant) bool { return strings.EqualFold(t.Name, name) }); i >= 0 {
		return list[i]
	}
	return nil
}

func (t *Txn) putTenant(x *Tenant) error {
	b, err := json.Marshal(x)
	if err == nil {
		t.set(t.db.ks.tenant(x.ID), b)
		t.tr.SetVersionstampedValue(t.db.ks.tenantVersion(), make([]byte, 14))
	}
	return err
}

// newTenant stores a new tenant and gives it an id.
func (t *Txn) newTenant(x *Tenant) error {
	b, err := t.tr.Get(t.db.ks.tenantID()).Get()
	if err != nil {
		return err
	}
	if x.ID = 1; len(b) == 8 {
		x.ID = int64(binary.BigEndian.Uint64(b))
	}
	t.set(t.db.ks.tenantID(), binary.BigEndian.AppendUint64(nil, uint64(x.ID+1)))
	x.Created = time.Now().UTC().Truncate(time.Second)
	x.Changed = x.Created
	if x.Branch != nil { // so that servers can keep the catalog
		t.tr.SetVersionstampedValue(t.db.ks.ofTenant(x.ID).version(), make([]byte, 14))
		t.set(t.db.ks.ofTenant(x.ID).eventSwitch(), []byte("0")) // its events are copies
	}
	return t.putTenant(x)
}

// endTenant frees the name of a tenant and has its data removed.
func (t *Txn) endTenant(x *Tenant) error {
	x.State, x.Changed = TenantDropping, time.Now().UTC().Truncate(time.Second)
	x.Name = fmt.Sprintf("%s (dropped, %d)", x.Name, x.ID)
	x.Port, x.User = -int(x.ID), ""
	return t.putTenant(x)
}

// CreateTenant adds a tenant. If it has neither a user nor a port, it gets the
// first free one from firstPort on. A branch needs the name of its snapshot.
func (d *DB) CreateTenant(x Tenant, firstPort int) (made *Tenant, err error) {
	err = d.update(func(t *Txn) error {
		list, err := t.tenants()
		if err != nil {
			return err
		}
		if findTenant(list, x.Name) != nil {
			return ErrTenantExists
		}
		taken := map[int]bool{}
		for _, o := range list {
			if taken[o.Port] = true; x.User != "" && o.User == x.User {
				return ErrUserTaken
			}
		}
		if x.Port != 0 && taken[x.Port] {
			return ErrPortTaken
		}
		port := x.Port
		if x.User == "" {
			for port = cmp.Or(port, firstPort); taken[port]; port++ {
			}
		}
		y := x
		y.Port, y.State = port, cmp.Or(x.State, TenantActive)
		if y.Branch != nil {
			own := *y.Branch
			if err := t.onSnapshot(&own); err != nil {
				return err
			}
			y.Branch = &own
		}
		err = t.newTenant(&y)
		made = &y
		return err
	})
	return made, err
}

// ChangeTenant lets fn change a tenant.
func (d *DB) ChangeTenant(name string, fn func(*Tenant) error) error {
	return d.update(func(t *Txn) error {
		list, err := t.tenants()
		if err != nil {
			return err
		}
		x := findTenant(list, name)
		if x == nil {
			return ErrNoTenant
		}
		if x.State == TenantDropping {
			return ErrTenantClosed
		}
		was := *x
		if err := fn(x); err != nil {
			return err
		}
		if o := findTenant(list, x.Name); o != nil && o != x {
			return ErrTenantExists
		}
		for _, o := range list {
			switch {
			case o == x:
			case x.User != "" && o.User == x.User:
				return ErrUserTaken
			case x.User == "" && o.Port == x.Port:
				return ErrPortTaken
			}
		}
		if x.State == TenantDropping {
			for _, o := range list {
				if o.Branch != nil && o.Branch.Parent == x.ID && o.State != TenantDropping {
					return ErrTenantHasSnapshots
				}
			}
			if x.Branch == nil {
				if any, err := t.anyPrepared(d.ks.ofTenant(x.ID)); err != nil {
					return err
				} else if any {
					return ErrTenantPrepared
				}
			}
			return t.endTenant(x)
		}
		if x.State != was.State {
			x.Changed = time.Now().UTC().Truncate(time.Second)
		}
		return t.putTenant(x)
	})
}

// Tenant returns a DB for the data of a tenant. Its schema changes fail as soon
// as the tenant is not active any more.
func (d *DB) Tenant(x *Tenant) *DB {
	p := d.Peer()
	p.ks = d.ks.ofTenant(x.ID)
	if x.Branch != nil {
		p.layers.Store(d.layersOf(x))
	}
	p.usage = &Usage{}
	p.system, p.tenant = d.ks, x.ID
	key := d.ks.tenant(x.ID)
	p.closed = func(t *Txn) error {
		b, err := t.tr.Get(key).Get()
		if err != nil {
			return err
		}
		x := &Tenant{}
		if b == nil || json.Unmarshal(b, x) != nil || x.State == TenantDropping {
			return ErrTenantClosed
		}
		return nil
	}
	return p
}

// IsTenant reports whether d is the instance of a tenant.
func (d *DB) IsTenant() bool { return d.closed != nil }

// CountStatement adds a statement to the usage of a tenant.
func (d *DB) CountStatement() {
	if d.usage != nil {
		d.usage.Statements.Add(1)
	}
}

// CountWait adds time that a statement of a tenant had to wait for request units.
func (d *DB) CountWait(t time.Duration) { d.usage.Wait(t) }

// RemoveDropped removes the data of dropped tenants after a while. Every server
// may call it.
func (d *DB) RemoveDropped() error {
	list, err := d.Tenants()
	if err != nil {
		return err
	}
	for _, x := range list {
		if x.State != TenantDropping || time.Since(x.Changed) < dropWait {
			continue
		}
		data := tuple.Tuple{string(d.ks.ofTenant(x.ID))}.Pack()
		if err := d.update(func(t *Txn) error {
			t.clearRange(prefixRange(data))
			t.clear(d.ks.tenant(x.ID))
			for _, part := range []string{"a", "b", "j", "p", "s"} { // the usage by hour is kept
				t.clear(d.ks.key("z", part, x.ID))
				t.clearRange(prefixRange(d.ks.key("z", part, x.ID)))
			}
			t.tr.SetVersionstampedValue(d.ks.tenantVersion(), make([]byte, 14))
			return nil
		}); err != nil {
			return err
		}
	}
	return nil
}

// TenantKeys counts the keys of a tenant, for tests.
func (d *DB) TenantKeys(id int64) (n int, err error) {
	err = d.update(func(t *Txn) error {
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(tuple.Tuple{string(d.ks.ofTenant(id))}.Pack()), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		n = len(kvs)
		return err
	})
	return n, err
}
