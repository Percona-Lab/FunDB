package store

import (
	"encoding/binary"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A long row keeps its large values apart, under keys of their own, as InnoDB keeps them on
// pages of their own: statements that do not use them do not read them.
//
//	format byte, number of parts, then as in rowFormat, but with the bit isApart in the tags
//	of these values, and their length without their bytes
//
// The values lie in the row's parts in the order of the columns. One that does not fit into
// the rest of a part begins with the next, so that it can be read without its neighbours.
const (
	apartFormat = 3
	isApart     = 0x80

	longRow    = 8000 // rows up to this size are stored as a whole
	largeValue = 1000

	// shortValue is what an External column does not keep apart: it is hardly longer than
	// what is there instead of it.
	shortValue = 100

	// ReadApart is about how many bytes of such values are requested at once.
	ReadApart = 1 << 20
)

// Where the values of a column are, if that does not depend on their size.
const (
	External = "external" // apart, except short ones
	Inline   = "inline"   // with the rest of the row, if there is room
)

// keptApart tells whether a value of size bytes goes into the parts of a row.
func (t *Table) keptApart(id uint64, size int, long, crowded bool) bool {
	how := ""
	if pos, known := t.byID.at(id); known {
		how = t.Columns[pos].Storage
	}
	switch {
	case how == External:
		return size > shortValue
	case how == Inline && !crowded:
		return false
	}
	return long && size >= largeValue
}

// firstColumn measures the first column in b, which begins with its id: where its tag is,
// where its text begins, and how long that is. ok is false if b is damaged.
func firstColumn(b []byte) (id uint64, tag, text, size int, ok bool) {
	id, tag = binary.Uvarint(b)
	if tag <= 0 || tag >= len(b) {
		return 0, 0, 0, 0, false
	}
	at := tag + 1
	number := func() uint64 {
		if at < 0 || at > len(b) {
			at = -1
			return 0
		}
		u, n := binary.Uvarint(b[at:])
		if n <= 0 {
			at = -1
			return 0
		}
		at += n
		return u
	}
	length := uint64(0)
	switch b[tag] &^ isApart {
	case tagNull:
	case tagInt, tagUint, tagDate, tagMember:
		number()
	case tagDecimal, tagDatetime, tagTime:
		at++
		number()
	case tagBigDecimal:
		at++
		length = number()
	case tagFloat, tagSingle:
		at += 8
	case tagUUID, tagInet6:
		at += 16
	case tagInet4:
		at += 4
	case tagPacked:
		at += 2
		number()
		length = number()
	case tagString, tagBytes, tagJSON:
		length = number()
	default:
		return 0, 0, 0, 0, false
	}
	if at < 0 || at > len(b) || b[tag]&isApart == 0 && length > uint64(len(b)-at) || length > 1<<40 {
		return 0, 0, 0, 0, false
	}
	return id, tag, at, int(length), true
}

// shelf finds the place of values in the parts, one after the other.
type shelf struct{ part, at int }

func (s *shelf) place(size int) (part, at int) {
	if s.at > 0 && s.at+size > partSize {
		s.part, s.at = s.part+1, 0
	}
	part, at = s.part, s.at
	s.part, s.at = s.part+(s.at+size)/partSize, (s.at+size)%partSize
	return part, at
}

// used returns how many parts there are so far.
func (s *shelf) used() int {
	if s.at > 0 {
		return s.part + 1
	}
	return s.part
}

// setApart splits an encoded row into what remains at its key and the parts with its large
// values, or returns nil if that does not help.
func (t *Table) setApart(enc []byte, crowded bool) (val []byte, parts [][]byte) {
	long := len(enc) > longRow
	_, n := binary.Uvarint(enc[1:])
	val = make([]byte, 0, min(len(enc), longRow))
	var s shelf
	for b := enc[1+n:]; len(b) > 0; {
		id, tag, text, size, ok := firstColumn(b)
		if !ok {
			return nil, nil // cannot be
		}
		if b[tag] == tagBigDecimal || !t.keptApart(id, size, long, crowded) {
			val, b = append(val, b[:text+size]...), b[text+size:]
			continue
		}
		val = append(val, b[:text]...)
		val[len(val)-text+tag] |= isApart
		part, _ := s.place(size)
		for v := b[text : text+size]; len(v) > 0; part++ {
			if part == len(parts) {
				parts = append(parts, nil)
			}
			n := min(len(v), partSize-len(parts[part]))
			parts[part], v = append(parts[part], v[:n]...), v[n:]
		}
		b = b[text+size:]
	}
	if len(val) > partSize-2*binary.MaxVarintLen64 {
		if crowded {
			return nil, nil
		}
		return t.setApart(enc, true)
	}
	if len(parts) == 0 {
		return nil, nil
	}
	head := binary.AppendUvarint([]byte{apartFormat}, uint64(len(parts)))
	return append(append(head, enc[1:1+n]...), val...), parts
}

// rejoined puts the wanted values, nil for all, back into the encoding of a row of which val
// is stored at its key. Parts that are not needed for that may be nil.
func (t *Table) rejoined(val []byte, parts [][]byte, wanted []bool) ([]byte, error) {
	size := len(val)
	for _, p := range parts {
		size += len(p)
	}
	enc := make([]byte, 0, size)
	if val[0] == bigFormat {
		for _, p := range parts {
			enc = append(enc, p...)
		}
		if size, _ := binary.Uvarint(val[1:]); uint64(len(enc)) != size {
			return nil, errCorruptRow
		}
		return enc, nil
	}
	b, ok := columnsOf(val)
	if !ok {
		return nil, errCorruptRow
	}
	if enc = append(enc, val[:len(val)-len(b)]...); wanted == nil { // it becomes a row like any other
		_, n := binary.Uvarint(val[1:])
		enc = append(append(enc[:0], rowFormat), val[1+n:len(val)-len(b)]...)
	}
	var s shelf
	for len(b) > 0 {
		id, tag, text, size, ok := firstColumn(b)
		if !ok {
			return nil, errCorruptRow
		}
		if b[tag]&isApart == 0 {
			enc, b = append(enc, b[:text+size]...), b[text+size:]
			continue
		}
		enc = append(enc, b[:text]...)
		part, at := s.place(size)
		if t.wants(id, wanted) {
			enc[len(enc)-text+tag] &^= isApart
			for size > 0 {
				if part >= len(parts) || at >= len(parts[part]) {
					return nil, errCorruptRow
				}
				v := parts[part][at:]
				v = v[:min(len(v), size)]
				if len(v) < size && at+len(v) != partSize {
					return nil, errCorruptRow
				}
				enc, size = append(enc, v...), size-len(v)
				part, at = part+1, 0
			}
		}
		b = b[text:]
	}
	return enc, nil
}

func (t *Table) wants(id uint64, wanted []bool) bool {
	if wanted == nil {
		return true
	}
	pos, known := t.byID.at(id)
	return known && wanted[pos]
}

// columnsOf returns where the columns of an apartFormat row begin.
func columnsOf(val []byte) (b []byte, ok bool) {
	b = val[1:]
	for range 2 {
		_, n := binary.Uvarint(b)
		if n <= 0 {
			return nil, false
		}
		b = b[n:]
	}
	return b, true
}

// partsOf returns how many parts a row has besides val.
func partsOf(val []byte) (int, error) {
	if len(val) == 0 || val[0] != bigFormat && val[0] != apartFormat {
		return 0, nil
	}
	n, l := binary.Uvarint(val[1:])
	if l <= 0 || n > 1<<40 {
		return 0, errCorruptRow
	}
	if val[0] == bigFormat {
		return partsFor(int(n)), nil
	}
	return int(n), nil
}

func partsFor(size int) int { return (size + partSize - 1) / partSize }

// lacks returns how many bytes have to be read besides val for the wanted columns, nil for
// all of them, and with a function also in which parts they are.
func (t *Table) lacks(val []byte, wanted []bool, each func(from, to int)) (all int, err error) {
	n, err := partsOf(val)
	if err != nil || n == 0 {
		return 0, err
	}
	if val[0] == bigFormat {
		if wanted != nil && !t.wantsStored(wanted) {
			return 0, nil
		}
		if each != nil {
			each(0, n)
		}
		return n * partSize, nil
	}
	b, ok := columnsOf(val)
	if !ok {
		return 0, errCorruptRow
	}
	var s shelf
	for len(b) > 0 {
		id, tag, text, size, ok := firstColumn(b)
		if !ok {
			return 0, errCorruptRow
		}
		if b[tag]&isApart == 0 {
			b = b[text+size:]
			continue
		}
		if part, at := s.place(size); t.wants(id, wanted) {
			if all += size; each != nil {
				each(part, part+partsFor(at+size))
			}
		}
		b = b[text:]
	}
	return all, nil
}

// wantsStored tells whether a wanted column is not in the row's key.
func (t *Table) wantsStored(wanted []bool) bool {
	for i, w := range wanted {
		if w && !t.keyOnly[i] {
			return true
		}
	}
	return false
}

// completing starts to read what the wanted columns need of the parts of a row. The result
// waits for that and returns the row's encoding, with these columns at least.
func (t *Table) completing(view fdb.Snapshot, key fdb.Key, val []byte, wanted []bool) func() ([]byte, error) {
	var gets []func([][]byte) error
	last := 0 // they come in order
	read := func(from, to int) {
		if from = max(from, last); from >= to {
			return
		}
		last = to
		if to == from+1 {
			part := view.Get(t.partKey(key, from))
			gets = append(gets, func(parts [][]byte) (err error) {
				parts[from], err = part.Get()
				return err
			})
			return
		}
		some := view.GetRange(fdb.KeyRange{Begin: t.partKey(key, from), End: t.partKey(key, to)}, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll})
		gets = append(gets, func(parts [][]byte) error {
			kvs, err := some.GetSliceWithError()
			if err != nil {
				return err
			}
			if len(kvs) != to-from {
				return errCorruptRow
			}
			for i, kv := range kvs {
				parts[from+i] = kv.Value
			}
			return nil
		})
	}
	_, err := t.lacks(val, wanted, read)
	return func() ([]byte, error) {
		if err != nil {
			return nil, err
		}
		parts := make([][]byte, last)
		for _, get := range gets {
			if err := get(parts); err != nil {
				return nil, err
			}
		}
		return t.rejoined(val, parts, wanted)
	}
}

