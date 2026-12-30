package store

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"math"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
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
	requests, read, rows, commits, written, waited atomic.Int64 // waited in nanoseconds
	// Statements is up to the caller.
	Statements atomic.Int64
}

// UsageKinds names the counters of an hour in the order of UsageHour.
var UsageKinds = []string{"units", "statements", "requests", "rows", "read", "commits", "written", "waited", "storage"}

// UsageHour is what a tenant has used in an hour that begins at Hour.
type UsageHour struct {
	Tenant int64
	Hour   time.Time
	Counts []int64 // like UsageKinds; units in thousandths, waited in milliseconds, storage is the largest size
}

// counts returns the counters like UsageKinds, but for the storage.
func (u *Usage) counts() []int64 {
	c := []int64{0, u.Statements.Load(), u.requests.Load(), u.rows.Load(), u.read.Load(), u.commits.Load(), u.written.Load(), u.waited.Load() / 1e6}
	c[0] = c[2]*1000/8 + c[4]*1000/(64<<10) + c[3]/3 + c[5]*1000 + c[6]*1000/1024
	return c
}

// units returns the request units used so far, in thousandths.
func (u *Usage) units() int64 { return u.counts()[0] }

// Work counts what the statements of a session do. Several goroutines may add to
// it.
type Work struct {
	Requests, Rows, Read atomic.Int64
	Locks                atomic.Int64 // time spent waiting for them, in nanoseconds
	Waits                atomic.Int64 // how often
	Waiting              atomic.Int64 // since when for one, in nanoseconds since 1970, or 0
}

func (t *Txn) countRequests(n int64) {
	if u := t.db.usage; u != nil {
		u.requests.Add(n)
	}
	if t.Work != nil {
		t.Work.Requests.Add(n)
	}
}

func (t *Txn) countRows(rows, size int64) {
	if u := t.db.usage; u != nil {
		u.rows.Add(rows)
		u.read.Add(size)
	}
	if t.Work != nil {
		t.Work.Rows.Add(rows)
		t.Work.Read.Add(size)
	}
}

