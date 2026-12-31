package store

import (
	"encoding/binary"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

const (
	// grantFor is for how long units from the store should last. It is longer
	// than the time between two calls of Tick.
	grantFor = 250 * time.Millisecond
	// slot is how finely units are given to statements when there are few.
	slot = 10 * time.Millisecond
	// versionsPerSecond is how fast FoundationDB's read version grows. It serves
	// as a clock that all servers share.
	versionsPerSecond = 1_000_000
)

// Allowance holds back the statements of a tenant or an account that has used all its
// request units. All servers take these from what is saved up in the store.
type Allowance struct {
	system *DB // where the savings are
	key    fdb.Key
	usage  *Usage

	limits  atomic.Pointer[TenantLimits]
	granted atomic.Pointer[grant]

	short atomic.Bool // somebody has waited since this was reset

	earning sync.Mutex // for the rest
	before  int64      // units at the last grant
	since   time.Time
	rate    float64 // units per second lately, in thousandths

	// Hungry gets something when a statement has to wait although there are units, only
	// not on this server. Tick is to be called then.
	Hungry chan struct{}

	admission sync.Mutex // for the rest
	slot      int64      // the current one
	ahead     int64      // what statements that were let in during it will take
}

func (m *Allowance) init(system *DB, key fdb.Key, u *Usage, hungry chan struct{}) {
	m.system, m.key, m.usage, m.Hungry = system, key, u, hungry
	m.limits.Store(&TenantLimits{})
	m.granted.Store(&grant{})
}

// SetLimits changes the limits.
func (m *Allowance) SetLimits(l TenantLimits) {
	if *m.limits.Load() == l {
		return
	}
	m.earning.Lock()
	defer m.earning.Unlock()
	if m.limits.Load().Units == 0 && l.Units > 0 {
		m.before, m.since = m.usage.units(), time.Now()
		m.granted.Store(&grant{total: m.before}) // what was used before is free
	}
	m.limits.Store(&l)
}

// Limits returns the limits.
func (m *Allowance) Limits() TenantLimits { return *m.limits.Load() }

// grant is how many units a server may use, in thousandths since its start.
type grant struct {
	total  int64
	scarce bool // there are no more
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

// Admit reports whether a statement may begin. If not, ask again soon.
func (m *Allowance) Admit() bool {
	if m.limits.Load().Units == 0 {
		return true
	}
	g, used := m.granted.Load(), m.usage.units()
	if !g.scarce {
		if used < g.total {
			return true
		}
		select {
		case m.Hungry <- struct{}{}:
		default: // it is known
		}
		m.short.Store(true)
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
		m.short.Store(true)
		return false
	}
	m.ahead += used / max(m.usage.Statements.Load(), 1)
	return true
}

// savings are the units that have not been used yet, in the store that all servers
// share. Both numbers are thousandths and grow with time: saved by what the
// owner earns, and burst by what it may use at most.
type savings struct {
	saved, burst int64
	version      int64 // when it was written; FoundationDB's version is the clock
}

func readSavings(b []byte, l *TenantLimits, now int64) savings {
	most, peak := l.MostSaved()*1000, l.Burst()*1000
	if len(b) != 24 { // a new one can burst right away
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
func (m *Allowance) earn() error {
	l := m.limits.Load()
	if l.Units == 0 {
		return nil
	}
	m.earning.Lock()
	defer m.earning.Unlock()
	used, now := m.usage.units(), time.Now()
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
	got := int64(0)
	err := m.system.update(func(t *Txn) error {
		version, err := t.tr.GetReadVersion().Get()
		if err != nil {
			return err
		}
		b, err := t.tr.Get(m.key).Get()
		if err != nil {
			return err
		}
		s := readSavings(b, l, version)
		got = max(min(want, s.saved, s.burst), 0)
		s.saved -= got
		s.burst -= got
		t.set(m.key, s.bytes())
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

// Spent reports whether a statement under way has used more than there is. It is a hint
// to go slower, and unlike Admit it reserves nothing.
func (m *Allowance) Spent() bool {
	if m.limits.Load().Units == 0 {
		return false
	}
	g := m.granted.Load()
	if m.usage.units() < g.at(time.Now()) {
		return false
	}
	m.short.Store(true)
	if !g.scarce {
		select {
		case m.Hungry <- struct{}{}:
		default:
		}
	}
	return true
}
