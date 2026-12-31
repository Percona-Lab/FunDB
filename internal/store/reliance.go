package store

import (
	"bytes"
	"encoding/binary"
	"errors"
	"runtime"
	"slices"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// relied is a part of what the transaction relies on: some of the ranges in it.
type relied struct {
	begin, end fdb.Key // without the prefix of the keyspace
	ranges     []reliance
}

// reliance is a range of keys, or a single one if end is "".
type reliance struct{ begin, end string }

// reliances are what a transaction relies on, divided to be checked at the same time.
type reliances struct {
	t      *Txn
	units  []*relied
	tables map[int64]bool // to look for large transactions that changed them
}

func (u *relied) has(key []byte) bool {
	i, found := slices.BinarySearchFunc(u.ranges, fdb.Text(key), func(r reliance, k string) int { return strings.Compare(r.begin, k) })
	return found || i > 0 && fdb.Text(key) < u.ranges[i-1].end
}

// divide sets what the transaction has read and written. writes have to be in order.
func (l *reliances) divide(reads []*span, writes []write) error {
	base := len(l.t.db.ks.key())
	list := make([]reliance, 0, len(reads))
	for _, s := range reads {
		if s.begin == nil {
			continue
		}
		r := reliance{begin: fdb.Text(s.begin[base:])}
		if s.end != nil && !(len(s.end) == len(s.begin)+1 && s.end[len(s.begin)] == 0 && bytes.HasPrefix(s.end, s.begin)) {
			r.end = fdb.Text(s.end[base:])
		}
		list = append(list, r)
	}
	slices.SortFunc(list, func(a, b reliance) int { return strings.Compare(a.begin, b.begin) })
	l.tables, l.units = map[int64]bool{}, nil
	most := (len(list) + len(writes)) / 64
	var of part
	add := func(r reliance) error {
		var u *relied
		if n := len(l.units); n > 0 {
			u = l.units[n-1]
			last := &u.ranges[len(u.ranges)-1]
			if last.begin == r.begin || r.begin < last.end {
				if r.end > last.end {
					last.end = r.end
					u.end = fdb.Bytes(r.end)
				}
				return nil
			}
		}
		p, ok := ofRows(fdb.Bytes(r.begin))
		if !ok {
			return fdb.Error{Code: ErrTransactionTooOld} // the history does not have it
		}
		if !l.tables[p.table] && l.t.temporary(p.table) {
			return nil
		}
		l.tables[p.table] = true
		if u == nil || p != of || len(u.ranges) >= most {
			of = p
			u = &relied{begin: fdb.Bytes(r.begin)}
			l.units = append(l.units, u)
		}
		if u.end = fdb.Bytes(r.end); r.end == "" {
			u.end = after(fdb.Bytes(r.begin))
		}
		u.ranges = append(u.ranges, r)
		return nil
	}
	for len(list)+len(writes) > 0 {
		var r reliance
		if len(writes) == 0 || len(list) > 0 && list[0].begin <= fdb.Text(writes[0].key[base:]) {
			r, list = list[0], list[1:]
		} else {
			r, writes = reliance{begin: fdb.Text(writes[0].key[base:])}, writes[1:]
		}
		if err := add(r); err != nil {
			return err
		}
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
