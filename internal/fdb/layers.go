package fdb

import (
	"bytes"
	"encoding/binary"
	"slices"
	"sync/atomic"
)

// Layers let a transaction see the keys of another prefix as they were at some
// point below its own ones. What it writes goes to its own prefix. A key is looked
// for in this order:
//
//   - Own and the key,
//   - Gone and the key, whose presence tells that it was removed,
//   - History(n) and the key for each epoch n from Epoch to the newest one: it has
//     the value from before the first change during that epoch, see OldValue,
//   - Base and the key.
//
// That is about keys that Covers says yes to. Others are only the own ones.
type Layers struct {
	Own, Gone, Base []byte
	History         func(epoch int64) []byte
	Epoch           int64
	// Covers gets a key without its prefix, or where a range of them begins. sums
	// tells that the value is the sum of the numbers in all layers.
	Covers func(suffix []byte) (covered, sums bool)
	// Record is a key from whose value Newest learns the newest epoch. It returns
	// an error if the history from Epoch on is not there any more.
	Record Key
	Newest func(record []byte) (int64, error)

	known atomic.Pointer[record]
}

type record struct {
	value  []byte
	newest int64
	err    error
}

func (l *Layers) newest(value []byte) (int64, error) {
	r := l.known.Load()
	if r == nil || !bytes.Equal(r.value, value) {
		r = &record{value: value}
		r.newest, r.err = l.Newest(value)
		l.known.Store(r)
	}
	return r.newest, r.err
}

// under is what a transaction knows about its layers.
type under struct {
	*Layers
	record FutureByteSlice // as of the version that the transaction reads
}

// SetLayers has t use the layers. It is to be called before the first read and
// again after OnError. l may be nil.
func (t Transaction) SetLayers(l *Layers) {
	if l == nil {
		return
	}
	t.under = nil
	t.under = &under{l, t.get(l.Record, true)}
}

// OldValue returns what a history stores for a value, nil if there was none.
func OldValue(v []byte) []byte {
	switch {
	case v == nil:
		return []byte{}
	case len(v) == 0 || v[0] == 0:
		return append([]byte{0}, v...)
	}
	return v
}

// oldValue is its reverse.
func oldValue(v []byte) []byte {
	switch {
	case len(v) == 0:
		return nil
	case v[0] == 0:
		return v[1:]
	}
	return v
}

func join(a, b []byte) Key {
	k := make([]byte, 0, len(a)+len(b)+1)
	return append(append(k, a...), b...)
}

// suffix returns the key without the prefix if layers cover it.
func (t *transaction) suffix(key []byte) (suffix []byte, sums, covered bool) {
	if t.under == nil || !bytes.HasPrefix(key, t.under.Own) {
		return nil, false, false
	}
	suffix = key[len(t.under.Own):]
	covered, sums = t.under.Covers(suffix)
	return suffix, sums, covered
}

// below returns the prefixes to read below the own ones.
func (t *transaction) below() ([][]byte, error) {
	b, err := t.under.record.Get()
	if err != nil {
		return nil, err
	}
	newest, err := t.under.newest(b)
	if err != nil {
		return nil, err
	}
	var out [][]byte
	for n := t.under.Epoch; n <= newest; n++ {
		out = append(out, t.under.History(n))
	}
	return append(out, t.under.Base), nil
}

func computed[T any](fn func() (T, error)) *future[T] { return &future[T]{compute: fn} }

func failed[T any](err error) *future[T] {
	return computed(func() (v T, _ error) { return v, err })
}

// layered reads a key that layers cover.
func (t *transaction) layered(suffix []byte, sums, snapshot bool) FutureByteSlice {
	below, err := t.below()
	if err != nil {
		return failed[[]byte](err)
	}
	reads := []FutureByteSlice{t.read(join(t.under.Own, suffix), snapshot), t.read(join(t.under.Gone, suffix), true)}
	for _, p := range below {
		reads = append(reads, t.read(join(p, suffix), true))
	}
	return computed(func() ([]byte, error) {
		values := make([][]byte, len(reads))
		for i, f := range reads {
			var err error
			if values[i], err = f.Get(); err != nil {
				return nil, err
			}
			if i == 0 && values[0] != nil && !sums {
				break
			}
		}
		return resolve(values, sums), nil
	})
}

// resolve returns the value of a key from those in the layers: the own one, the
// mark that it was removed, those in the history, and the one in the base.
func resolve(values [][]byte, sums bool) []byte {
	own, gone, below := values[0], values[1], values[2:]
	if sums {
		if gone != nil {
			below = nil
		}
		total, found := uint64(0), false
		for _, v := range append([][]byte{own}, below...) {
			if len(v) == 8 {
				total, found = total+binary.LittleEndian.Uint64(v), true
			}
		}
		if !found {
			return nil
		}
		return binary.LittleEndian.AppendUint64(nil, total)
	}
	if own != nil || gone != nil {
		return own
	}
	last := len(below) - 1
	for _, v := range below[:last] {
		if v != nil {
			return oldValue(v)
		}
	}
	return below[last]
}

