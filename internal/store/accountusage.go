package store

import (
	"cmp"
	"encoding/binary"
	"encoding/json"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Accounts have quotas like tenants, and what they use is counted. All of that is in the
// instance that they belong to:
//
//	(ks, "k", "b", user, host)               request units that may be used, see savings
//	(ks, "k", "a", user, host, kind)         what the account has used, see UsageKinds
//	(ks, "k", "u", hour, user, host, kind)   the same for an hour, since 1970
//	(ks, "k", "s", server)                   what a server last told, a ServerStatus
//	(ks, "k", "c", server, user, host)       how many clients it had then
//
// These are not part of snapshots.

func (k keyspace) accountUse(e ...tuple.TupleElement) fdb.Key {
	return k.key(append([]tuple.TupleElement{"k"}, e...)...)
}

// accountHours is for how long the usage of single hours is kept.
const accountHours = 90 * 24

// accountKinds are the UsageKinds that accounts have: no storage.
var accountKinds = UsageKinds[:len(UsageKinds)-1]

// AccountMeter adds up what an account uses on this server and applies its limits.
type AccountMeter struct {
	Allowance
	Name  AccountName
	Usage Usage

	here   atomic.Int64 // connections
	others atomic.Int64 // to other servers

	reported []int64
	told     int64 // connections
}

// Connect counts a client who logs in, unless there are too many already.
func (m *AccountMeter) Connect() bool {
	n, most := m.here.Add(1), int64(m.Limits().Connections)
	if most > 0 && n+m.others.Load() > most {
		m.here.Add(-1)
		return false
	}
	return true
}

// Disconnect is to be called when that client leaves.
func (m *AccountMeter) Disconnect() { m.here.Add(-1) }

// Connections returns how many clients there are on this server.
func (m *AccountMeter) Connections() int64 { return m.here.Load() }

// Counts returns the counters like UsageKinds without the storage.
func (u *Usage) Counts() []int64 { return u.counts() }

// AccountMeters are those of the accounts of an instance that have logged in here.
type AccountMeters struct {
	db     *DB
	server string
	// Hungry is that of all allowances.
	Hungry chan struct{}

	mu   sync.Mutex
	list map[AccountName]*AccountMeter

	ticking  sync.Mutex // for the rest
	last     time.Time
	looked   time.Time // for other limits
	sequence int64
	pruned   int64 // the hour
}

// NewAccountMeters returns the meters for db. server is unique.
func (d *DB) NewAccountMeters(server string) *AccountMeters {
	return &AccountMeters{db: d, server: server, Hungry: make(chan struct{}, 1), list: map[AccountName]*AccountMeter{}}
}

// Of returns the meter of an account.
func (x *AccountMeters) Of(a *Account) *AccountMeter {
	x.mu.Lock()
	defer x.mu.Unlock()
	m := x.list[a.Name]
	if m == nil {
		m = &AccountMeter{Name: a.Name, reported: make([]int64, len(accountKinds))}
		m.Allowance.init(x.db, x.db.ks.accountUse("b", a.Name.User, a.Name.Host), &m.Usage, x.Hungry)
		x.list[a.Name] = m
	}
	m.SetLimits(a.Limits)
	return m
}

// All returns all meters, ordered by name.
func (x *AccountMeters) All() []*AccountMeter {
	x.mu.Lock()
	defer x.mu.Unlock()
	list := make([]*AccountMeter, 0, len(x.list))
	for _, m := range x.list {
		list = append(list, m)
	}
	slices.SortFunc(list, func(a, b *AccountMeter) int { return a.Name.compare(b.Name) })
	return list
}

func (n AccountName) compare(o AccountName) int {
	return cmp.Or(strings.Compare(n.User, o.User), strings.Compare(n.Host, o.Host))
}

// Tick does what is due. It is to be called at least every 200 milliseconds, and when
// Hungry says so.
func (x *AccountMeters) Tick(last bool) error {
	x.ticking.Lock()
	defer x.ticking.Unlock()
	list := x.All()
	if err := x.look(list); err != nil {
		return err
	}
	if !last {
		for _, m := range list {
			if err := m.earn(); err != nil {
				return err
			}
		}
	}
	now := time.Now()
	if now.Sub(x.last) < reportEvery && !last {
		return nil
	}
	x.last = now
	return x.report(list, last)
}

// look learns about changed limits while statements wait. Others see them in the catalog
// that they read, but if all wait nobody reads it.
func (x *AccountMeters) look(list []*AccountMeter) error {
	if time.Since(x.looked) < time.Second {
		return nil
	}
	x.looked = time.Now()
	short := false
	for _, m := range list {
		short = m.short.Swap(false) || short
	}
	if !short {
		return nil
	}
	return x.db.update(func(t *Txn) error {
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		for _, m := range list {
			if a := c.Account(m.Name); a != nil {
				m.SetLimits(a.Limits)
			} else {
				m.SetLimits(TenantLimits{}) // it has been dropped, which the statement will notice
			}
		}
		return nil
	})
}

// report adds up what was used since the last time and learns about the connections to
// other servers.
func (x *AccountMeters) report(list []*AccountMeter, last bool) error {
	type change struct {
		m       *AccountMeter
		counts  []int64
		clients int64
	}
	var changes []change
	limited := false // somebody needs to know about the others
	busy := false
	for _, m := range list {
		c := change{m, m.Usage.counts(), m.here.Load()}
		if last {
			c.clients = 0
		}
		busy = busy || c.clients > 0
		limited = limited || m.Limits().Connections > 0
		if c.clients != m.told || !slices.Equal(c.counts, m.reported) {
			changes = append(changes, c)
		}
	}
	if len(changes) == 0 && !busy {
		return nil // an idle server costs nothing
	}
	next, hour := x.sequence+1, time.Now().Unix()/3600
	var others map[AccountName]int64
	mine := x.db.ks.accountUse("s", x.server)
	err := x.db.persist(func() error {
		return x.db.update(func(t *Txn) error {
			now := time.Now().UTC()
			b, err := t.tr.Get(mine).Get()
			if err != nil {
				return err
			}
			var before ServerStatus
			if b != nil {
				if err := json.Unmarshal(b, &before); err != nil {
					return err
				}
			}
			if limited {
				if others, err = t.otherClients(x.server, now); err != nil {
					return err
				}
			}
			if before.Sequence >= next {
				return nil // the last attempt has succeeded after all
			}
			for _, c := range changes {
				n := c.m.Name
				for i, v := range c.counts {
					if v -= c.m.reported[i]; v > 0 {
						b := binary.LittleEndian.AppendUint64(nil, uint64(v))
						t.tr.Add(x.db.ks.accountUse("a", n.User, n.Host, accountKinds[i]), b)
						t.tr.Add(x.db.ks.accountUse("u", hour, n.User, n.Host, accountKinds[i]), b)
					}
				}
				if key := x.db.ks.accountUse("c", x.server, n.User, n.Host); c.clients != c.m.told {
					if c.clients == 0 {
						t.clear(key)
					} else {
						t.set(key, tuple.Tuple{c.clients}.Pack())
					}
				}
			}
			if hour != x.pruned {
				old := fdb.KeyRange{Begin: prefixRange(x.db.ks.accountUse("u")).Begin, End: x.db.ks.accountUse("u", hour-accountHours)}
				t.tr.ClearRange(old)
			}
			if b, err = json.Marshal(ServerStatus{At: now, Sequence: next}); err != nil {
				return err
			}
			t.set(mine, b)
			return nil
		})
	})
	if err != nil {
		return err
	}
	x.sequence, x.pruned = next, hour
	for _, c := range changes {
		c.m.reported, c.m.told = c.counts, c.clients
	}
	if limited {
		for _, m := range list {
			m.others.Store(others[m.Name])
		}
	}
	return nil
}

// otherClients counts the clients of accounts on servers that are still there, except
// for one, and removes what servers have left behind.
func (t *Txn) otherClients(except string, now time.Time) (map[AccountName]int64, error) {
	ks, all := t.db.ks, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}
	view := t.tr.Snapshot()
	servers := view.GetRange(prefixRange(ks.accountUse("s")), all)
	clients := view.GetRange(prefixRange(ks.accountUse("c")), all)
	kvs, err := servers.GetSliceWithError()
	if err != nil {
		return nil, err
	}
	there := map[string]bool{}
	for _, kv := range kvs {
		k, err := tuple.Unpack(kv.Key[len(ks.accountUse("s")):])
		if err != nil {
			return nil, err
		}
		var s ServerStatus
		if err := json.Unmarshal(kv.Value, &s); err != nil {
			return nil, err
		}
		name := k[0].(string)
		if age := now.Sub(s.At); age < reportValid {
			there[name] = name != except
		} else if age > time.Hour && except != "" && name != except {
			t.clear(kv.Key)
			t.tr.ClearRange(prefixRange(ks.accountUse("c", name)))
		}
	}
	if kvs, err = clients.GetSliceWithError(); err != nil {
		return nil, err
	}
	out := map[AccountName]int64{}
	for _, kv := range kvs {
		k, err := tuple.Unpack(kv.Key[len(ks.accountUse("c")):])
		if err != nil {
			return nil, err
		}
		if !there[k[0].(string)] {
			continue
		}
		v, err := tuple.Unpack(kv.Value)
		if err != nil {
			return nil, err
		}
		out[AccountName{k[1].(string), k[2].(string)}] += v[0].(int64)
	}
	return out, nil
}

