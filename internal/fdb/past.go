package fdb

import (
	"bytes"
	"encoding/binary"
	"slices"
	"sync"
	"sync/atomic"
	"time"
)

// Past lets a transaction read its version for longer than the five seconds for which
// FoundationDB has it. It needs a history, to which every commit adds the values that it
// replaces, at PastKey: the value of a key as of version v is that of the first entry
// after v, or the present one if there is none.
//
// The history is divided by time, so that old parts can go at once.
type Past struct {
	Base []byte // prefix of the keys
	// Covers tells whether the history has a key. Others are read as they are now, unless
	// it returns an error.
	Covers  func(suffix []byte) (bool, error)
	History func(part int64) []byte // prefix of a part of the history
	Handle  Database                // for more transactions
	// Check tells whether t has what is needed for a version, and returns a function that
	// does so for one key.
	Check func(t Transaction, version int64) (func(suffix []byte) error, error)
	// Closed is called when the transaction ends.
	Closed func(*Past)

	mu      sync.Mutex
	of      *transaction
	version FutureInt64
	asked   sync.Once
	from    int64 // the version, once known
	stage   *stage
	older   *stage            // the one before, from which somebody may still read
	steps   int               // how many there have been
	writes  map[string][]byte // by the transaction, nil: removed
	sorted  []string          // their keys, nil if not up to date
	over    bool
	begun   time.Time
	alone   atomic.Bool // see Detach
}

// stage is a transaction that reads for one of the past.
type stage struct {
	Transaction
	last  int64 // part of the history
	has   func(suffix []byte) error
	begun time.Time
	step  int // 1 for the first one
}

const (
	// PastLifetime is how many versions FoundationDB keeps, and so how much later than its
	// read version a transaction can commit.
	PastLifetime = 5_000_000
	// Freshness is for how long a transaction is certain not to be too old.
	Freshness = 3500 * time.Millisecond

	errTooOld   = 1007
	errTimedOut = 1031
	stampLength = 10
)

// For tests, to be changed before anything else happens.
var (
	// PastBits says how many versions a part of the history has: 2^26 are about a minute.
	PastBits = 26
	// EarlyPast has transactions read by means of the history at once.
	EarlyPast bool
)

// PastPart returns the part of the history for a transaction that reads a version.
func PastPart(version int64) int64 { return version >> PastBits }

// PastBegin returns the first version of a part.
func PastBegin(part int64) int64 { return part << PastBits }

// escaped returns a key such that others can follow it, in the same order as without.
func escaped(to, key []byte) []byte {
	for {
		i := bytes.IndexByte(key, 0)
		if i < 0 {
			return append(to, key...)
		}
		to = append(append(to, key[:i+1]...), 0xff)
		key = key[i+1:]
	}
}

// PastKey returns where a commit has the old value of a key, for SetPast.
func PastKey(prefix, suffix []byte) Key {
	k := make([]byte, 0, len(prefix)+len(suffix)+24)
	k = append(escaped(append(k, prefix...), suffix), 0)
	at := len(k)
	return binary.LittleEndian.AppendUint32(append(k, make([]byte, stampLength)...), uint32(at))
}

// PastKeyAt is where a commit with a versionstamp has it, for an ordinary write.
func PastKeyAt(prefix, suffix, stamp []byte) Key {
	k := PastKey(prefix, suffix)
	k = k[:len(k)-4]
	copy(k[len(k)-stampLength:], stamp)
	return k
}

// ParsePast is the reverse of both.
func ParsePast(k []byte) (suffix []byte, version int64) {
	for i := 0; i < len(k); i++ {
		if k[i] == 0 {
			if i++; i < len(k) && k[i] == 0xff {
				suffix = append(suffix, 0)
				continue
			}
			if len(k)-i >= 8 {
				version = int64(binary.BigEndian.Uint64(k[i:]))
			}
			return suffix, version
		}
		suffix = append(suffix, k[i])
	}
	return suffix, 0
}

// PastRange returns where a part of the history has the entries of a range of keys.
func PastRange(prefix, begin, end []byte) KeyRange {
	return KeyRange{Begin: Key(escaped(slices.Clone(prefix), begin)), End: Key(escaped(slices.Clone(prefix), end))}
}

// pastRange returns where a part of the history has the entries of a key after a version.
func pastRange(prefix, suffix []byte, version int64) (begin, end Key) {
	k := append(escaped(slices.Clone(prefix), suffix), 0)
	return binary.BigEndian.AppendUint64(slices.Clip(k), uint64(version+1)), append(slices.Clip(k), 0xff)
}

// KeepVersion makes t read its version for as long as it lasts, or not any more if p is nil.
func (t Transaction) KeepVersion(p *Past) {
	if t.past != nil {
		t.past.end()
		t.past = nil
	}
	if p != nil {
		p.of, p.begun = t.transaction, time.Now()
		t.past = p
	}
}