// complete returns the encoded row for the value of its row key.
func (t *Table) complete(view fdb.Snapshot, key fdb.Key, val []byte) ([]byte, error) {
	if n, err := partsOf(val); err != nil || n == 0 {
		return val, err
	}
	return t.completing(view, key, val, nil)()
}

// completeAll replaces the values of row keys by the encoded rows, as far as the wanted
// columns need it. It waits only once for about ReadApart bytes.
func (t *Table) completeAll(view fdb.Snapshot, kvs []fdb.KeyValue, wanted []bool) error {
	type wait struct {
		i   int
		get func() ([]byte, error)
	}
	var waits []wait
	asked := 0
	finish := func() (err error) {
		for _, w := range waits {
			if kvs[w.i].Value, err = w.get(); err != nil {
				return err
			}
		}
		waits, asked = waits[:0], 0
		return nil
	}
	for i, kv := range kvs {
		if len(kv.Value) == 0 || kv.Value[0] == rowFormat {
			continue
		}
		from := t.holding(kv.Key)
		if from == nil {
			return errUnknownPart
		}
		size, err := from.lacks(kv.Value, wanted, nil)
		if err != nil {
			return err
		}
		if size == 0 {
			continue
		}
		waits = append(waits, wait{i, from.completing(view, kv.Key, kv.Value, wanted)})
		if asked += size; asked >= ReadApart {
			if err := finish(); err != nil {
				return err
			}
		}
	}
	return finish()
}

