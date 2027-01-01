package fdb

// #define FDB_API_VERSION 900
// #include <foundationdb/fdb_c.h>
import "C"

// RangeResult is the answer to a read of a range.
type RangeResult struct {
	t          *transaction
	begin, end Key
	options    RangeOptions
	how        manner
	first      *future[part]
	merged     *merged // of layers, else nil
	over       *overMerge
	past       *Past // for when the transaction is too old, or nil
}

// request asks for the keys from begin to end. iteration counts the requests of a
// read, with which the answers of StreamingModeIterator grow.
func (t *transaction) request(begin, end Key, o RangeOptions, how manner, iteration int) *future[part] {
	return ask(t.reader(how, iteration > 1), takePart, func(p *C.FDBTransaction) *C.FDBFuture {
		// Both ends are what the C library calls "first greater or equal".
		return C.fdb_transaction_get_range(p, pointer(begin), C.int(len(begin)), 0, 1, pointer(end), C.int(len(end)), 0, 1,
			C.int(o.Limit), 0, C.FDBStreamingMode(o.Mode-1), C.int(iteration), flag(how != strict), flag(o.Reverse))
	})
}

func (t *transaction) getRange(r ExactRange, o RangeOptions, how manner) RangeResult {
	b, e := r.FDBRangeKeys()
	x := RangeResult{t: t, begin: b.FDBKey(), end: e.FDBKey(), options: o, how: how}
	if x.merged = t.merge(x.begin, x.end, o, how); x.merged != nil {
		return x
	}
	if x.over = t.mergeOver(x.begin, x.end, o, how); x.over != nil {
		return x
	}
	return t.plainRange(x.begin, x.end, o, how)
}

func (t *transaction) plainRange(begin, end Key, o RangeOptions, how manner) RangeResult {
	x := RangeResult{t: t, begin: begin, end: end, options: o, how: how}
	if x.past = t.past; x.past != nil && x.past.turned() {
		return x // Iterator starts
	}
	x.first = t.request(x.begin, x.end, o, how, 1)
	return x
}

// GetRange reads the keys of a range and their values.
func (t Transaction) GetRange(r ExactRange, o RangeOptions) RangeResult {
	return t.getRange(r, o, strict)
}

// GetRange reads the keys of a range and their values.
func (s Snapshot) GetRange(r ExactRange, o RangeOptions) RangeResult { return s.getRange(r, o, s.how) }

// GetSliceWithError waits for all of it.
func (r RangeResult) GetSliceWithError() ([]KeyValue, error) {
	i := r.Iterator()
	if m := r.merged; m != nil {
		var out []KeyValue
		for m.advance() {
			if m.err != nil {
				return nil, m.err
			}
			out = append(out, m.kv)
		}
		return out, nil
	}
	if m := r.over; m != nil {
		var out []KeyValue
		for m.advance() {
			if m.err != nil {
				return nil, m.err
			}
			out = append(out, m.kv)
		}
		return out, nil
	}
	if i.r.options.Mode = StreamingModeWantAll; r.options.Limit != 0 {
		i.r.options.Mode = StreamingModeExact
	}
	var out []KeyValue
	for i.Advance() {
		if i.old != nil {
			if i.old.err != nil {
				return nil, i.old.err
			}
			out = append(out, i.old.kv)
			continue
		}
		if i.err != nil {
			return nil, i.err
		}
		if out == nil {
			out = i.kvs
		} else {
			out = append(out, i.kvs...)
		}
		if i.index = len(i.kvs); !i.asked {
			i.fetch()
		}
	}
	return out, nil
}

// RangeIterator returns one key after the other while the next ones are on their
// way.
type RangeIterator struct {
	old       *pastMerge
	r         RangeResult // what is left to read
	next      *future[part]
	iteration int
	kvs       []KeyValue
	more      bool
	index     int
	asked     bool // for what follows kvs, if anything does
	done      bool
	err       error
}

// Iterator returns an iterator from the beginning. It is to be called once.
func (r RangeResult) Iterator() *RangeIterator {
	i := &RangeIterator{r: r, next: r.first, iteration: 1}
	if r.first == nil && r.past != nil {
		i.old = r.past.merge(r.begin, r.end, r.options, r.how)
	}
	return i
}

// Advance is to be called before each Get. It returns false at the end.
func (i *RangeIterator) Advance() bool {
	if i.r.merged != nil {
		return i.r.merged.advance()
	}
	if i.r.over != nil {
		return i.r.over.advance()
	}
	if i.old != nil {
		return i.old.advance()
	}
	if i.index < len(i.kvs) || i.err != nil {
		return true
	}
	if i.done {
		return false
	}
	p, err := i.next.Get()
	if i.r.past != nil && (gone(err) || passed(err) && i.r.t.detached()) {
		i.old = i.r.past.merge(i.r.begin, i.r.end, i.r.options, i.r.how)
		return i.old.advance()
	}
	i.kvs, i.more, i.err, i.index, i.next, i.asked = p.kvs, p.more, err, 0, nil, false
	if i.ahead() {
		i.fetch()
	}
	return i.err != nil || len(i.kvs) > 0
}

// ahead tells whether to ask for more as soon as there is an answer, and not only after it was used:
// it is all needed anyway, or the caller did not stop after the first answers. Strict reads
// do not, as they conflict with changes of all they have asked for.
func (i *RangeIterator) ahead() bool {
	return i.err == nil && i.more && len(i.kvs) > 0 && i.r.how != strict && (i.r.options.Mode != StreamingModeIterator || i.iteration > 1)
}

// fetch asks for what follows the last answer.
func (i *RangeIterator) fetch() {
	n := len(i.kvs)
	if i.asked = true; !i.more || n == i.r.options.Limit {
		i.done = true
		return
	}
	if i.r.options.Limit > 0 {
		i.r.options.Limit -= n
	}
	if last := i.kvs[n-1].Key; i.r.options.Reverse {
		i.r.end = last
	} else {
		i.r.begin = after(last)
	}
	i.iteration++
	o, iteration := i.r.options, i.iteration
	if o.Mode == StreamingModeIterator {
		// The C library would begin with 4 kB and go on with half as much more each time. But a round trip
		// takes as long as reading 20 to 30 kB, so whoever needs more than the first answer gets
		// that much, and then as much as others.
		if iteration = 6; i.iteration > 2 {
			o.Mode = StreamingModeWantAll
		}
	}
	i.next = i.r.t.request(i.r.begin, i.r.end, o, i.r.how, iteration)
}

// Requests returns how many requests there were so far.
func (i *RangeIterator) Requests() int { return i.iteration }

// Get returns the next key and value, after Advance has returned true.
func (i *RangeIterator) Get() (kv KeyValue, err error) {
	if m := i.r.merged; m != nil {
		return m.kv, m.err
	}
	if m := i.r.over; m != nil {
		return m.kv, m.err
	}
	if i.old != nil {
		return i.old.kv, i.old.err
	}
	if i.err != nil {
		return kv, i.err
	}
	kv = i.kvs[i.index]
	if i.index++; i.index == len(i.kvs) && !i.asked {
		i.fetch()
	}
	return kv, nil
}
