package store

import (
	"bytes"
	"math"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"
	"unicode/utf8"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Statistics describe the rows of a table for the planner. They come from a
// sample that a server takes when it first needs one and again when the table
// has changed much. Nothing is stored, so no write has to maintain anything.
type Statistics struct {
	Rows     float64
	RowBytes float64 // average size of a row as it is stored
	// TextBytes is the average size of the texts of a row, which can be more than that
	// with compressed columns.
	TextBytes float64
	// Sample has rows from all over the table.
	Sample []Row
	// Primary and Indexes have, for the first 1, 2, ... columns of the key,
	// the number of different values.
	Primary []float64
	Indexes map[int64][]float64
	// splits are keys that divide the table (0) and its indexes into parts of
	// about the same size.
	splits map[int64][]fdb.Key

	distinct sync.Map // column -> float64
	size     int64    // FoundationDB's estimate in bytes
	taken    time.Time
	checked  atomic.Int64  // when it was last compared with the table, Unix ms
	changes  atomic.Int64  // rows that this server has changed since
	stale    atomic.Bool   // there is a newer one
	of       []*Statistics // the parts, for past and current rows together
}

const (
	sampleRows  = 1024
	sampleRuns  = 16
	sampleBytes = 2 << 20 // tables up to this size are read completely
	recheck     = 5 * time.Second
	fewChanges  = 8 // between neighbours in the sample, too few to count rows per value
	sampleText  = 4 << 10
	sampleJSON  = 16 << 10
)

// shorten has a row of a sample, which is kept, not need much memory. The beginning of
// long texts is enough for estimates. Documents would be broken, so that very long ones
// count as missing.
func shorten(row Row) {
	long := false
	for i := range row {
		switch v := &row[i]; {
		case v.K == JSON && len(v.S) > sampleJSON:
			*v, long = Value{}, true
		case v.K != JSON && len(v.S) > sampleText:
			n := sampleText
			for v.K == String && !utf8.RuneStart(v.S[n]) {
				n--
			}
			v.S, long = v.S[:n], true
		}
	}
	if !long {
		return
	}
	for i := range row { // they share the memory of the whole row
		row[i].S = strings.Clone(row[i].S)
	}
}

// Stale reports whether plans made with s should be made again.
func (s *Statistics) Stale() bool {
	return s.stale.Load() || slices.ContainsFunc(s.of, (*Statistics).Stale)
}

// Distinct estimates how many different values column c has.
func (s *Statistics) Distinct(t *Table, c int) float64 {
	if n, known := s.distinct.Load(c); known {
		return n.(float64)
	}
	best := 0.0
	keyed := func(columns []int, counts []float64) {
		if len(columns) > 0 && len(counts) > 0 && columns[0] == c {
			best = max(best, counts[0])
		}
	}
	keyed(t.PrimaryKey, s.Primary)
	for _, ix := range t.Indexes {
		if ix.Prefix(0) == 0 {
			keyed(ix.Columns, s.Indexes[ix.ID])
		}
	}
	if best == 0 {
		vals := make([]Value, 0, len(s.Sample))
		for _, row := range s.Sample {
			if c < len(row) && !row[c].IsNull() {
				vals = append(vals, row[c])
			}
		}
		best = DistinctOf(vals, s.Rows)
	}
	s.distinct.Store(c, best)
	return best
}

// DistinctOf estimates the number of different values in rows rows from those
// of a sample, by how many occur only once (Haas and Stokes, estimator Duj1).
func DistinctOf[T comparable](sample []T, rows float64) float64 {
	n := float64(len(sample))
	if n == 0 {
		return 1
	}
	seen := make(map[T]int, len(sample))
	for _, v := range sample {
		seen[v]++
	}
	once := 0.0
	for _, times := range seen {
		if times == 1 {
			once++
		}
	}
	d := float64(len(seen))
	if rows <= n || once == 0 {
		return max(d, 1)
	}
	if once == n {
		return rows
	}
	return min(max(n*d/(n-once+once*n/rows), d), rows)
}

type statisticsEntry struct {
	mu      sync.Mutex // held while a sample is taken
	current atomic.Pointer[Statistics]
	both    atomic.Pointer[Statistics] // see withPast
}

func (d *DB) statisticsOf(id int64) *statisticsEntry {
	if e, found := d.statistics.Load(id); found {
		return e.(*statisticsEntry)
	}
	e, _ := d.statistics.LoadOrStore(id, &statisticsEntry{})
	return e.(*statisticsEntry)
}

// Statistics returns statistics of a table, or nil if there are none to be had.
func (d *DB) Statistics(t *Table) *Statistics {
	if t.Temporary || t.ID == 0 {
		return nil
	}
	if t.main != nil {
		return d.withPast(t)
	}
	return d.statisticsFrom(d.statisticsOf(t.ID), t)
}

// withPast returns statistics of the current and past rows of a table together.
func (d *DB) withPast(p *Table) *Statistics {
	now, then := d.Statistics(p.main), d.statisticsFrom(d.statisticsOf(-p.ID), p)
	if now == nil || then == nil {
		return nil
	}
	both := d.statisticsOf(-p.ID)
	if s := both.both.Load(); s != nil && s.of[0] == now && s.of[1] == then {
		return s
	}
	s := &Statistics{Rows: now.Rows + then.Rows, Sample: slices.Concat(now.Sample, then.Sample), Indexes: map[int64][]float64{},
		splits: map[int64][]fdb.Key{}, size: now.size + then.size, of: []*Statistics{now, then}}
	share := then.Rows / max(s.Rows, 1)
	s.RowBytes = now.RowBytes*(1-share) + then.RowBytes*share
	s.TextBytes = now.TextBytes*(1-share) + then.TextBytes*share
	larger := func(a, b []float64) []float64 {
		out := slices.Clone(b)
		for i := range min(len(a), len(b)) {
			out[i] = max(a[i], b[i])
		}
		return out
	}
	s.Primary = larger(now.Primary, then.Primary)
	s.splits[0] = slices.Concat(now.splits[0], then.splits[0])
	slices.SortFunc(s.splits[0], func(a, b fdb.Key) int { return bytes.Compare(a, b) })
	for _, ix := range p.main.Indexes {
		s.Indexes[ix.Past] = larger(now.Indexes[ix.ID], then.Indexes[ix.Past])
		s.splits[ix.Past] = slices.Concat(now.splits[ix.ID], then.splits[ix.Past])
		slices.SortFunc(s.splits[ix.Past], func(a, b fdb.Key) int { return bytes.Compare(a, b) })
	}
	both.both.Store(s)
	return s
}

func (d *DB) statisticsFrom(e *statisticsEntry, t *Table) *Statistics {
	s := e.current.Load()
	if s == nil || float64(s.changes.Load()) > 200+s.Rows/2 {
		return e.take(d, t, s)
	}
	now := time.Now().UnixMilli()
	if last := s.checked.Load(); now-last > recheck.Milliseconds() && s.checked.CompareAndSwap(last, now) {
		// Other servers may have changed the table, so look at its size now and
		// then, but let nobody wait for that.
		go func() {
			size, err := d.size(t)
			changed := math.Abs(float64(size-s.size)) > float64(s.size)/5+4096
			if err == nil && (changed || float64(s.changes.Load()) > 20+s.Rows/5 || s.Rows < 100 && time.Since(s.taken) > time.Minute) {
				e.take(d, t, s)
			}
		}()
	}
	return s
}

// ForgetStatistics makes the next plan take a new sample.
func (d *DB) ForgetStatistics(t *Table) {
	if old := d.statisticsOf(t.ID).current.Swap(nil); old != nil {
		old.stale.Store(true)
	}
}

// noteChanges counts changed rows, so that statistics do not get too old.
func (d *DB) noteChanges(t *Table, rows int) {
	if e, found := d.statistics.Load(t.Whole().ID); found {
		if s := e.(*statisticsEntry).current.Load(); s != nil {
			s.changes.Add(int64(rows))
		}
	}
}

func (e *statisticsEntry) take(d *DB, t *Table, old *Statistics) *Statistics {
	e.mu.Lock()
	defer e.mu.Unlock()
	if s := e.current.Load(); s != old && s != nil {
		return s
	}
	s, err := d.sample(t)
	if err != nil {
		return old
	}
	e.current.Store(s)
	if old != nil {
		old.stale.Store(true)
	}
	return s
}

func (d *DB) size(t *Table) (int64, error) {
	tx, err := d.Begin()
	if err != nil {
		return 0, err
	}
	defer tx.Rollback()
	return sizeOf(tx.tr.Snapshot(), t.rowRanges())
}

func sizeOf(view fdb.Snapshot, ranges []fdb.KeyRange) (size int64, err error) {
	sizes := make([]fdb.FutureInt64, len(ranges))
	for i, r := range ranges {
		sizes[i] = view.GetEstimatedRangeSizeBytes(r)
	}
	for _, f := range sizes {
		n, err := f.Get()
		if err != nil {
			return 0, err
		}
		size += n
	}
	return size, nil
}

// sample reads the table's sample and those of its indexes, all at once.
func (d *DB) sample(t *Table) (*Statistics, error) {
	tx, err := d.Begin()
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	view := tx.tr.Snapshot()
	all := t.rowRanges()
	leaves, shares, err := d.sampledParts(view, t)
	if err != nil {
		return nil, err
	}
	s := &Statistics{Indexes: map[int64][]float64{}, taken: time.Now()}
	s.checked.Store(s.taken.UnixMilli())
	size, err := sizeOf(view, all)
	if err != nil {
		return nil, err
	}
	s.size = size
	type indexRead struct {
		*Index
		read func() ([][]fdb.KeyValue, error)
	}
	var reads []indexRead
	for _, ix := range t.Indexes {
		if ix.State == IndexPublic {
			reads = append(reads, indexRead{ix, readParts(view, leaves, shares, func(l *Table) fdb.KeyRange { return prefixRange(l.indexOf(ix).prefix) })})
		}
	}
	bytesOf := func(kvs []fdb.KeyValue) (n float64) {
		for _, kv := range kvs {
			n += float64(len(kv.Key) + len(kv.Value))
		}
		return n
	}
	add := func(kvs []fdb.KeyValue) error {
		for rows := t.wholeRows(view, &keyValues{list: kvs}, nil); rows.Advance(); {
			kv, err := rows.Get()
			if err != nil {
				return err
			}
			row, err := t.holding(kv.Key).DecodeRow(kv.Key, kv.Value)
			if err != nil {
				return err
			}
			s.TextBytes += float64(row.textBytes())
			shorten(row)
			s.Sample = append(s.Sample, row)
		}
		return nil
	}
	var runs [][]fdb.KeyValue
	complete := false
	if s.size < sampleBytes {
		// The estimate of a small range can be far off, so do not rely on it.
		var kvs []fdb.KeyValue
		for _, r := range all {
			more, err := view.GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll, Limit: 1 << 16}).GetSliceWithError()
			if err != nil {
				return nil, err
			}
			if kvs = append(kvs, more...); len(kvs) >= 1<<16 {
				break
			}
		}
		if complete = len(kvs) < 1<<16; complete {
			s.Rows = float64(len(kvs))
			s.RowBytes = bytesOf(kvs) / max(s.Rows, 1)
			some := make([]fdb.KeyValue, min(len(kvs), sampleRows))
			for i := range some {
				some[i] = kvs[i*len(kvs)/len(some)]
			}
			if err := add(some); err != nil {
				return nil, err
			}
			runs = split(kvs)
		}
	}
	if !complete {
		if runs, err = readParts(view, leaves, shares, func(l *Table) fdb.KeyRange { return prefixRange(l.rowPrefix) })(); err != nil {
			return nil, err
		}
		n, read := 0.0, 0.0
		for _, run := range runs {
			n, read = n+float64(len(run)), read+bytesOf(run)
			if err := add(run); err != nil {
				return nil, err
			}
		}
		s.RowBytes = read / max(n, 1)
		s.Rows = max(float64(s.size)/max(s.RowBytes, 1), n)
		if t.Counting == Counted {
			rows, err := d.stored(view, t, nil)
			if err != nil {
				return nil, err
			}
			s.Rows = max(float64(rows), 1)
		}
	}
	s.TextBytes /= max(float64(len(s.Sample)), 1)
	// Neighbours in key order tell how often the first columns change.
	changes := func(runs [][]fdb.KeyValue, ix *Index, columns int, unique bool) ([]float64, error) {
		prefix := len(t.keyPrefix(ix))
		differ, pairs := make([]float64, columns), 0.0
		for _, run := range runs {
			var before []string
			var last *Table
			for _, kv := range run {
				if t.divided != nil {
					l := t.leafAt(kv.Key)
					if l != last {
						last, before = l, nil
					}
					prefix = len(l.keyPrefix(l.indexOf(ix)))
				}
				key, err := tuple.Unpack(kv.Key[prefix:])
				if err != nil || len(key) < columns {
					return nil, errCorruptRow
				}
				now := make([]string, columns)
				for i := range now {
					now[i] = string(tuple.Tuple{key[i]}.Pack())
				}
				if before != nil {
					pairs++
					for i := range now {
						if now[i] != before[i] {
							for ; i < columns; i++ {
								differ[i]++
							}
							break
						}
					}
				}
				before = now
			}
		}
		// Where neighbours hardly ever differ, ask how much there is of the values met.
		// Not otherwise: FoundationDB's estimates of small ranges are far off.
		perValue := make([]float64, columns)
		if pairs > sampleRows/2 && !complete && t.divided == nil {
			type part struct {
				column int
				size   fdb.FutureInt64
			}
			var parts []part
			read, n, met := 0.0, 0.0, 0.0
			for _, run := range runs {
				if len(run) == 0 {
					continue
				}
				key, err := tuple.Unpack(run[0].Key[prefix:])
				if err != nil {
					return nil, errCorruptRow
				}
				for i := 0; i < columns && differ[i] < fewChanges; i++ {
					values := run[0].Key[:prefix+len(key[:i+1].Pack())]
					parts = append(parts, part{i, view.GetEstimatedRangeSizeBytes(prefixRange(values))})
				}
				read, n, met = read+bytesOf(run), n+float64(len(run)), met+1
			}
			for _, p := range parts {
				bytes, err := p.size.Get()
				if err != nil {
					return nil, err
				}
				perValue[p.column] += float64(bytes) / (read / n) / met
			}
		}
		for i := range differ {
			differ[i] = min(max(1, s.Rows*(differ[i]+1)/(pairs+1)), max(s.Rows, 1))
			if perValue[i] > sampleRows/sampleRuns {
				differ[i] = max(1, s.Rows/perValue[i])
			}
			if i > 0 {
				differ[i] = max(differ[i], differ[i-1])
			}
		}
		if unique {
			differ[len(differ)-1] = max(s.Rows, 1)
		}
		if t.divided != nil { // the parts may have the same values
			cols := t.KeyColumns(ix)
			vals := make([]string, len(s.Sample))
			for i := range differ {
				if i == len(differ)-1 && unique {
					break
				}
				for j, row := range s.Sample {
					vals[j] += string(tuple.Tuple{row[cols[i]].keyPrefix(ix.Prefix(i))}.Pack())
				}
				differ[i] = min(differ[i], DistinctOf(vals, s.Rows))
			}
		}
		return differ, nil
	}
	if err = s.divide(t, view, complete); err != nil {
		return nil, err
	}
	if s.Primary, err = changes(runs, nil, len(t.PrimaryKey), true); err != nil {
		return nil, err
	}
	for _, r := range reads {
		runs, err := r.read()
		if err != nil {
			return nil, err
		}
		if s.Indexes[r.ID], err = changes(runs, r.Index, len(r.Columns), r.Unique); err != nil {
			return nil, err
		}
	}
	return s, nil
}

