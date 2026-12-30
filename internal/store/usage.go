package store

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"math"
	"sync"
	"sync/atomic"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"
)

// Usage counts what a tenant's statements ask of FoundationDB. A request unit
// sums that up. It is worth
//
//	8 read requests, or
//	64 KiB read, or
//	3000 rows read, which stands for the work of the processor, or
//	1 transaction that writes, or
//	1 KiB written, with keys and indexes.
//
// These are the proportions that CockroachDB and TiDB use too.
type Usage struct {
	requests, read, rows, commits, written atomic.Int64
	// Statements is up to the caller.
	Statements atomic.Int64
}

// UsageKinds names the counters of an hour in the order of UsageHour.
var UsageKinds = []string{"units", "statements", "requests", "rows", "read", "commits", "written", "storage"}

// UsageHour is what a tenant has used in an hour that begins at Hour.
type UsageHour struct {
	Tenant int64
	Hour   time.Time
	Counts []int64 // like UsageKinds; units in thousandths, storage is the largest size
}

// counts returns the counters like UsageKinds, but for the storage.
func (u *Usage) counts() []int64 {
	c := []int64{0, u.Statements.Load(), u.requests.Load(), u.rows.Load(), u.read.Load(), u.commits.Load(), u.written.Load()}
	c[0] = c[2]*1000/8 + c[4]*1000/(64<<10) + c[3]/3 + c[5]*1000 + c[6]*1000/1024
	return c
}

// units returns the request units used so far, in thousandths.
func (u *Usage) units() int64 { return u.counts()[0] }

func (d *DB) countRequests(n int64) {
	if d.usage != nil {
		d.usage.requests.Add(n)
	}
}

func (d *DB) countRows(rows, size int64) {
	if d.usage != nil {
		d.usage.rows.Add(rows)
		d.usage.read.Add(size)
	}
}

// ServerStatus is what a server tells about a tenant.
type ServerStatus struct {
	Connections int       `json:"connections"`
	At          time.Time `json:"at"`
	Sequence    int64     `json:"sequence"` // of the last report that was added up
}

const (
	reportEvery = 5 * time.Second
	reportValid = 3 * reportEvery
	sizeEvery   = 30 * time.Second
	// grantFor is for how long units from the store should last. It is longer
	// than the time between two calls of Tick.
	grantFor = 250 * time.Millisecond
	// slot is how finely units are given to statements when there are few.
	slot = 10 * time.Millisecond
	// versionsPerSecond is how fast FoundationDB's read version grows. It serves
	// as a clock that all servers share.
	versionsPerSecond = 1_000_000
)

// Meter adds up the usage of a tenant on this server and applies its limits.
type Meter struct {
	db     *DB // of the tenant
	system *DB // where the list is
	id     int64
	server string

	limits  atomic.Pointer[TenantLimits]
	granted atomic.Pointer[grant]
	others  atomic.Int64 // connections to other servers
	size    atomic.Int64

	mu       sync.Mutex // for the rest
	reported []int64
	sequence int64
	told     int // connections in the last report
	sized    time.Time
	last     time.Time
	before   int64 // units at the last grant
	since    time.Time
	rate     float64 // units per second lately, in thousandths

	// Hungry gets something when a statement has to wait although the tenant has
	// units, only not on this server. Tick is to be called then.
	Hungry chan struct{}

	admission sync.Mutex // for the rest
	slot      int64      // the current one
	ahead     int64      // what statements that were let in during it will take
}

// grant is how many units a server may use, in thousandths since its start.
type grant struct {
	total  int64
	scarce bool // the tenant has no more
	// The last part of a scarce total may be used little by little, so that
	// statements do not wait for long and then start all at once.
	part  int64
	begin time.Time
}

func (g *grant) at(now time.Time) int64 {
	if left := grantFor - now.Sub(g.begin); g.part > 0 && left > 0 {
		return g.total - int64(float64(g.part)*float64(left)/float64(grantFor))
	}
	return g.total
}

// NewMeter returns the meter for the tenant that db belongs to. server is unique.
func (d *DB) NewMeter(db *DB, id int64, server string) *Meter {
	m := &Meter{db: db, system: d, id: id, server: server, reported: make([]int64, len(UsageKinds)-1), Hungry: make(chan struct{}, 1)}
	m.limits.Store(&TenantLimits{})
	m.granted.Store(&grant{})
	return m
}

// SetLimits changes the limits.
func (m *Meter) SetLimits(l TenantLimits) {
	if m.limits.Load().Units == 0 && l.Units > 0 {
		m.mu.Lock()
		defer m.mu.Unlock()
		m.before, m.since = m.db.usage.units(), time.Now()
		m.granted.Store(&grant{total: m.before}) // what was used before is free
	}
	m.limits.Store(&l)
}