// Kept tells whether t is one that can last.
func (t Transaction) Kept() bool { return t.past != nil }

// Turned tells whether t reads by means of the history by now.
func (t Transaction) Turned() bool { return t.past != nil && t.past.turned() }

// started returns the version of the transaction. It is asked for only when somebody needs it,
// because that takes longer than all else that short transactions do for being kept. The
// transaction still knows it when it has become too old.
func (p *Past) started() FutureInt64 {
	p.asked.Do(func() { p.version = p.of.readVersion() })
	return p.version
}

// Version returns the version of the transaction.
func (p *Past) Version() (int64, error) { return p.started().Get() }

func gone(err error) bool {
	e, ok := err.(Error)
	return ok && (e.Code == errTooOld || e.Code == errTimedOut)
}

// passed tells whether an error means that a stage is over.
func passed(err error) bool {
	e, ok := err.(Error)
	return gone(err) || ok && e.Code == errCancelled
}

// Detach has a transaction that can last know its writes by itself. FoundationDB's client,
// which would need several times their size, has nothing to do with it any more, so it can
// neither commit nor notice conflicts. It goes on to read its version.
func (t Transaction) Detach() error {
	p := t.past
	if p.alone.Load() {
		return nil
	}
	v, err := p.Version()
	if err != nil {
		return err
	}
	t.side.Lock()
	t.version, t.versioned = v, true
	t.side.Unlock()
	p.alone.Store(true)
	t.end()
	return nil
}

// Detached tells whether that has happened.
func (t Transaction) Detached() bool { return t.past != nil && t.past.alone.Load() }

// detached is Detached.
func (t *transaction) detached() bool { return t.past != nil && t.past.alone.Load() }

// own returns what the transaction has written to a key.
func (p *Past) own(key Key) (v []byte, ok bool) {
	p.mu.Lock()
	v, ok = p.writes[string(key)]
	p.mu.Unlock()
	return v, ok
}

// Take makes writes those of a detached transaction, if it does not have any yet. Nobody
// may change them afterwards.
func (t Transaction) Take(writes map[string][]byte) bool {
	p := t.past
	p.mu.Lock()
	defer p.mu.Unlock()
	if len(p.writes) > 0 || len(t.over) > 0 {
		return false
	}
	p.writes, p.sorted = writes, nil
	return true
}

// note keeps a write of the transaction, to see it later.
func (p *Past) note(k string, v []byte) {
	p.mu.Lock()
	if p.writes == nil {
		p.writes = map[string][]byte{}
	}
	p.writes[k] = v
	p.sorted = nil
	p.mu.Unlock()
}

func (p *Past) end() {
	p.mu.Lock()
	over := p.over
	p.over = true
	for _, s := range []*stage{p.stage, p.older} {
		if s != nil {
			s.Cancel()
		}
	}
	p.stage, p.older = nil, nil
	p.mu.Unlock()
	if !over && p.Closed != nil {
		p.Closed(p)
	}
}

// turned tells whether the transaction has become one of the past.
func (p *Past) turned() bool {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.stage != nil || EarlyPast || p.alone.Load()
}

// now returns a stage that is not too old. bad is one that was.
func (p *Past) now(bad *stage) (*stage, error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.over {
		return nil, Error{Code: errCancelled}
	}
	if p.stage != nil && p.stage != bad && time.Since(p.stage.begun) < Freshness {
		return p.stage, nil
	}
	if p.stage == nil {
		v, err := p.Version()
		if err != nil {
			return nil, err
		}
		p.from = v
	}
	for try := 0; ; try++ {
		s, err := p.begin()
		if err == nil {
			if p.older != nil {
				p.older.Cancel()
			}
			p.steps++
			s.step = p.steps
			p.older, p.stage = p.stage, s
			return s, nil
		}
		if !gone(err) || try == 3 {
			return nil, err
		}
	}
}

func (p *Past) begin() (*stage, error) {
	t, err := p.Handle.CreateTransaction()
	if err != nil {
		return nil, err
	}
	t.versioned = true // it is known below
	begun := time.Now()
	var has func([]byte) error
	v, err := t.GetReadVersion().Get()
	if err == nil {
		has, err = p.Check(t, p.from)
	}
	if err != nil {
		t.Cancel()
		return nil, err
	}
	return &stage{Transaction: t, last: PastPart(v), has: has, begun: begun}, nil
}

// first returns the first part of the history that can have an entry after the version.
func (p *Past) first() int64 { return PastPart(p.from - PastLifetime) }

func (p *Past) covered(k []byte) (suffix []byte, ok bool, err error) {
	if !bytes.HasPrefix(k, p.Base) {
		return nil, false, nil
	}
	suffix = k[len(p.Base):]
	ok, err = p.Covers(suffix)
	return suffix, ok, err
}

