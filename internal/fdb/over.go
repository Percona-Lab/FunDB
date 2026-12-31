package fdb

// #define FDB_API_VERSION 900
// #include <foundationdb/fdb_c.h>
import "C"

import "bytes"

// Over has changes that count although the keys themselves still have their old values:
// the new value of a key, or that it is gone, is at Prefix and the key without Base, in
// the format of OldValue. Who writes a key removes what is there.
//
// Whoever moves such a change to its key leaves no history of that. So a key must not be
// read at an earlier version than what is at Prefix: between them, it could have been moved,
// and would be in neither place. This matters as soon as a Past goes from stage to stage.
type Over struct {
	Base, Prefix []byte
	// Covers gets a key without Base, or where a range of them begins.
	Covers func(suffix []byte) bool
}

// Key returns where o has a key, or nil if it does not cover it.
func (o *Over) Key(key Key) Key {
	if !bytes.HasPrefix(key, o.Base) || !o.Covers(key[len(o.Base):]) {
		return nil
	}
	return join(o.Prefix, key[len(o.Base):])
}

// SetOver has t see the changes in list, of which no two cover the same key. What t has
// written already has to be written again.
func (t Transaction) SetOver(list []*Over) { t.over = list }

// Over returns what SetOver has set.
func (t Transaction) Over() []*Over { return t.over }

func (t *transaction) overOf(key Key) (o *Over, at Key) {
	for _, o := range t.over {
		if at := o.Key(key); at != nil {
			return o, at
		}
	}
	return nil, nil
}

// Wipe removes what counts instead of the present value of a key, if there is any.
func (t Transaction) Wipe(key Key) { t.wipe(key) }

// wipe removes what counts instead of the present value of a key.
func (t *transaction) wipe(key Key) {
	if _, at := t.overOf(key); at != nil {
		if t.past != nil {
			t.past.note(string(at), nil)
		}
		t.clear(at)
	}
}

func (t *transaction) getOver(key, at Key, how manner) FutureByteSlice {
	if t.past != nil {
		above, base := t.past.getAt(t, at, how), t.past.getAt(t, key, how)
		return computed(func() ([]byte, error) {
			v, step, err := above(0)
			if err != nil || v != nil {
				return oldValue(v), err
			}
			v, _, err = base(step)
			return v, err
		})
	}
	above, base := t.single(at, how), t.single(key, how)
	return computed(func() ([]byte, error) {
		if v, err := above.Get(); err != nil || v != nil {
			return oldValue(v), err
		}
		return base.Get()
	})
}

// overSource reads one of the two ranges of an overMerge.
type overSource struct {
	r     RangeResult
	limit int // at once, 0 for all
	it    *RangeIterator
	count int
	kv    *KeyValue // the next one, nil if not known or at the end
	ended bool
}

// step returns which stage of a Past has given the latest answer, 0 for none.
func (s *overSource) step() int {
	if s.it == nil || s.it.old == nil || s.it.old.stage == nil {
		return 0
	}
	return s.it.old.stage.step
}

// again reads what is left from the beginning, at a later stage.
func (s *overSource) again(begin, end Key) {
	s.r = s.r.t.plainRange(begin, end, s.r.options, s.r.how)
	s.it, s.kv, s.ended = nil, nil, false
}

func (s *overSource) peek() (*KeyValue, error) {
	for s.kv == nil && !s.ended {
		if s.it == nil {
			s.it, s.count = s.r.Iterator(), 0
		}
		if s.it.Advance() {
			kv, err := s.it.Get()
			if err != nil {
				return nil, err
			}
			s.kv = &kv
			s.count++
			if s.r.options.Reverse {
				s.r.end = kv.Key
			} else {
				s.r.begin = after(kv.Key)
			}
			break
		}
		if s.limit == 0 || s.count < s.limit {
			s.ended = true
			break
		}
		s.r = s.r.t.plainRange(s.r.begin, s.r.end, s.r.options, s.r.how)
		s.it = nil
	}
	return s.kv, nil
}

// overMerge reads a range that an Over covers.
type overMerge struct {
	o           *Over
	above, base *overSource
	begin, end  Key // what is left
	left        int // -1 for all
	reverse     bool
	kv          KeyValue
	err         error
}

func (t *transaction) mergeOver(begin, end Key, options RangeOptions, how manner) *overMerge {
	o, from := t.overOf(begin)
	if o == nil || bytes.Compare(begin, end) >= 0 {
		return nil
	}
	to := join(o.Prefix, end[len(o.Base):])
	m := &overMerge{o: o, begin: begin, end: end, left: options.Limit, reverse: options.Reverse}
	if m.left == 0 {
		m.left = -1
	}
	m.above = &overSource{r: t.plainRange(from, to, options, how), limit: options.Limit}
	m.base = &overSource{r: t.plainRange(begin, end, options, how), limit: options.Limit}
	return m
}

// advance gets the next key into kv or an error into err, and returns false at the end.
func (m *overMerge) advance() bool {
	for m.err == nil && m.left != 0 {
		var a, b *KeyValue
		if a, m.err = m.above.peek(); m.err != nil {
			break
		}
		if b, m.err = m.base.peek(); m.err != nil {
			break
		}
		if m.above.step() > m.base.step() {
			m.base.again(m.begin, m.end)
			if b, m.err = m.base.peek(); m.err != nil {
				break
			}
		}
		if a == nil && b == nil {
			return false
		}
		order := -1 // of a and b
		switch {
		case a == nil:
			order = 1
		case b != nil:
			if order = bytes.Compare(a.Key[len(m.o.Prefix):], b.Key[len(m.o.Base):]); m.reverse {
				order = -order
			}
		}
		var key Key
		if order >= 0 {
			key, m.base.kv = b.Key, nil
		} else {
			key = join(m.o.Base, a.Key[len(m.o.Prefix):])
		}
		if m.reverse {
			m.end = key
		} else {
			m.begin = after(key)
		}
		if order > 0 {
			m.kv = *b
		} else {
			m.above.kv = nil
			v := oldValue(a.Value)
			if v == nil {
				continue
			}
			m.kv = KeyValue{Key: key, Value: v}
		}
		m.left = max(m.left-1, -1)
		return true
	}
	return m.err != nil
}

// SetQuietly and ClearQuietly write a key without a conflict for those who have read it.
// They do not look at what Over has.
func (t Transaction) SetQuietly(key Key, value []byte) {
	t.quietly(func(p *C.FDBTransaction) {
		C.fdb_transaction_set(p, pointer(key), C.int(len(key)), pointer(value), C.int(len(value)))
	})
}

func (t Transaction) ClearQuietly(key Key) {
	t.quietly(func(p *C.FDBTransaction) { C.fdb_transaction_clear(p, pointer(key), C.int(len(key))) })
}