// wholeRows gives the rows of a range like the iterator that it is made of, but complete.
type wholeRows struct {
	table  *Table
	view   fdb.Snapshot
	it     iterator
	wanted []bool
	most   int // rows to look ahead
	ready  []fdb.KeyValue
	kv     fdb.KeyValue
	err    error
	ended  bool
}

func (t *Table) wholeRows(view fdb.Snapshot, it iterator, wanted []bool) *wholeRows {
	return &wholeRows{table: t, view: view, it: it, wanted: wanted, most: readAhead}
}

func (w *wholeRows) Advance() bool {
	if w.err != nil {
		return false
	}
	if len(w.ready) == 0 {
		if w.ended || !w.it.Advance() {
			w.ended = true
			return false
		}
		if w.kv, w.err = w.it.Get(); w.err != nil {
			return true
		}
		if len(w.kv.Value) == 0 || w.kv.Value[0] == rowFormat {
			return true
		}
		if w.err = w.gather(); w.err != nil {
			return true
		}
	}
	w.kv, w.ready = w.ready[0], w.ready[1:]
	return true
}

// gather reads what follows the present row too, so that the values that are stored apart
// need not be waited for one after the other.
func (w *wholeRows) gather() error {
	w.ready = []fdb.KeyValue{w.kv}
	asked := 0
	for kv := w.kv; ; {
		from := w.table.holding(kv.Key)
		if from == nil {
			return errUnknownPart
		}
		size, err := from.lacks(kv.Value, w.wanted, nil)
		if err != nil {
			return err
		}
		if asked += size; asked == 0 || asked >= ReadApart || len(w.ready) >= w.most {
			break
		}
		if w.ended = !w.it.Advance(); w.ended {
			break
		}
		if kv, err = w.it.Get(); err != nil {
			return err
		}
		w.ready = append(w.ready, kv)
	}
	w.most = min(w.most*2, readAhead)
	return w.table.completeAll(w.view, w.ready, w.wanted)
}

