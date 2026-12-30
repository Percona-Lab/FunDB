package store

import (
	"bytes"
	"encoding/binary"
	"errors"
	"runtime"
	"slices"
	"sync"
	"sync/atomic"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// relied is a part of what the transaction relies on: some of the ranges in it.
type relied struct {
	begin, end fdb.Key // without the prefix of the keyspace
	ranges     []reliance
}

// reliance is a range of keys, or a single one if end is nil.
type reliance struct{ begin, end fdb.Key }

// reliances are what a transaction relies on, divided to be checked at the same time.
type reliances struct {
	t      *Txn
	units  []*relied
	tables map[int64]bool // to look for large transactions that changed them
}

func (u *relied) has(key []byte) bool {
	i, found := slices.BinarySearchFunc(u.ranges, key, func(r reliance, k []byte) int { return bytes.Compare(r.begin, k) })
	return found || i > 0 && u.ranges[i-1].end != nil && bytes.Compare(key, u.ranges[i-1].end) < 0
}

// divide sets what the transaction has read and written.
func (l *reliances) divide(reads []*span, writes []write) error {
	base := len(l.t.db.ks.key())
	list := make([]reliance, 0, len(reads)+len(writes))
	for _, s := range reads {
		if s.begin == nil {
			continue
		}
		r := reliance{begin: s.begin[base:], end: s.end[base:]}
		if len(r.end) == len(r.begin)+1 && r.end[len(r.begin)] == 0 && bytes.HasPrefix(r.end, r.begin) {
			r.end = nil
		}
		list = append(list, r)
	}
	for _, w := range writes {
		list = append(list, reliance{begin: w.key[base:]})
	}
	slices.SortFunc(list, func(a, b reliance) int { return bytes.Compare(a.begin, b.begin) })
	out := list[:0]
	for _, r := range list {
		if n := len(out) - 1; n >= 0 {
			last := &out[n]
			if bytes.Equal(last.begin, r.begin) {
				if r.end != nil && bytes.Compare(r.end, last.end) > 0 {
					last.end = r.end
				}
				continue
			}
			if last.end != nil && bytes.Compare(r.begin, last.end) < 0 {
				if bytes.Compare(r.end, last.end) > 0 {
					last.end = r.end
				}
				continue
			}
		}
		out = append(out, r)
	}
	l.tables, l.units = map[int64]bool{}, nil
	var of part
	for _, r := range out {
		p, ok := ofRows(r.begin)
		if !ok {
			return fdb.Error{Code: ErrTransactionTooOld} // the history does not have it
		}
		if !l.tables[p.table] && l.t.temporary(p.table) {
			continue
		}
		l.tables[p.table] = true
		end := r.end
		if end == nil {
			end = after(r.begin)
		}
		if n := len(l.units) - 1; n >= 0 && p == of && len(l.units[n].ranges) < len(out)/64 {
			l.units[n].end = end
			l.units[n].ranges = append(l.units[n].ranges, r)
			continue
		}
		of = p
		l.units = append(l.units, &relied{begin: r.begin, end: end, ranges: []reliance{r}})
	}
	return nil
}

// validate fails if somebody has changed what the transaction relies on since a version.
// It returns the version for which that is certain.
func (l *reliances) validate(v int64) (now int64, err error) {
	tr, err := l.t.handle.CreateTransaction()
	if err != nil {
		return 0, err
	}
	defer func() { tr.Cancel() }()
	if now, err = tr.GetReadVersion().Get(); err != nil {
		return 0, err
	}
	var flips []fdb.FutureByteSlice
	for id := range l.tables {
		flips = append(flips, tr.Snapshot().Get(l.t.db.ks.flipped(id)))
	}
	for _, f := range flips {
		if b, err := f.Get(); err != nil {
			return 0, err
		} else if len(b) >= 8 && int64(binary.BigEndian.Uint64(b)) > v {
			return 0, fdb.Error{Code: ErrNotCommitted}
		}
	}
	var (
		wg    sync.WaitGroup
		next  atomic.Int64
		mu    sync.Mutex
		fault error
	)
	for range min(len(l.units), 4*runtime.GOMAXPROCS(0)) {
		wg.Go(func() {
			for {
				i := int(next.Add(1)) - 1
				mu.Lock()
				if fault == nil {
					fault = l.t.stopped()
				}
				over := fault != nil
				mu.Unlock()
				if over || i >= len(l.units) {
					return
				}
				if err := l.look(l.units[i], v, now); err != nil {
					mu.Lock()
					if fault == nil {
						fault = err
					}
					mu.Unlock()
					return
				}
			}
		})
	}
	if wg.Wait(); fault != nil {
		return 0, fault
	}
	// Had there been less history than needed, something might have been missed.
	last, err := l.t.handle.CreateTransaction()
	if err != nil {
		return 0, err
	}
	defer last.Cancel()
	_, err = l.t.checkPast(last, v)
	return now, err
}

// look looks through the history of a part between two versions.
func (l *reliances) look(u *relied, v, now int64) error {
	ks := l.t.db.ks
	tr, err := l.t.handle.CreateTransaction()
	if err != nil {
		return err
	}
	defer func() { tr.Cancel() }()
	for n := fdb.PastPart(v - fdb.PastLifetime); n <= fdb.PastPart(now); n++ {
		prefix := ks.past(n)
		r := fdb.PastRange(prefix, u.begin, u.end)
		for again := 0; ; {
			it := tr.Snapshot().GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).Iterator()
			for err = nil; err == nil && it.Advance(); {
				var kv fdb.KeyValue
				if kv, err = it.Get(); err != nil {
					break
				}
				again = 0
				r.Begin = after(kv.Key)
				if key, at := fdb.ParsePast(kv.Key[len(prefix):]); at > v && u.has(key) {
					return fdb.Error{Code: ErrNotCommitted}
				}
			}
			if err == nil {
				break
			}
			var fe fdb.Error
			if !errors.As(err, &fe) || again == maxPersist {
				return err
			}
			again++
			if e := tr.OnError(fe).Get(); e != nil {
				return err
			}
		}
	}
	return nil
}
