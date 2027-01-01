//go:build reference

package store

import (
	"errors"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// TestBenchTransactions does what ../../crates/store/benches/transactions.rs does, and prints the
// same lines. SECONDS is for how long each part runs, TASKS how many sessions there are, WORKERS
// how many threads they have, and PARTS lists parts. REPEAT does everything several times.

const (
	tableRows = 20_000
	rangeRows = 100
)

func number(name string, usual float64) float64 {
	if n, err := strconv.ParseFloat(os.Getenv(name), 64); err == nil {
		return n
	}
	return usual
}

// network is the thread of the C library, which has done most when the rows were written.
var network string

func cpuTimes() (library, others int64) {
	dir, _ := os.ReadDir("/proc/self/task")
	var all, busiest int64
	var name string
	for _, d := range dir {
		s, err := os.ReadFile("/proc/self/task/" + d.Name() + "/schedstat")
		if err != nil {
			continue
		}
		n, _ := strconv.ParseInt(strings.Fields(string(s))[0], 10, 64)
		if n > busiest {
			busiest, name = n, d.Name()
		}
		if d.Name() == network {
			library = n
		}
	}
	// Threads that have ended count too.
	var u syscall.Rusage
	syscall.Getrusage(syscall.RUSAGE_SELF, &u)
	all = u.Utime.Nano() + u.Stime.Nano()
	if network == "" {
		network, library = name, busiest
	}
	return library, all - library
}

// showMemory prints the resident memory of the process, now and at its peak.
func showMemory(when string) {
	b, _ := os.ReadFile("/proc/self/status")
	size := func(name string) float64 {
		_, rest, _ := strings.Cut(string(b), name+":")
		n, _ := strconv.ParseFloat(strings.Fields(rest)[0], 64)
		return n * 1024 / 1e6
	}
	fmt.Printf("memory %s: %.1f MB resident, %.1f MB at the peak\n", when, size("VmRSS"), size("VmHWM"))
}

type benchSession struct {
	d    *DB
	tab  *Table
	c    *Catalog
	r    uint64
	tx   *Txn
	seen int
}

func (s *benchSession) random() uint64 {
	s.r ^= s.r << 13
	s.r ^= s.r >> 7
	s.r ^= s.r << 17
	return s.r % tableRows
}

func (s *benchSession) digits(n int) Value {
	b := make([]byte, n)
	for i := range b {
		if b[i] = '-'; i%12 != 11 {
			b[i] = byte('0' + s.random()%10)
		}
	}
	return StringValue(string(b))
}

// statement runs fn as the server does.
func (s *benchSession) statement(fn func() (*Batch, error)) error {
	t := s.tx
	t.LockWait = 50 * time.Second
	for {
		mark := t.Mark()
		writes, err := fn()
		if errors.Is(err, ErrStale) {
			if err = t.RollbackTo(mark); err == nil {
				err = t.Refresh()
			}
			if err != nil {
				return err
			}
			continue
		}
		c, e := t.Catalog()
		if e != nil {
			return e
		}
		if c != s.c {
			panic("another catalog")
		}
		if err := t.CheckSnapshot(); err != nil {
			return err
		}
		if err := t.KeepReads(); err != nil {
			return err
		}
		if err == nil && writes != nil {
			writes.Apply()
		}
		return err
	}
}

// alone runs fn as a transaction.
func (s *benchSession) alone(fn func() error) error {
	var err error
	if s.tx, err = s.d.Begin(); err != nil {
		return err
	}
	defer s.tx.Close()
	for {
		if err = fn(); err == nil {
			err = s.tx.Commit()
		}
		var fe fdb.Error
		if err == nil || !errors.As(err, &fe) {
			return err
		}
		if err = s.tx.Retry(fe); err != nil {
			return err
		}
	}
}

func columns(list ...int) []bool {
	out := make([]bool, 4)
	for _, c := range list {
		out[c] = true
	}
	return out
}

var wantC, wantK = columns(2), columns(1)

func (s *benchSession) point() error {
	id := []Value{IntValue(int64(s.random()))}
	return s.statement(func() (*Batch, error) {
		row, err := s.tx.Point(s.tab, id, ScanOptions{Columns: wantC}).Next()
		if err == nil {
			s.seen += len(row[2].S)
		}
		return nil, err
	})
}

func (s *benchSession) scan(want []bool) error {
	id := int64(s.random() % (tableRows - rangeRows))
	return s.statement(func() (*Batch, error) {
		r := s.tab.ScanRange(nil, nil, &Bound{Value: IntValue(id), Inclusive: true}, &Bound{Value: IntValue(id + rangeRows - 1), Inclusive: true})
		rows := s.tx.Scan(s.tab, nil, r, ScanOptions{Columns: want})
		for n := 0; ; n++ {
			row, err := rows.Next()
			if err != nil {
				return nil, err
			}
			if row == nil {
				if n != rangeRows {
					panic(n)
				}
				return nil, nil
			}
			s.seen += len(row[2].S)
		}
	})
}

// change changes k, which has an index, or c, or removes the row.
func (s *benchSession) change(id uint64, column int) error {
	var text Value
	if column == 2 {
		text = s.digits(119)
	}
	return s.statement(func() (*Batch, error) {
		b := s.tx.NewBatch()
		old, err := s.tx.Point(s.tab, []Value{IntValue(int64(id))}, ScanOptions{Locking: true, Lock: true}).Next()
		if err != nil || old == nil {
			return nil, err
		}
		switch column {
		case 0:
			b.Delete(s.tab, old)
			return b, nil
		case 1:
			row := append(Row{}, old...)
			row[1] = IntValue(row[1].Int() + 1)
			return b, b.Update(s.tab, old, row)
		}
		row := append(Row{}, old...)
		row[2] = text
		return b, b.Update(s.tab, old, row)
	})
}

func (s *benchSession) insert(id int64) error {
	row := Row{{}, IntValue(int64(s.random())), s.digits(119), s.digits(59)}
	return s.statement(func() (*Batch, error) {
		b := s.tx.NewBatch()
		if id < 0 {
			n, err := s.d.AllocateIDs(s.tab, 1)
			if err != nil {
				return nil, err
			}
			id = int64(n)
		}
		row[0] = IntValue(id)
		return b, b.Insert(s.tab, []Row{row})
	})
}

func (s *benchSession) sysbench() error {
	var err error
	if s.tx, err = s.d.Begin(); err != nil {
		return err
	}
	defer s.tx.Close()
	s.tx.Several()
	for range 10 {
		if err := s.point(); err != nil {
			return err
		}
	}
	for _, want := range [][]bool{wantC, wantK, wantC, wantC} {
		if err := s.scan(want); err != nil {
			return err
		}
	}
	ids := [3]uint64{s.random(), s.random(), s.random()}
	if err := s.change(ids[0], 1); err != nil {
		return err
	}
	if err := s.change(ids[1], 2); err != nil {
		return err
	}
	if err := s.change(ids[2], 0); err != nil {
		return err
	}
	if err := s.insert(int64(ids[2])); err != nil {
		return err
	}
	return s.tx.Commit()
}

// bare is the least that a point read needs of FoundationDB's client.
func (s *benchSession) bare() error {
	t, err := s.d.handles[0].CreateTransaction()
	if err != nil {
		return err
	}
	defer t.Cancel()
	key := s.tab.keyFor(nil, []Value{IntValue(int64(s.random()))})
	version, row := t.Snapshot().Get(metadataVersionKey), t.Snapshot().Get(key)
	if _, err := version.Get(); err != nil {
		return err
	}
	b, err := row.Get()
	s.seen += len(b)
	return err
}

func measure(d *DB, name string, fn func(s *benchSession) error) {
	if p := os.Getenv("PARTS"); p != "" && !strings.Contains(p, name) {
		return
	}
	length, tasks := number("SECONDS", 4), int(number("TASKS", 16))
	var m0, m1 runtime.MemStats
	var done, failed atomic.Int64
	var w sync.WaitGroup
	runtime.ReadMemStats(&m0)
	n0, o0 := cpuTimes()
	begun := time.Now()
	c, err := d.Current()
	if err != nil {
		panic(err)
	}
	for i := range tasks {
		w.Go(func() {
			s := &benchSession{d: d, c: c, tab: c.Table("s", "sbtest"), r: uint64(i)*7919 + 1}
			for time.Since(begun).Seconds() < length {
				var fe fdb.Error
				if err := fn(s); err == nil {
					done.Add(1)
				} else if errors.As(err, &fe) && fe.Code == ErrNotCommitted {
					failed.Add(1)
				} else {
					panic(err)
				}
			}
		})
	}
	w.Wait()
	took := time.Since(begun).Seconds()
	n1, o1 := cpuTimes()
	runtime.ReadMemStats(&m1)
	n := float64(done.Load())
	b, _ := os.ReadFile("/proc/self/statm")
	resident, _ := strconv.ParseInt(strings.Fields(string(b))[1], 10, 64)
	lib, others := float64(n1-n0)/1e3/n, float64(o1-o0)/1e3/n
	fmt.Printf("%-9s %8.0f/s %7.2f ms  cpu %7.1f us (network %7.1f, others %7.1f)  %7.2f allocations %8.0f bytes  %6.1f MB resident  %d conflicts\n",
		name, n/took, 1e3*took*float64(tasks)/n, lib+others, lib, others,
		float64(m1.Mallocs-m0.Mallocs)/n, float64(m1.TotalAlloc-m0.TotalAlloc)/n, float64(resident)*4096/1e6, failed.Load())
}

func TestBenchTransactions(t *testing.T) {
	runtime.GOMAXPROCS(int(number("WORKERS", 2)))
	d, err := Open(Options{Keyspace: fmt.Sprintf("bench-go/%d", os.Getpid())})
	if err != nil {
		t.Fatal(err)
	}
	must := func(err error) {
		if err != nil {
			t.Helper()
			t.Fatal(err)
		}
	}
	showMemory("at the start")
	must(d.CreateSchema("s", 0))
	column := func(id int, name string, kind ColumnType, length int) *Column {
		return &Column{ID: id, Name: name, Type: kind, Length: length, NotNull: true}
	}
	def := Table{PrimaryKey: []int{0}, Columns: []*Column{column(1, "id", IntType, 0), column(2, "k", IntType, 0), column(3, "c", Char, 120), column(4, "pad", Char, 60)},
		Indexes: []*Index{{Name: "k", Columns: []int{1}, State: IndexPublic}}}
	def.Columns[0].AutoInc = true
	must(d.CreateTable("s", "sbtest", def, tableRows+1))
	c, err := d.Current()
	must(err)
	s := &benchSession{d: d, c: c, tab: c.Table("s", "sbtest"), r: 1}
	for from := 0; from < tableRows; from += 1000 {
		var rows []Row
		for i := range 1000 {
			rows = append(rows, Row{IntValue(int64(from + i)), IntValue(int64(s.random())), s.digits(119), s.digits(59)})
		}
		must(s.alone(func() error {
			return s.statement(func() (*Batch, error) {
				b := s.tx.NewBatch()
				return b, b.Insert(s.tab, rows)
			})
		}))
	}
	cpuTimes()
	single := func(fn func(s *benchSession) error) func(s *benchSession) error {
		return func(s *benchSession) error { return s.alone(func() error { return fn(s) }) }
	}
	showMemory("with the rows written")
	for i := range int(number("REPEAT", 1)) {
		measure(d, "bare", (*benchSession).bare)
		measure(d, "point", single((*benchSession).point))
		measure(d, "range", single(func(s *benchSession) error { return s.scan(wantC) }))
		measure(d, "index", single(func(s *benchSession) error { return s.change(s.random(), 1) }))
		measure(d, "insert", single(func(s *benchSession) error { return s.insert(-1) }))
		measure(d, "sysbench", (*benchSession).sysbench)
		showMemory(fmt.Sprintf("after round %d", i+1))
	}
}