// noteSet and noteClear keep the marks of removed keys right.
func (t *transaction) noteSet(key Key) {
	if suffix, sums, covered := t.suffix(key); sums {
		t.set(join(t.under.Gone, suffix), nil)
	} else if covered {
		t.clear(join(t.under.Gone, suffix))
	}
}

func (t *transaction) noteClear(key Key) {
	if suffix, _, covered := t.suffix(key); covered {
		t.set(join(t.under.Gone, suffix), nil)
	}
}

// source is what a layer has of a range.
type source struct {
	prefix     int
	begin, end Key
	snapshot   bool
	iteration  int
	next       *future[part]
	kvs        []KeyValue
	more       bool
}

// merged reads a range from all layers.
type merged struct {
	t       *transaction
	own     []byte
	sums    bool
	options RangeOptions
	sources []*source
	values  [][]byte
	left    int // how many keys to return, -1 for all
	kv      KeyValue
	err     error
}

// merge starts to read a range that layers cover, or returns nil for others.
func (t *transaction) merge(begin, end Key, o RangeOptions, snapshot bool) *merged {
	from, sums, covered := t.suffix(begin)
	if !covered {
		return nil
	}
	m := &merged{t: t, own: t.under.Own, sums: sums, options: o, left: o.Limit}
	if o.Limit == 0 {
		m.left = -1
	}
	to := end[len(m.own):]
	below, err := t.below()
	if err != nil {
		m.err = err
		return m
	}
	for i, p := range append([][]byte{m.own, t.under.Gone}, below...) {
		s := &source{prefix: len(p), begin: join(p, from), end: join(p, to), snapshot: snapshot || i > 0}
		m.sources = append(m.sources, s)
		m.ask(s)
	}
	m.values = make([][]byte, len(m.sources))
	return m
}

func (m *merged) ask(s *source) {
	s.iteration++
	s.next = m.t.request(s.begin, s.end, m.options, s.snapshot, s.iteration)
}

// first returns the next key of a source, nil if there is none.
func (m *merged) first(s *source) (*KeyValue, error) {
	for len(s.kvs) == 0 {
		if s.next == nil {
			if !s.more {
				return nil, nil
			}
			m.ask(s)
		}
		p, err := s.next.Get()
		if err != nil {
			return nil, err
		}
		s.kvs, s.more, s.next = p.kvs, p.more && len(p.kvs) > 0, nil
		if !s.more {
			continue
		}
		if last := s.kvs[len(s.kvs)-1].Key; m.options.Reverse {
			s.end = last
		} else {
			s.begin = after(last)
		}
		if m.left < 0 {
			m.ask(s) // it will be needed
		}
	}
	return &s.kvs[0], nil
}

// advance gets the next key into kv or an error into err, and returns false at the
// end.
func (m *merged) advance() bool {
	for m.err == nil && m.left != 0 {
		var best []byte
		for _, s := range m.sources {
			kv, err := m.first(s)
			if err != nil {
				m.err = err
				return true
			}
			if kv == nil {
				continue
			}
			if k := kv.Key[s.prefix:]; best == nil || (bytes.Compare(k, best) < 0) != m.options.Reverse {
				best = k
			}
		}
		if best == nil {
			return false
		}
		for i, s := range m.sources {
			m.values[i] = nil
			if len(s.kvs) > 0 && bytes.Equal(s.kvs[0].Key[s.prefix:], best) {
				m.values[i] = s.kvs[0].Value
				s.kvs = s.kvs[1:]
			}
		}
		if v := resolve(m.values, m.sums); v != nil {
			m.kv = KeyValue{Key: join(m.own, best), Value: v}
			m.left = max(m.left-1, -1)
			return true
		}
	}
	return m.err != nil
}

// both returns the ranges of the own keys and those of the base for a range that
// layers cover.
func (t *transaction) both(begin, end Key) (own, base KeyRange, covered bool) {
	from, _, covered := t.suffix(begin)
	if !covered {
		return own, base, false
	}
	return KeyRange{Begin: begin, End: end}, KeyRange{Begin: join(t.under.Base, from), End: join(t.under.Base, end[len(t.under.Own):])}, true
}

// layeredPoints combines points that split the own keys and those of the base.
func (t *transaction) layeredPoints(own, base FutureKeyArray) FutureKeyArray {
	return computed(func() ([]Key, error) {
		list, err := own.Get()
		if err != nil {
			return nil, err
		}
		lower, err := base.Get()
		if err != nil {
			return nil, err
		}
		for _, k := range lower {
			list = append(list, join(t.under.Own, k[len(t.under.Base):]))
		}
		slices.SortFunc(list, func(a, b Key) int { return bytes.Compare(a, b) })
		return slices.CompactFunc(list, func(a, b Key) bool { return bytes.Equal(a, b) }), nil
	})
}