// read is a value of the past that is on its way.
type read struct {
	stage   *stage
	history []*future[part]
	base    FutureByteSlice
}

func (p *Past) ask(key Key, how manner, bad *stage) (*read, error) {
	s, err := p.now(bad)
	if err != nil {
		return nil, err
	}
	r := &read{stage: s}
	suffix, ok, err := p.covered(key)
	if err != nil {
		return nil, err
	}
	if ok {
		if err := s.has(suffix); err != nil {
			return nil, err
		}
		for n := p.first(); n <= s.last; n++ {
			begin, end := pastRange(p.History(n), suffix, p.from)
			r.history = append(r.history, s.request(begin, end, RangeOptions{Limit: 1, Mode: StreamingModeExact}, max(how, loose), 1))
		}
	}
	r.base = s.read(key, max(how, loose))
	return r, nil
}

func (r *read) get() ([]byte, error) {
	for _, h := range r.history {
		x, err := h.Get()
		if err != nil {
			return nil, err
		}
		if len(x.kvs) > 0 {
			return oldValue(x.kvs[0].Value), nil
		}
	}
	return r.base.Get()
}

// get reads a key for t. The answer comes from FoundationDB's memory of the version, if
// it is not too late for that.
func (p *Past) get(t *transaction, key Key, how manner) FutureByteSlice {
	f := p.getAt(t, key, how)
	return computed(func() ([]byte, error) {
		v, _, err := f(0)
		return v, err
	})
}

// getAt is get for when it matters which stage has answered: 0 is the transaction itself.
// The function that it returns waits for an answer of at least a stage.
func (p *Past) getAt(t *transaction, key Key, how manner) func(least int) ([]byte, int, error) {
	var direct FutureByteSlice
	var old *read
	var err error
	if !p.turned() {
		direct = t.read(key, how)
	} else if v, own := p.own(key); own {
		return func(least int) ([]byte, int, error) { return v, least, nil }
	} else if !EarlyPast && p.alone.Load() && time.Since(p.begun) < Freshness {
		direct = t.read(key, once)
	} else {
		old, err = p.ask(key, how, nil)
	}
	return func(least int) ([]byte, int, error) {
		if direct != nil {
			v, e := direct.Get()
			if !gone(e) && !(passed(e) && p.alone.Load()) && (e != nil || least == 0) {
				return v, 0, e
			}
			if v, own := p.own(key); own {
				return v, least, nil
			}
			old, err = p.ask(key, how, nil)
		}
		for err == nil {
			if old.stage.step < least {
				old, err = p.ask(key, how, nil) // there is a later one
				continue
			}
			v, e := old.get()
			if !passed(e) {
				return v, old.stage.step, e
			}
			old, err = p.ask(key, how, old.stage)
		}
		return nil, 0, err
	}
}

// pastSource is what a stage has of a range: the present keys, or those of a part of the
// history.
type pastSource struct {
	history    bool
	prefix     int
	begin, end Key
	iteration  int
	next       *future[part]
	kvs        []KeyValue
	more       bool

	key   []byte // the next one, nil at the end
	value []byte // as stored
}

// pastMerge reads a range of the past.
type pastMerge struct {
	p          *Past
	how        manner
	stage      *stage
	begin, end Key
	covered    bool
	options    RangeOptions
	left       int // -1 for all
	sources    []*pastSource
	fresh      bool     // the sources have only been asked
	own        []string // written by the transaction itself
	kv         KeyValue
	step       int // the stage that kv is from, or that had nothing more
	err        error
}

func (p *Past) merge(begin, end Key, o RangeOptions, how manner) *pastMerge {
	_, covered, err := p.covered(begin)
	m := &pastMerge{p: p, how: max(how, loose), begin: begin, end: end, covered: covered, options: o, left: o.Limit, err: err}
	if err != nil {
		return m
	}
	if m.left == 0 {
		m.left = -1
	}
	if m.options.Mode = StreamingModeWantAll; m.left >= 0 {
		m.options.Mode = StreamingModeIterator
		m.options.Limit = 0
	}
	p.mu.Lock()
	if p.sorted == nil {
		for k := range p.writes {
			p.sorted = append(p.sorted, k)
		}
		slices.Sort(p.sorted)
	}
	i, _ := slices.BinarySearch(p.sorted, string(begin))
	j, _ := slices.BinarySearch(p.sorted, string(end))
	if m.own = p.sorted[i:max(i, j)]; o.Reverse {
		m.own = slices.Clone(m.own)
		slices.Reverse(m.own)
	}
	p.mu.Unlock()
	m.err = m.start(nil)
	return m
}