// forgetUnits removes what a dropped account has saved up, so that a new one of the same
// name starts like any other.
func (t *Txn) forgetUnits(n AccountName) { t.clear(t.db.ks.accountUse("b", n.User, n.Host)) }

// AccountReport is what there is to know about the use of an account.
type AccountReport struct {
	*Account
	Totals      []int64 // like UsageKinds without the storage
	Saved       int64   // request units, if there is a limit
	Connections int64
}

// AccountReports returns the reports of accounts, all or those with a name.
func (d *DB) AccountReports(only *AccountName) (out []AccountReport, err error) {
	err = d.update(func(t *Txn) error {
		out = nil
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		now, err := t.tr.GetReadVersion().Get()
		if err != nil {
			return err
		}
		clients, err := t.otherClients("", time.Now())
		if err != nil {
			return err
		}
		all, view := fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}, t.tr.Snapshot()
		totals, saved := fdb.KeyRange{}, fdb.KeyRange{}
		if totals, saved = prefixRange(d.ks.accountUse("a")), prefixRange(d.ks.accountUse("b")); only != nil {
			totals = prefixRange(d.ks.accountUse("a", only.User, only.Host))
			key := d.ks.accountUse("b", only.User, only.Host)
			saved = fdb.KeyRange{Begin: key, End: fdb.Key(append(slices.Clone(key), 0))}
		}
		ask, askSaved := view.GetRange(totals, all), view.GetRange(saved, all)
		used, savings := map[AccountName][]int64{}, map[AccountName][]byte{}
		kvs, err := ask.GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			k, err := tuple.Unpack(kv.Key[len(d.ks.accountUse("a")):])
			if err != nil {
				return err
			}
			n := AccountName{k[0].(string), k[1].(string)}
			if used[n] == nil {
				used[n] = make([]int64, len(UsageKinds))
			}
			setUsage(used[n], k[2].(string), kv.Value)
		}
		if kvs, err = askSaved.GetSliceWithError(); err != nil {
			return err
		}
		for _, kv := range kvs {
			k, err := tuple.Unpack(kv.Key[len(d.ks.accountUse("b")):])
			if err != nil {
				return err
			}
			savings[AccountName{k[0].(string), k[1].(string)}] = kv.Value
		}
		for _, a := range c.Accounts {
			if only != nil && a.Name != *only || a.IsRole() {
				continue
			}
			r := AccountReport{Account: a, Totals: used[a.Name], Connections: clients[a.Name]}
			if r.Totals == nil {
				r.Totals = make([]int64, len(UsageKinds))
			}
			r.Totals = r.Totals[:len(accountKinds)]
			if a.Limits.Units > 0 {
				r.Saved = readSavings(savings[a.Name], &a.Limits, now).saved / 1000
			}
			out = append(out, r)
		}
		return nil
	})
	slices.SortFunc(out, func(a, b AccountReport) int { return a.Name.compare(b.Name) })
	return out, err
}

// AccountHour is what an account has used in an hour that begins at Hour.
type AccountHour struct {
	Name   AccountName
	Hour   time.Time
	Counts []int64 // like UsageKinds without the storage
}

// AccountUsage returns the usage by hours, of all accounts or those with a name, also of
// dropped ones.
func (d *DB) AccountUsage(only *AccountName) (list []AccountHour, err error) {
	prefix := d.ks.accountUse("u")
	err = d.eachBelow(prefix, prefixRange(prefix), func(k tuple.Tuple, value []byte) error {
		hour, name := time.Unix(k[0].(int64)*3600, 0).UTC(), AccountName{k[1].(string), k[2].(string)}
		if only != nil && name != *only {
			return nil
		}
		if n := len(list); n == 0 || list[n-1].Name != name || !list[n-1].Hour.Equal(hour) {
			list = append(list, AccountHour{name, hour, make([]int64, len(UsageKinds))})
		}
		setUsage(list[len(list)-1].Counts, k[3].(string), value)
		return nil
	})
	for i := range list {
		list[i].Counts = list[i].Counts[:len(accountKinds)]
	}
	return list, err
}
