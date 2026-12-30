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
	grantEvery  = 250 * time.Millisecond
	// unitsBurst is for how many seconds a tenant can save up units.
	unitsBurst = 5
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
	granted atomic.Int64 // units, in thousandths, since the start of the server
	others  atomic.Int64 // connections to other servers
	size    atomic.Int64

	mu       sync.Mutex // for the rest
	reported []int64
	sequence int64
	told     int // connections in the last report
	sized    time.Time
	last     time.Time
	before   int64 // units at the last grant
	rate     float64
}

// NewMeter returns the meter for the tenant that db belongs to. server is unique.
func (d *DB) NewMeter(db *DB, id int64, server string) *Meter {
	m := &Meter{db: db, system: d, id: id, server: server, reported: make([]int64, len(UsageKinds)-1)}
	m.limits.Store(&TenantLimits{})
	return m
}

// SetLimits changes the limits.
func (m *Meter) SetLimits(l TenantLimits) {
	if old := m.limits.Swap(&l); old.Units == 0 && l.Units > 0 {
		m.granted.Store(m.db.usage.units()) // what was used before is free
	}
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

// Exhausted reports whether the next statement has to wait.
func (m *Meter) Exhausted() bool {
	return m.limits.Load().Units > 0 && m.db.usage.units() >= m.granted.Load()
}

// Tick does what is due; connections is how many clients there are. It is to be
// called at least every 250 milliseconds.
func (m *Meter) Tick(connections int, last bool) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	if l := m.limits.Load(); l.Units > 0 && !last {
		if err := m.grant(l.Units); err != nil {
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

// grant gets units for the time until the next one from the store that all
// servers share, and some more.
func (m *Meter) grant(limit int64) error {
	used := m.db.usage.units()
	m.rate = (m.rate + float64(used-m.before)) / 2
	m.before = used
	per := limit * 1000 * int64(grantEvery) / int64(time.Second)
	want := used + max(int64(2*m.rate), per/4) - m.granted.Load()
	if want <= 0 {
		return nil
	}
	key := m.system.ks.key("z", "b", m.id)
	got := int64(0)
	err := m.system.update(func(t *Txn) error {
		now, err := t.tr.GetReadVersion().Get()
		if err != nil {
			return err
		}
		b, err := t.tr.Get(key).Get()
		if err != nil {
			return err
		}
		full := limit * 1000 * unitsBurst
		have := full
		if len(b) == 16 {
			since := now - int64(binary.LittleEndian.Uint64(b[8:]))
			have = min(full, int64(binary.LittleEndian.Uint64(b))+int64(float64(limit*1000)*float64(max(since, 0))/versionsPerSecond))
		}
		got = min(want, max(have, 0))
		t.set(key, binary.LittleEndian.AppendUint64(binary.LittleEndian.AppendUint64(nil, uint64(have-got)), uint64(now)))
		return nil
	})
	if err == nil {
		m.granted.Add(got)
	}
	return err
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