// keyPrefix is what all keys of the rows, or of an index, begin with.
func (t *Table) keyPrefix(ix *Index) []byte {
	if ix != nil {
		return ix.prefix
	}
	return t.rowPrefix
}

// sampledParts returns some of the parts of a table, and how many of sampleRuns belong to
// each: the more rows it has, the more it gets.
func (d *DB) sampledParts(view fdb.Snapshot, t *Table) (leaves []*Table, shares []int, err error) {
	if t.divided == nil {
		return []*Table{t}, []int{sampleRuns}, nil
	}
	counts, err := d.storedParts(view, t, nil)
	if err != nil {
		return nil, nil, err
	}
	total := int64(0)
	for _, n := range counts {
		total += max(n, 0)
	}
	if total == 0 {
		return nil, nil, nil
	}
	next, seen := 0, int64(0)
	for _, l := range t.inOrder() {
		seen += max(counts[l.ID], 0)
		share := 0
		for ; next < sampleRuns && (2*int64(next)+1)*total < 2*sampleRuns*seen; next++ {
			share++
		}
		if share > 0 {
			leaves, shares = append(leaves, l), append(shares, share)
		}
	}
	return leaves, shares, nil
}

// readParts is readRuns for several parts of a table.
func readParts(view fdb.Snapshot, leaves []*Table, shares []int, of func(*Table) fdb.KeyRange) func() ([][]fdb.KeyValue, error) {
	var reads []func() ([][]fdb.KeyValue, error)
	for i, l := range leaves {
		if shares[i] >= sampleRuns/4 {
			reads = append(reads, readRuns(view, of(l)))
			continue
		}
		run := view.GetRange(of(l), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll, Limit: shares[i] * sampleRows / sampleRuns})
		reads = append(reads, func() ([][]fdb.KeyValue, error) {
			kvs, err := run.GetSliceWithError()
			return [][]fdb.KeyValue{kvs}, err
		})
	}
	return func() (runs [][]fdb.KeyValue, err error) {
		for _, read := range reads {
			more, err := read()
			if err != nil {
				return nil, err
			}
			runs = append(runs, more...)
		}
		return runs, nil
	}
}