// MayConnect tells whether a client may connect besides so many on this server.
func (m *Meter) MayConnect(here int) bool {
	l := m.limits.Load().Connections
	return l == 0 || here+int(m.others.Load()) < l
}

// Full reports whether the tenant has more data than it may.
func (m *Meter) Full() bool {
	l := m.limits.Load().Storage
	return l > 0 && m.size.Load() > l
}

// Admit reports whether a statement may begin. If not, ask again soon.
func (m *Meter) Admit() bool {
	if m.limits.Load().Units == 0 {
		return true
	}
	g, used := m.granted.Load(), m.db.usage.units()
	if !g.scarce {
		if used < g.total {
			return true
		}
		select {
		case m.Hungry <- struct{}{}:
		default: // it is known
		}
		return false
	}
	// What a statement takes is counted while it runs. Until then it is taken for
	// an average one, or else all that wait would start together.
	now := time.Now()
	m.admission.Lock()
	defer m.admission.Unlock()
	if n := now.UnixNano() / int64(slot); n != m.slot {
		m.slot, m.ahead = n, 0
	}
	if used+m.ahead >= g.at(now) {
		return false
	}
	m.ahead += used / max(m.db.usage.Statements.Load(), 1)
	return true
}

// Tick does what is due; connections is how many clients there are. It is to be
// called at least every 200 milliseconds, and when Hungry says so.
func (m *Meter) Tick(connections int, last bool) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	if l := m.limits.Load(); l.Units > 0 && !last {
		if err := m.earn(l); err != nil {
			return err
		}
	}
	now := time.Now()
	if now.Sub(m.last) < reportEvery && !last {
		return nil
	}
	m.last = now
	busy := m.db.usage.units() != m.reported[0]
	if (busy || m.sized.IsZero() || m.Full()) && now.Sub(m.sized) > sizeEvery && !last {
		if err := m.measure(); err != nil {
			return err
		}
		m.sized = now
	}
	if !busy && connections == 0 && m.told == 0 {
		return nil // an idle tenant costs nothing
	}
	return m.report(connections)
}

// savings are the units a tenant has not used yet, in the store that all servers
// share. Both numbers are thousandths and grow with time: saved by what the
// tenant earns, and burst by what it may use at most.
type savings struct {
	saved, burst int64
	version      int64 // when it was written; FoundationDB's version is the clock
}

func readSavings(b []byte, l *TenantLimits, now int64) savings {
	most, peak := l.savings()*1000, l.Burst()*1000
	if len(b) != 24 { // a new tenant can burst right away
		return savings{most, peak, now}
	}
	s := savings{int64(binary.LittleEndian.Uint64(b)), int64(binary.LittleEndian.Uint64(b[8:])), int64(binary.LittleEndian.Uint64(b[16:]))}
	seconds := float64(max(now-s.version, 0)) / versionsPerSecond
	return savings{
		int64(min(float64(most), float64(s.saved)+float64(l.Units*1000)*seconds)),
		int64(min(float64(peak), float64(s.burst)+float64(peak)*seconds)), now,
	}
}

func (s savings) bytes() []byte {
	b := binary.LittleEndian.AppendUint64(nil, uint64(s.saved))
	b = binary.LittleEndian.AppendUint64(b, uint64(s.burst))
	return binary.LittleEndian.AppendUint64(b, uint64(s.version))
}

// earn gets units for the time until the next call, and some more.
func (m *Meter) earn(l *TenantLimits) error {
	used, now := m.db.usage.units(), time.Now()
	if passed := now.Sub(m.since).Seconds(); passed > 0.05 {
		m.rate = (m.rate + float64(used-m.before)/min(passed, 1)) / 2
		m.before, m.since = used, now
	}
	old := m.granted.Load()
	// A server without work keeps enough for the start of a burst.
	enough := max(int64(2*m.rate*grantFor.Seconds()), l.Burst()*1000/8)
	want := used + enough - old.total
	if want <= 0 {
		if old.scarce {
			m.granted.Store(&grant{total: old.total})
		}
		return nil
	}
	key := m.system.ks.key("z", "b", m.id)
	got := int64(0)
	err := m.system.update(func(t *Txn) error {
		version, err := t.tr.GetReadVersion().Get()
		if err != nil {
			return err
		}
		b, err := t.tr.Get(key).Get()
		if err != nil {
			return err
		}
		s := readSavings(b, l, version)
		got = max(min(want, s.saved, s.burst), 0)
		s.saved -= got
		s.burst -= got
		t.set(key, s.bytes())
		return nil
	})
	if err != nil {
		return err
	}
	g := &grant{total: old.total + got, scarce: got < want, begin: time.Now()}
	if g.scarce {
		g.part = min(got+old.total-old.at(g.begin), g.total-min(used, g.total))
	}
	m.granted.Store(g)
	return nil
}