// Requests returns how many requests the range has taken.
func (w *wholeRows) Requests() int {
	if it, ok := w.it.(interface{ Requests() int }); ok {
		return it.Requests()
	}
	return 1
}

// Get returns the present row. After an error there are no more.
func (w *wholeRows) Get() (fdb.KeyValue, error) { return w.kv, w.err }

// keyValues is an iterator over what has been read already.
type keyValues struct {
	list []fdb.KeyValue
	at   int
}

func (l *keyValues) Advance() bool {
	l.at++
	return l.at <= len(l.list)
}

func (l *keyValues) Get() (fdb.KeyValue, error) { return l.list[l.at-1], nil }

// Ahead starts to read what the row of a point read needs and has stored apart, and returns
// how much that is. It waits for the row itself.
func (r *Rows) Ahead() int {
	if r.err != nil || r.it != nil || len(r.pending) != 1 {
		return 0
	}
	return r.pending[0].ahead(r)
}

func (p *pendingRow) ahead(r *Rows) int {
	if p.val == nil || p.rest != nil {
		return 0
	}
	v, err := p.val.Get()
	if err != nil {
		return 0 // comes again
	}
	from := r.table.holding(p.key)
	if from == nil {
		return 0
	}
	size, err := from.lacks(v, r.opts.Columns, nil)
	if err != nil || size == 0 {
		return 0
	}
	p.rest = from.completing(r.view, p.key, v, r.opts.Columns)
	return size
}

// startApart does that for the rows of an index scan that come next, if the first needs it.
func (r *Rows) startApart() {
	asked := 0
	for i := range r.pending {
		if n := r.pending[i].ahead(r); i == 0 && n == 0 {
			return
		} else if asked += n; asked >= ReadApart {
			return
		}
	}
}

// checkParts looks for parts that belong to no row.
func (t *Txn) checkParts(tab *Table) (bad []Violation, err error) {
	view, all := t.tr.Snapshot(), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}
	parts := view.GetRange(prefixRange(tab.bigPrefix), all).Iterator()
	if !parts.Advance() {
		return nil, nil
	}
	known := map[string]bool{}
	for rows := view.GetRange(prefixRange(tab.rowPrefix), all).Iterator(); rows.Advance(); {
		kv, err := rows.Get()
		if err != nil {
			return nil, err
		}
		n, err := partsOf(kv.Value)
		if err != nil {
			return nil, err
		}
		for i := range n {
			known[string(tab.partKey(kv.Key, i))] = true
		}
	}
	for more := true; more; more = parts.Advance() {
		kv, err := parts.Get()
		if err != nil {
			return nil, err
		}
		if !known[string(kv.Key)] {
			bad = append(bad, Violation("a part of a row that is not there: "+describe(kv.Key)))
		}
	}
	return bad, nil
}