// waits notes that t waits for a lock. The returned function ends that; waited tells
// whether the lock was not free.
func (t *Txn) waits() func(waited bool) {
	if t.Work == nil {
		return func(bool) {}
	}
	begin := time.Now()
	t.Work.Waiting.Store(begin.UnixNano())
	return func(waited bool) {
		if t.Work.Waiting.Store(0); waited {
			t.Work.Waits.Add(1)
			t.Work.Locks.Add(int64(time.Since(begin)))
		}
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

	reading sync.Mutex // for the rest
	known   *TenantReport
	read    time.Time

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
	most, peak := l.MostSaved()*1000, l.Burst()*1000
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
	from := prefixRange(prefix)
	if len(list) == 1 {
		key := d.ks.key("z", "b", list[0].ID)
		from = fdb.KeyRange{Begin: key, End: fdb.Key(append(slices.Clone(key), 0))}
	}
	err := d.update(func(t *Txn) error {
		clear(out)
		now, err := t.tr.GetReadVersion().Get()
		if err != nil {
			return err
		}
		kvs, err := t.tr.Snapshot().GetRange(from, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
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
		all := t.tr.Snapshot().GetEstimatedRangeSizeBytes(r)
		// The operator decides about snapshots.
		history, err := t.tr.Snapshot().GetEstimatedRangeSizeBytes(prefixRange(m.db.ks.histories())).Get()
		if err != nil {
			return err
		}
		n, err := all.Get()
		if err == nil {
			m.size.Store(max(n-history, 0))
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
					b := binary.LittleEndian.AppendUint64(nil, uint64(n))
					t.tr.Add(m.system.ks.usage(m.id, hour, UsageKinds[i]), b)
					t.tr.Add(m.system.ks.key("z", "a", m.id, UsageKinds[i]), b)
				}
			}
			if size := m.size.Load(); size > 0 {
				b := binary.LittleEndian.AppendUint64(nil, uint64(size))
				t.tr.Max(m.system.ks.usage(m.id, hour, "storage"), b)
				t.set(m.system.ks.key("z", "a", m.id, "storage"), b)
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

// EveryTenant stands for all tenants where the id of one is expected.
const EveryTenant = 0

// about is the range of keys below a prefix for one tenant or all.
func about(prefix fdb.Key, id int64) fdb.KeyRange {
	if id != EveryTenant {
		prefix = append(slices.Clone(prefix), tuple.Tuple{id}.Pack()...)
	}
	return prefixRange(prefix)
}

// TenantServers returns what servers have told lately, by tenant.
func (d *DB) TenantServers(id int64) (map[int64][]ServerStatus, error) {
	out := map[int64][]ServerStatus{}
	prefix := d.ks.key("z", "s")
	err := d.eachBelow(prefix, about(prefix, id), func(k tuple.Tuple, value []byte) error {
		s := ServerStatus{}
		if err := json.Unmarshal(value, &s); err != nil {
			return err
		}
		if time.Since(s.At) < reportValid {
			out[k[0].(int64)] = append(out[k[0].(int64)], s)
		}
		return nil
	})
	return out, err
}

// usageAtOnce is how many keys are read in one transaction.
const usageAtOnce = 50000

// eachBelow calls fn for the keys of a range in their order, without the prefix.
// There can be more of them than a transaction can read.
func (d *DB) eachBelow(prefix fdb.Key, r fdb.KeyRange, fn func(tuple.Tuple, []byte) error) error {
	for more := true; more; {
		var kvs []fdb.KeyValue
		if err := d.update(func(t *Txn) (err error) {
			kvs, err = t.tr.Snapshot().GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll, Limit: usageAtOnce}).GetSliceWithError()
			return err
		}); err != nil {
			return err
		}
		for _, kv := range kvs {
			k, err := tuple.Unpack(kv.Key[len(prefix):])
			if err != nil {
				return err
			}
			if err := fn(k, kv.Value); err != nil {
				return err
			}
		}
		if more = len(kvs) == usageAtOnce; more {
			r.Begin = fdb.Key(append(slices.Clone(kvs[len(kvs)-1].Key), 0))
		}
	}
	return nil
}

func setUsage(counts []int64, what string, value []byte) {
	if i := slices.Index(UsageKinds, what); i >= 0 && len(value) == 8 {
		counts[i] = int64(min(binary.LittleEndian.Uint64(value), math.MaxInt64))
	}
}

// TenantUsage returns the usage of one tenant or all, also of dropped ones,
// ordered by tenant and hour.
func (d *DB) TenantUsage(id int64) (list []UsageHour, err error) {
	prefix := d.ks.key("z", "u")
	err = d.eachBelow(prefix, about(prefix, id), func(k tuple.Tuple, value []byte) error {
		id, hour := k[0].(int64), time.Unix(k[1].(int64)*3600, 0).UTC()
		if n := len(list); n == 0 || list[n-1].Tenant != id || !list[n-1].Hour.Equal(hour) {
			list = append(list, UsageHour{id, hour, make([]int64, len(UsageKinds))})
		}
		setUsage(list[len(list)-1].Counts, k[2].(string), value)
		return nil
	})
	return list, err
}

// TenantTotals returns what tenants have used since they were created, like
// UsageKinds, but the storage is the present one.
func (d *DB) TenantTotals(id int64) (map[int64][]int64, error) {
	out := map[int64][]int64{}
	prefix := d.ks.key("z", "a")
	err := d.eachBelow(prefix, about(prefix, id), func(k tuple.Tuple, value []byte) error {
		id := k[0].(int64)
		if out[id] == nil {
			out[id] = make([]int64, len(UsageKinds))
		}
		setUsage(out[id], k[1].(string), value)
		return nil
	})
	return out, err
}

// TenantReport is what there is to know about a tenant now.
type TenantReport struct {
	*Tenant
	Totals      []int64 // see TenantTotals
	Saved       int64   // request units, if there is a limit
	Connections int
	Servers     int
}

// TenantReports returns the reports of one tenant or all, ordered by id.
func (d *DB) TenantReports(id int64) (out []TenantReport, err error) {
	var list []*Tenant
	if id == EveryTenant {
		if list, err = d.Tenants(); err != nil {
			return nil, err
		}
	} else if x, err := d.TenantByID(id); err != nil || x == nil {
		return nil, err
	} else {
		list = []*Tenant{x}
	}
	servers, err := d.TenantServers(id)
	if err != nil {
		return nil, err
	}
	totals, err := d.TenantTotals(id)
	if err != nil {
		return nil, err
	}
	savings, err := d.TenantSavings(list)
	if err != nil {
		return nil, err
	}
	for _, x := range list {
		r := TenantReport{Tenant: x, Totals: totals[x.ID], Saved: savings[x.ID], Servers: len(servers[x.ID])}
		if r.Totals == nil {
			r.Totals = make([]int64, len(UsageKinds))
		}
		for _, o := range servers[x.ID] {
			r.Connections += o.Connections
		}
		out = append(out, r)
	}
	return out, nil
}

// Own returns the operator's instance and the id of the tenant, for reading what
// is there about it and nothing else.
func (m *Meter) Own() (system *DB, id int64) { return m.system, m.id }

// Report returns the tenant's own report, which can be as old as reportEvery, or
// nil if it is not to be had.
func (m *Meter) Report() *TenantReport {
	m.reading.Lock()
	defer m.reading.Unlock()
	if m.known == nil || time.Since(m.read) > reportEvery {
		list, err := m.system.TenantReports(m.id)
		if err != nil || len(list) == 0 {
			return nil
		}
		m.known, m.read = &list[0], time.Now()
	}
	return m.known
}
