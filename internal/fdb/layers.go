package fdb

// #define FDB_API_VERSION 900
// #include <foundationdb/fdb_c.h>
import "C"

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
	// an error if the history from Epoch on is not there any more, and alone if
	// the own keys are complete and nothing below them counts any more, see Adopt.
	Record Key
	Newest func(record []byte) (newest int64, alone bool, err error)

	known atomic.Pointer[record]
}

type record struct {
	value  []byte
	newest int64
	alone  bool
	err    error
}

func (l *Layers) newest(value []byte) (*record, error) {
	r := l.known.Load()
	if r == nil || !bytes.Equal(r.value, value) {
		r = &record{value: value}
		r.newest, r.alone, r.err = l.Newest(value)
		l.known.Store(r)
	}
	return r, r.err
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
	t.under = &under{l, t.get(l.Record, loose)}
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

// FromOldValue is its reverse.
func FromOldValue(v []byte) []byte { return oldValue(v) }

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

// below returns the prefixes to read below the own ones, nil if there are none.
func (t *transaction) below() ([][]byte, error) {
	b, err := t.under.record.Get()
	if err != nil {
		return nil, err
	}
	r, err := t.under.newest(b)
	if err != nil || r.alone {
		return nil, err
	}
	var out [][]byte
	for n := t.under.Epoch; n <= r.newest; n++ {
		out = append(out, t.under.History(n))
	}
	return append(out, t.under.Base), nil
}

func computed[T any](fn func() (T, error)) *future[T] { return &future[T]{compute: fn} }

func failed[T any](err error) *future[T] {
	return computed(func() (v T, _ error) { return v, err })
}

// layered reads a key that layers cover.
func (t *transaction) layered(suffix []byte, sums bool, how manner) FutureByteSlice {
	below, err := t.below()
	if err != nil {
		return failed[[]byte](err)
	}
	if below == nil {
		return t.read(join(t.under.Own, suffix), how)
	}
	reads := []FutureByteSlice{t.read(join(t.under.Own, suffix), how), t.read(join(t.under.Gone, suffix), max(how, loose))}
	for _, p := range below {
		reads = append(reads, t.read(join(p, suffix), max(how, loose)))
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
	how        manner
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
func (t *transaction) merge(begin, end Key, o RangeOptions, how manner) *merged {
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
	if below == nil {
		return nil
	}
	for i, p := range append([][]byte{m.own, t.under.Gone}, below...) {
		s := &source{prefix: len(p), begin: join(p, from), end: join(p, to), how: how}
		if i > 0 {
			s.how = max(how, loose)
		}
		m.sources = append(m.sources, s)
		m.ask(s)
	}
	m.values = make([][]byte, len(m.sources))
	return m
}

func (m *merged) ask(s *source) {
	s.iteration++
	s.next = m.t.request(s.begin, s.end, m.options, s.how, s.iteration)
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

// step gets what the layers have of the next key into values, and returns the key
// without a prefix, nil at the end.
func (m *merged) step() (key []byte, err error) {
	for _, s := range m.sources {
		kv, err := m.first(s)
		if err != nil {
			return nil, err
		}
		if kv == nil {
			continue
		}
		if k := kv.Key[s.prefix:]; key == nil || (bytes.Compare(k, key) < 0) != m.options.Reverse {
			key = k
		}
	}
	for i, s := range m.sources {
		m.values[i] = nil
		if len(s.kvs) > 0 && key != nil && bytes.Equal(s.kvs[0].Key[s.prefix:], key) {
			m.values[i] = s.kvs[0].Value
			s.kvs = s.kvs[1:]
		}
	}
	return key, nil
}

// advance gets the next key into kv or an error into err, and returns false at the
// end.
func (m *merged) advance() bool {
	for m.err == nil && m.left != 0 {
		key, err := m.step()
		if err != nil {
			m.err = err
			return true
		}
		if key == nil {
			return false
		}
		if v := resolve(m.values, m.sums); v != nil {
			m.kv = KeyValue{Key: join(m.own, key), Value: v}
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

// Adopt copies keys of a range from the layers below to the own ones, until size
// bytes or many keys were read. It returns where to go on, nil if that was all.
//
// Nobody notices but whoever changes the same keys: then the commit fails. Others
// do not fail because of what is written here, as they see the same as before.
func (t Transaction) Adopt(r KeyRange, size int) (next Key, copied int, err error) {
	const most = 20000
	begin, end := r.Begin.FDBKey(), r.End.FDBKey()
	_, sums, _ := t.suffix(begin)
	// Only the keys that get copied may cause a conflict, see below.
	m := t.merge(begin, end, RangeOptions{Mode: StreamingModeWantAll}, loose)
	if m == nil {
		return nil, 0, nil
	}
	if m.err != nil {
		return nil, 0, m.err
	}
	type write struct{ suffix, value []byte }
	var writes []write
	for n, read := 0, 0; ; n++ {
		if n == most || read >= size {
			break
		}
		key, err := m.step()
		if err != nil {
			return nil, 0, err
		}
		if key == nil {
			next = nil
			break
		}
		next = after(join(m.own, key))
		for _, v := range m.values {
			read += len(key) + len(v)
		}
		if m.values[1] != nil || !sums && m.values[0] != nil {
			continue
		}
		if sums {
			m.values[0] = nil
		}
		if v := resolve(m.values, sums); v != nil {
			writes = append(writes, write{key, v})
			copied += len(m.own) + len(key) + len(v)
		}
	}
	for _, w := range writes {
		own, gone := join(m.own, w.suffix), join(t.under.Gone, w.suffix)
		if !sums {
			if err := t.AddReadConflictKey(own); err != nil {
				return nil, 0, err
			}
			t.quietly(func(p *C.FDBTransaction) {
				C.fdb_transaction_set(p, pointer(own), C.int(len(own)), pointer(w.value), C.int(len(w.value)))
			})
			continue
		}
		// Adding to the own number conflicts with nothing.
		if err := t.AddReadConflictKey(gone); err != nil {
			return nil, 0, err
		}
		t.set(gone, nil)
		t.quietly(func(p *C.FDBTransaction) {
			C.fdb_transaction_atomic_op(p, pointer(own), C.int(len(own)), pointer(w.value), C.int(len(w.value)), C.FDB_MUTATION_TYPE_ADD)
		})
	}
	return next, copied, nil
}

// quietly does one write that is no conflict for those who have read the key.
func (t *transaction) quietly(do func(*C.FDBTransaction)) {
	t.change(func(p *C.FDBTransaction) {
		C.fdb_transaction_set_option(p, C.FDB_TR_OPTION_NEXT_WRITE_NO_WRITE_CONFLICT_RANGE, nil, 0)
		do(p)
	})
}

// SetBatchPriority has the transaction wait when the cluster is busy. It is to be
// called before the first read and again after OnError.
func (t Transaction) SetBatchPriority() {
	t.prepare(func(p *C.FDBTransaction) { C.fdb_transaction_set_option(p, C.FDB_TR_OPTION_PRIORITY_BATCH, nil, 0) })
}