// split cuts out runs of neighbours that are spread evenly.
func split(kvs []fdb.KeyValue) (runs [][]fdb.KeyValue) {
	const length = sampleRows / sampleRuns
	if len(kvs) <= sampleRows {
		return [][]fdb.KeyValue{kvs}
	}
	for i := range sampleRuns {
		at := i * (len(kvs) - length) / (sampleRuns - 1)
		runs = append(runs, kvs[at:at+length])
	}
	return runs
}

// readRuns starts reading runs of neighbours all over a range.
func readRuns(view fdb.Snapshot, r fdb.KeyRange) func() ([][]fdb.KeyValue, error) {
	size := view.GetEstimatedRangeSizeBytes(r)
	return func() ([][]fdb.KeyValue, error) {
		n, err := size.Get()
		if err != nil {
			return nil, err
		}
		options := fdb.RangeOptions{Mode: fdb.StreamingModeWantAll, Limit: sampleRows / sampleRuns}
		starts := []fdb.KeyConvertible{r.Begin}
		if n >= sampleBytes {
			points, err := view.GetRangeSplitPoints(r, max(n/sampleRuns, 100_000)).Get()
			if err != nil {
				return nil, err
			}
			step := max(1, len(points)/sampleRuns)
			for i := step; i < len(points)-1; i += step {
				if bytes.Compare(points[i], r.End.FDBKey()) < 0 {
					starts = append(starts, points[i])
				}
			}
		}
		if len(starts) < 4 {
			options.Limit = sampleRows
			starts = starts[:1]
		}
		results := make([]fdb.RangeResult, len(starts))
		for i, start := range starts {
			end := r.End
			if i+1 < len(starts) {
				end = starts[i+1]
			}
			results[i] = view.GetRange(fdb.KeyRange{Begin: start, End: end}, options)
		}
		if len(starts) == 1 { // and the other end
			back := options
			back.Reverse = true
			results = append(results, view.GetRange(r, back))
		}
		var runs [][]fdb.KeyValue
		for _, res := range results {
			kvs, err := res.GetSliceWithError()
			if err != nil {
				return nil, err
			}
			runs = append(runs, kvs)
		}
		return runs, nil
	}
}