// start asks for what is left.
func (m *pastMerge) start(bad *stage) (err error) {
	if m.stage, err = m.p.now(bad); err != nil {
		return err
	}
	m.sources = []*pastSource{{begin: m.begin, end: m.end}}
	if m.covered {
		n := len(m.p.Base)
		if err := m.stage.has(m.begin[n:]); err != nil {
			return err
		}
		for i := m.p.first(); i <= m.stage.last; i++ {
			prefix := m.p.History(i)
			m.sources = append(m.sources, &pastSource{history: true, prefix: len(prefix),
				begin: escaped(slices.Clone(prefix), m.begin[n:]), end: escaped(slices.Clone(prefix), m.end[n:])})
		}
	}
	for _, s := range m.sources {
		m.ask(s)
	}
	m.fresh = true
	return nil
}

// first gets the first key of all sources. It is not needed before the first advance, so
// that several reads can be under way at once.
func (m *pastMerge) first() error {
	for m.fresh {
		m.fresh = false
		for _, s := range m.sources {
			if err := m.move(s); err != nil {
				if err = m.again(err); err != nil {
					return err
				}
				break
			}
		}
	}
	return nil
}

func (m *pastMerge) again(err error) error {
	if passed(err) {
		return m.start(m.stage)
	}
	return err
}

func (m *pastMerge) ask(s *pastSource) {
	s.iteration++
	s.next = m.stage.request(s.begin, s.end, m.options, m.how, s.iteration)
}

// entry returns the next one of a source without taking it, nil at the end.
func (m *pastMerge) entry(s *pastSource) (*KeyValue, error) {
	for len(s.kvs) == 0 {
		if s.next == nil {
			if !s.more {
				return nil, nil
			}
			m.ask(s)
		}
		x, err := s.next.Get()
		if err != nil {
			return nil, err
		}
		if s.kvs, s.more, s.next = x.kvs, x.more && len(x.kvs) > 0, nil; !s.more {
			continue
		}
		if last := s.kvs[len(s.kvs)-1].Key; m.options.Reverse {
			s.end = last
		} else {
			s.begin = after(last)
		}
		if m.left < 0 {
			m.ask(s)
		}
	}
	return &s.kvs[0], nil
}

// move moves a source to its next key. In the history, that is one with an entry after
// the version, of which the first counts.
func (m *pastMerge) move(s *pastSource) error {
	s.key, s.value = nil, nil
	for {
		e, err := m.entry(s)
		if err != nil {
			return err
		}
		if !s.history {
			if e != nil {
				s.key, s.value, s.kvs = e.Key, e.Value, s.kvs[1:]
			}
			return nil
		}
		if e == nil {
			return nil
		}
		suffix, version := ParsePast(e.Key[s.prefix:])
		if s.key != nil && !bytes.Equal(suffix, s.key[len(m.p.Base):]) {
			return nil
		}
		if version > m.p.from && (s.key == nil || m.options.Reverse) {
			s.key, s.value = join(m.p.Base, suffix), e.Value
		}
		s.kvs = s.kvs[1:]
	}
}

// before tells whether a comes before b in the order of the read.
func (m *pastMerge) before(a, b []byte) bool {
	return (bytes.Compare(a, b) < 0) != m.options.Reverse && !bytes.Equal(a, b)
}

// advance gets the next key into kv or an error into err, and returns false at the end.
func (m *pastMerge) advance() bool {
	for m.err == nil && m.left != 0 {
		if m.err = m.first(); m.err != nil {
			break
		}
		m.step = m.stage.step // there can be another one below
		var key, value []byte
		found, own := false, false
		if len(m.own) > 0 {
			key, found, own = []byte(m.own[0]), true, true
		}
		for _, s := range m.sources {
			if s.key != nil && (!found || m.before(s.key, key)) {
				key, found, own = s.key, true, false
			}
		}
		if !found {
			return false
		}
		if len(m.own) > 0 && m.own[0] == string(key) {
			own = true
			m.own = m.own[1:]
			m.p.mu.Lock()
			value = m.p.writes[string(key)]
			m.p.mu.Unlock()
		}
		if !own {
			for _, s := range m.sources[1:] { // the oldest entry counts
				if s.key != nil && bytes.Equal(s.key, key) {
					value, own = oldValue(s.value), true
					break
				}
			}
		}
		if base := m.sources[0]; !own && base.key != nil && bytes.Equal(base.key, key) {
			value = base.value
		}
		if m.options.Reverse { // to go on from here, if the stage ends
			m.end = key
		} else {
			m.begin = after(key)
		}
		for _, s := range m.sources {
			if s.key != nil && bytes.Equal(s.key, key) {
				if err := m.move(s); err != nil {
					if m.err = m.again(err); m.err != nil {
						return true
					}
					break
				}
			}
		}
		if value != nil {
			m.kv = KeyValue{Key: key, Value: value}
			m.left = max(m.left-1, -1)
			return true
		}
	}
	return m.err != nil
}