// TenantSavings returns the units that tenants with a limit have saved up.
func (d *DB) TenantSavings(list []*Tenant) (map[int64]int64, error) {
	out := map[int64]int64{}
	prefix := d.ks.key("z", "b")
	err := d.update(func(t *Txn) error {
		clear(out)
		now, err := t.tr.GetReadVersion().Get()
		if err != nil {
			return err
		}
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		stored := map[int64][]byte{}
		for _, kv := range kvs {
			k, err := tuple.Unpack(kv.Key[len(prefix):])
			if err != nil {
				return err
			}
			stored[k[0].(int64)] = kv.Value
		}
		for _, x := range list {
			if x.Limits.Units > 0 {
				out[x.ID] = readSavings(stored[x.ID], &x.Limits, now).saved / 1000
			}
		}
		return nil
	})
	return out, err
}

// measure estimates how much the tenant stores.
func (m *Meter) measure() error {
	r := prefixRange(tuple.Tuple{string(m.db.ks)}.Pack())
	return m.db.update(func(t *Txn) error {
		n, err := t.tr.Snapshot().GetEstimatedRangeSizeBytes(r).Get()
		if err == nil {
			m.size.Store(n)
		}
		return err
	})
}

func (k keyspace) usage(id int64, hour int64, what string) fdb.Key {
	return k.key("z", "u", id, hour, what)
}

// report adds up what was used since the last time and learns about the
// connections to other servers.
func (m *Meter) report(connections int) error {
	counts := m.db.usage.counts()
	mine := m.system.ks.key("z", "s", m.id, m.server)
	all := prefixRange(m.system.ks.key("z", "s", m.id))
	next := m.sequence + 1
	others := 0
	err := m.system.persist(func() error {
		return m.system.update(func(t *Txn) error {
			// The clock of the cluster decides about the hour only as far as
			// the server's is right, which is good enough.
			now := time.Now().UTC()
			kvs, err := t.tr.Snapshot().GetRange(all, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			if err != nil {
				return err
			}
			others = 0
			done := false
			for _, kv := range kvs {
				s := ServerStatus{}
				if err := json.Unmarshal(kv.Value, &s); err != nil {
					return err
				}
				switch {
				case bytes.Equal(kv.Key, mine):
					done = s.Sequence >= next
				case now.Sub(s.At) > time.Hour:
					t.clear(kv.Key)
				case now.Sub(s.At) < reportValid:
					others += s.Connections
				}
			}
			if done {
				return nil // the last attempt has succeeded after all
			}
			hour := now.Unix() / 3600
			for i, n := range counts {
				if n -= m.reported[i]; n > 0 {
					t.tr.Add(m.system.ks.usage(m.id, hour, UsageKinds[i]), binary.LittleEndian.AppendUint64(nil, uint64(n)))
				}
			}
			if size := m.size.Load(); size > 0 {
				t.tr.Max(m.system.ks.usage(m.id, hour, "storage"), binary.LittleEndian.AppendUint64(nil, uint64(size)))
			}
			b, err := json.Marshal(ServerStatus{connections, now, next})
			if err != nil {
				return err
			}
			t.set(mine, b)
			return nil
		})
	})
	if err == nil {
		m.reported, m.sequence, m.told = counts, next, connections
		m.others.Store(int64(others))
	}
	return err
}

// TenantServers returns what servers have told lately, by tenant.
func (d *DB) TenantServers() (map[int64][]ServerStatus, error) {
	out := map[int64][]ServerStatus{}
	prefix := d.ks.key("z", "s")
	err := d.update(func(t *Txn) error {
		clear(out)
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			k, err := tuple.Unpack(kv.Key[len(prefix):])
			if err != nil {
				return err
			}
			s := ServerStatus{}
			if err := json.Unmarshal(kv.Value, &s); err != nil {
				return err
			}
			if time.Since(s.At) < reportValid {
				out[k[0].(int64)] = append(out[k[0].(int64)], s)
			}
		}
		return nil
	})
	return out, err
}

// TenantUsage returns the usage of all tenants, also of dropped ones, ordered by
// tenant and hour.
func (d *DB) TenantUsage() (list []UsageHour, err error) {
	prefix := d.ks.key("z", "u")
	err = d.update(func(t *Txn) error {
		list = nil
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			k, err := tuple.Unpack(kv.Key[len(prefix):])
			if err != nil {
				return err
			}
			id, hour := k[0].(int64), time.Unix(k[1].(int64)*3600, 0).UTC()
			if n := len(list); n == 0 || list[n-1].Tenant != id || !list[n-1].Hour.Equal(hour) {
				list = append(list, UsageHour{id, hour, make([]int64, len(UsageKinds))})
			}
			for i, what := range UsageKinds {
				if what == k[2].(string) && len(kv.Value) == 8 {
					list[len(list)-1].Counts[i] = int64(min(binary.LittleEndian.Uint64(kv.Value), math.MaxInt64))
				}
			}
		}
		return nil
	})
	return list, err
}
