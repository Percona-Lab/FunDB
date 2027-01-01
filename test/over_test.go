package test

import (
	"fmt"
	"math/rand/v2"
	"os"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// TestMovedWhileRead has the changes of a large transaction moved to their keys while a
// long one reads them. Values are so large that every answer has one key, so that the
// version at which FoundationDB is asked changes at any place of the range.
func TestMovedWhileRead(t *testing.T) {
	inside(t)
	t.Parallel()
	d, err := fdb.OpenDatabase(os.Getenv("FDB_CLUSTER_FILE"))
	if err != nil {
		t.Fatal(err)
	}
	change := func(t *testing.T, f func(fdb.Transaction)) {
		t.Helper()
		w, err := d.CreateTransaction()
		if err != nil {
			t.Fatal(err)
		}
		defer w.Cancel()
		f(w)
		if err := w.Commit().Get(); err != nil {
			t.Fatal(err)
		}
	}
	const rows = 10 // of which every third one is not new
	value := func(b byte) []byte {
		v := make([]byte, 90_000)
		v[0] = b
		return v
	}
	for _, reverse := range []bool{false, true} {
		for pause := range rows {
			t.Run(fmt.Sprintf("%v/%d", reverse, pause), func(t *testing.T) {
				t.Parallel()
				prefix := fmt.Sprintf("over/%d/", rand.Uint64())
				base, above := prefix+"b/", prefix+"o/"
				key := func(p string, i int) fdb.Key { return fmt.Appendf(nil, "%s%d", p, i) }
				change(t, func(w fdb.Transaction) {
					for i := range rows {
						if i%3 == 0 {
							w.Set(key(base, i), value('a'))
						}
						w.Set(key(above, i), fdb.OldValue(value('b')))
					}
				})
				defer change(t, func(w fdb.Transaction) {
					w.ClearRange(fdb.KeyRange{Begin: fdb.Key(prefix), End: fdb.Key(prefix + "\xff")})
				})
				tr, err := d.CreateTransaction()
				if err != nil {
					t.Fatal(err)
				}
				defer tr.Cancel()
				tr.KeepVersion(&fdb.Past{
					Base:    []byte(prefix),
					Covers:  func([]byte) (bool, error) { return true, nil },
					History: func(part int64) []byte { return fmt.Appendf(nil, "%sh/%020d/", prefix, part) },
					Handle:  d,
					Check: func(fdb.Transaction, int64) (func([]byte) error, error) {
						return func([]byte) error { return nil }, nil
					},
				})
				tr.SetOver([]*fdb.Over{{Base: []byte(base), Prefix: []byte(above), Covers: func([]byte) bool { return true }}})
				if _, err := tr.GetReadVersion().Get(); err != nil {
					t.Fatal(err)
				}
				for i := 100; !tr.Turned(); i++ { // another key each time, as the client keeps what it has read
					time.Sleep(time.Second)
					if _, err := tr.Get(key(prefix, i)).Get(); err != nil || i == 130 {
						t.Fatal(i, err)
					}
				}
				it := tr.GetRange(fdb.KeyRange{Begin: fdb.Key(base), End: fdb.Key(base + "\xff")},
					fdb.RangeOptions{Limit: 100, Reverse: reverse}).Iterator()
				n := 0
				for ; ; n++ {
					if n == pause {
						change(t, func(w fdb.Transaction) {
							for i := range rows {
								w.Set(key(base, i), value('b'))
								w.Clear(key(above, i))
							}
						})
						time.Sleep(2 * tooLate)
					}
					if !it.Advance() {
						break
					}
					kv, err := it.Get()
					if err != nil {
						t.Fatal(err)
					}
					i := n
					if reverse {
						i = rows - 1 - n
					}
					if string(kv.Key) != string(key(base, i)) || kv.Value[0] != 'b' {
						t.Errorf("row %d: %q with value %c", n, kv.Key, kv.Value[0])
					}
				}
				if n != rows {
					t.Errorf("%d rows", n)
				}
			})
		}
	}
}
