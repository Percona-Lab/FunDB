package store

import (
	"bytes"
	"slices"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// maxParts is how many parts statistics divide a table into.
const maxParts = 256

// divide finds keys that split the table and its indexes into parts. Parts are
// at least as large as what FoundationDB returns at once.
func (s *Statistics) divide(t *Table, view fdb.Snapshot, complete bool) error {
	s.splits = map[int64][]fdb.Key{}
	if complete {
		keys := func(id int64, key func(Row) fdb.Key) {
			parts := min(maxParts/4, len(s.Sample)/16, int(s.Rows/250))
			if parts < 2 {
				return
			}
			list := make([]fdb.Key, len(s.Sample))
			for i, row := range s.Sample {
				list[i] = key(row)
			}
			slices.SortFunc(list, func(a, b fdb.Key) int { return bytes.Compare(a, b) })
			for i := 1; i < parts; i++ {
				s.splits[id] = append(s.splits[id], list[i*len(list)/parts])
			}
		}
		keys(0, t.RowKey)
		for _, ix := range t.Indexes {
			if ix.State == IndexPublic {
				keys(ix.ID, func(row Row) fdb.Key {
					l, err := t.leaf(row)
					if err != nil {
						l = t
					}
					k, _, _ := l.indexEntry(l.indexOf(ix), row)
					return k
				})
			}
		}
		return nil
	}
	size := max(s.size/maxParts, 128<<10)
	type read struct {
		id     int64
		points fdb.FutureKeyArray
	}
	var reads []read
	for _, r := range t.rowRanges() {
		reads = append(reads, read{0, view.GetRangeSplitPoints(r, size)})
	}
	// With many parts, each is small enough to be read by one.
	if leaves := t.inOrder(); len(leaves) <= maxParts/4 {
		for _, l := range leaves {
			for i, ix := range t.Indexes {
				if ix.State == IndexPublic {
					reads = append(reads, read{ix.ID, view.GetRangeSplitPoints(prefixRange(l.Indexes[i].prefix), size)})
				}
			}
		}
	}
	for _, r := range reads {
		points, err := r.points.Get()
		if err != nil {
			return err
		}
		if len(points) > 2 { // the first and last are the ends
			s.splits[r.id] = append(s.splits[r.id], points[1:len(points)-1]...)
		}
	}
	return nil
}

// Split divides ranges of an index, or of the table if ix is nil, into at most
// parts lists of about the same size, in order.
func (s *Statistics) Split(ix *Index, ranges []fdb.KeyRange, parts int) (out [][]fdb.KeyRange) {
	id := int64(0)
	if ix != nil {
		id = ix.ID
	}
	points := s.splits[id]
	var all []fdb.KeyRange
	for _, r := range ranges {
		begin, end := r.Begin.FDBKey(), r.End.FDBKey()
		i, _ := slices.BinarySearchFunc(points, begin, func(p, k fdb.Key) int { return bytes.Compare(p, k) })
		for ; i < len(points) && bytes.Compare(points[i], end) < 0; i++ {
			if bytes.Compare(points[i], begin) > 0 {
				all = append(all, fdb.KeyRange{Begin: begin, End: points[i]})
				begin = points[i]
			}
		}
		all = append(all, fdb.KeyRange{Begin: begin, End: end})
	}
	parts = min(parts, len(all))
	for i := range parts {
		out = append(out, all[i*len(all)/parts:(i+1)*len(all)/parts])
	}
	return out
}

// SplitRange divides a range into parts of about size bytes. If there would be more than
// most of them, it divides only the beginning like that, and rest has larger parts of what
// follows.
func (t *Txn) SplitRange(r fdb.KeyRange, size, most int64) (out, rest []fdb.KeyRange, err error) {
	tr := t.tr
	if t.aged() { // FoundationDB has nothing to do with it any more
		if tr, err = t.transaction(t.handle, 0); err != nil {
			return nil, nil, err
		}
		defer tr.Cancel()
	}
	view := tr.Snapshot()
	total, err := view.GetEstimatedRangeSizeBytes(r).Get()
	if err != nil {
		return nil, nil, err
	}
	if total/size > most {
		if out, err = pointsIn(view, r, size*most); err != nil {
			return nil, nil, err
		}
		r, rest = out[0], out[1:]
	}
	out, err = pointsIn(view, r, size)
	return out, rest, err
}

func pointsIn(view fdb.Snapshot, r fdb.KeyRange, size int64) (out []fdb.KeyRange, err error) {
	points, err := view.GetRangeSplitPoints(r, size).Get()
	if err != nil {
		return nil, err
	}
	begin, end := r.Begin.FDBKey(), r.End.FDBKey()
	for _, p := range points {
		if bytes.Compare(p, begin) > 0 && bytes.Compare(p, end) < 0 {
			out = append(out, fdb.KeyRange{Begin: begin, End: p})
			begin = p
		}
	}
	return append(out, fdb.KeyRange{Begin: begin, End: end}), nil
}

// Readers returns up to n transactions that see the same data as t, so that
// large reads are spread over all threads of the FoundationDB client. Only t
// itself sees its own changes, so it is the only one if there are any.
func (t *Txn) Readers(n int) ([]*Txn, error) {
	list := []*Txn{t}
	if n = min(n, len(t.db.handles)); n < 2 || t.dirty || t.split {
		return list, nil
	}
	if _, err := t.snapshot(); err != nil {
		return nil, err
	}
	version, err := t.readVersion()
	if err != nil {
		return nil, err
	}
	own := slices.Index(t.db.handles, t.handle)
	for i := 1; i < n; i++ {
		other := (own + i) % len(t.db.handles)
		if !t.db.ready[other].Load() {
			continue
		}
		tr, err := t.transaction(t.db.handles[other], version)
		if err != nil {
			return nil, err
		}
		t.readers = append(t.readers, tr)
		reader := &Txn{db: t.db, tr: tr, layers: t.layers, handle: t.handle, started: t.started, readAt: version, long: t.long}
		reader.extend(tr)
		list = append(list, reader)
	}
	return list, nil
}

func (t *Txn) dropReaders() {
	for _, r := range t.readers {
		r.Cancel()
	}
	t.readers = nil
}
