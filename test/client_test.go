package test

import (
	"bytes"
	"errors"
	"fmt"
	"os"
	"runtime"
	"slices"
	"strings"
	"sync"
	"testing"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// TestClient checks the package that talks to FoundationDB.
func TestClient(t *testing.T) {
	inside(t)
	t.Parallel()
	d, err := fdb.OpenDatabase(os.Getenv("FDB_CLUSTER_FILE"))
	if err != nil {
		t.Fatal(err)
	}
	begin := func() fdb.Transaction {
		t.Helper()
		tr, err := d.CreateTransaction()
		if err != nil {
			t.Fatal(err)
		}
		return tr
	}
	key := func(i int) fdb.Key { return fmt.Appendf(nil, "client/%05d", i) }
	all := fdb.KeyRange{Begin: fdb.Key("client/"), End: fdb.Key("client0")}
	value := func(i int) []byte { return bytes.Repeat([]byte{byte(i)}, []int{0, 1, 511, 512, 513, 20000}[i%6]) }
	const n = 3000
	for from := 0; from < n; from += 500 {
		w := begin()
		for i := from; i < from+500; i++ {
			w.Set(key(i), value(i))
		}
		if err := w.Commit().Get(); err != nil {
			t.Fatal(err)
		}
		if v, err := w.GetCommittedVersion(); err != nil || v <= 0 {
			t.Fatal(v, err)
		}
		w.Cancel()
	}
	defer func() {
		w := begin()
		w.ClearRange(all)
		if err := w.Commit().Get(); err != nil {
			t.Error(err)
		}
		w.Cancel()
	}()

	tr := begin()
	var reads []fdb.FutureByteSlice
	for i := range n {
		reads = append(reads, tr.Get(key(i)))
	}
	var wg sync.WaitGroup
	for range 4 { // several may ask for the same result
		wg.Go(func() {
			for i, r := range reads {
				if v, err := r.Get(); err != nil || v == nil || !bytes.Equal(v, value(i)) {
					t.Errorf("key %d: %d bytes, %v", i, len(v), err)
					return
				}
			}
		})
	}
	wg.Wait()
	if v, err := tr.Get(fdb.Key("client/none")).Get(); v != nil || err != nil {
		t.Error(v, err)
	}
	for _, o := range []fdb.RangeOptions{{}, {Reverse: true}, {Limit: 1}, {Limit: 1234}, {Limit: 1234, Reverse: true}, {Limit: n + 1}} {
		want := make([]int, n)
		for i := range want {
			want[i] = i
		}
		if o.Reverse {
			slices.Reverse(want)
		}
		if o.Limit > 0 && o.Limit < n {
			want = want[:o.Limit]
		}
		same := func(kind string, kvs []fdb.KeyValue) {
			t.Helper()
			if len(kvs) != len(want) {
				t.Errorf("%s %+v: %d rows, want %d", kind, o, len(kvs), len(want))
				return
			}
			for i, kv := range kvs {
				if !bytes.Equal(kv.Key, key(want[i])) || !bytes.Equal(kv.Value, value(want[i])) {
					t.Errorf("%s %+v: wrong row %d", kind, o, i)
					return
				}
			}
		}
		o.Mode = fdb.StreamingModeWantAll
		r := tr.Snapshot().GetRange(all, o)
		for range 2 { // one result can be read twice
			kvs, err := r.GetSliceWithError()
			if err != nil {
				t.Fatal(err)
			}
			same("slice", kvs)
		}
		o.Mode = fdb.StreamingModeIterator
		var kvs []fdb.KeyValue
		for it := tr.GetRange(all, o).Iterator(); it.Advance(); {
			kv, err := it.Get()
			if err != nil {
				t.Fatal(err)
			}
			kvs = append(kvs, kv)
		}
		same("iterator", kvs)
	}
	if keys, err := tr.Snapshot().GetRangeSplitPoints(all, 1_000_000).Get(); err != nil || len(keys) < 2 || !bytes.Equal(keys[0], all.Begin.FDBKey()) || !bytes.Equal(keys[len(keys)-1], all.End.FDBKey()) {
		t.Error(keys, err)
	}

	// Cancel ends reads under way, those that are ready, and all later ones.
	cancelled := func(what string, err error) {
		t.Helper()
		if e := (fdb.Error{}); !errors.As(err, &e) || e.Code != 1025 {
			t.Errorf("%s: %v", what, err)
		}
	}
	ready := tr.Get(key(1))
	if _, err := tr.GetReadVersion().Get(); err != nil {
		t.Fatal(err)
	}
	tr.Cancel()
	tr.Cancel()
	_, err = ready.Get()
	cancelled("a finished read", err)
	_, err = tr.Get(key(1)).Get()
	cancelled("a new read", err)
	_, err = tr.GetRange(all, fdb.RangeOptions{}).GetSliceWithError()
	cancelled("a new range", err)
	cancelled("commit", tr.Commit().Get())
	cancelled("conflict", tr.AddReadConflictKey(key(1)))
	if v, err := reads[1].Get(); err != nil || len(v) != 1 {
		t.Error("a result does not stay", err)
	}
	for round := range 200 {
		tr := begin()
		for i := range 10 {
			wg.Go(func() {
				v, err := tr.Get(key(i)).Get()
				if err == nil && !bytes.Equal(v, value(i)) {
					t.Error("a wrong value")
				} else if err != nil {
					cancelled("read", err)
				}
			})
			wg.Go(func() {
				if _, err := tr.GetRange(all, fdb.RangeOptions{Limit: 100}).GetSliceWithError(); err != nil {
					cancelled("range", err)
				}
			})
		}
		if round%2 == 0 {
			runtime.Gosched()
		}
		tr.Cancel()
	}
	wg.Wait()

	// Conflicts, retries and changes by the server.
	a, b := begin(), begin()
	if _, err := a.Get(key(5)).Get(); err != nil {
		t.Fatal(err)
	}
	b.Set(key(5), []byte("b"))
	b.Add(fdb.Key("client/x"), []byte{5, 0})
	b.Add(fdb.Key("client/x"), []byte{255, 0})
	if err := b.Commit().Get(); err != nil {
		t.Fatal(err)
	}
	a.Set(key(6), nil)
	var e fdb.Error
	if err := a.Commit().Get(); !errors.As(err, &e) || e.Code != 1020 || !strings.Contains(err.Error(), "conflict") {
		t.Errorf("no conflict: %v", err)
	}
	if err := a.OnError(e).Get(); err != nil {
		t.Error(err)
	}
	if v, err := a.Get(fdb.Key("client/x")).Get(); err != nil || !bytes.Equal(v, []byte{4, 1}) {
		t.Error(v, err)
	}
	if err := a.OnError(fdb.Error{Code: 2101}).Get(); err == nil {
		t.Error("a transaction that is too large can be retried")
	}
	a.Cancel()
	b.Cancel()

	// Forgotten transactions end by themselves, with their reads.
	for range 1000 {
		begin().Get(key(1))
	}
	runtime.GC()
	runtime.GC()
}
