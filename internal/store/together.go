package store

import (
	"sync"
	"sync/atomic"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// crowd is how many transactions have to begin within the time that it takes to get a
// read version for the next ones to share one.
var crowd = 8

// versions gets read versions for several transactions at once.
//
// A transaction that is alone asks for its version together with the first row it reads, which
// is the fastest. But each such request costs FoundationDB's client, of which there is often
// only one thread, as much as reading a row. So if there are many transactions at a time, those
// that begin while an answer is under way share the next one. None gets a version that was
// asked for before it began, so each still sees everything committed until then.
type versions struct {
	n     atomic.Uint64
	begun [64]atomic.Int64 // when the last ones began, in nanoseconds

	mu   sync.Mutex
	next *version   // one that nobody has asked for yet
	turn sync.Mutex // whoever asks
}

// version is what transactions share.
type version struct {
	done     chan struct{}
	at       int64
	metadata []byte // value of metadataVersionKey
	err      error
}

// crowded notes that a transaction begins and tells whether it is one of many.
func (v *versions) crowded(took time.Duration) bool {
	now := time.Now().UnixNano()
	i := v.n.Add(1)
	v.begun[i%uint64(len(v.begun))].Store(now)
	return i > uint64(crowd) && now-v.begun[(i-uint64(crowd))%uint64(len(v.begun))].Load() < int64(took)
}

// get returns a version at least as new as the call.
func (v *versions) get(h fdb.Database) *version {
	v.mu.Lock()
	one, first := v.next, false
	if one == nil {
		one, first = &version{done: make(chan struct{})}, true
		v.next = one
	}
	v.mu.Unlock()
	if !first {
		<-one.done
		return one
	}
	v.turn.Lock()
	v.mu.Lock()
	v.next = nil
	v.mu.Unlock()
	one.ask(h)
	v.turn.Unlock()
	close(one.done)
	return one
}

func (one *version) ask(h fdb.Database) {
	tr, err := h.CreateTransaction()
	if err != nil {
		one.err = err
		return
	}
	defer tr.Cancel()
	metadata := tr.Snapshot().Get(metadataVersionKey)
	if one.at, one.err = tr.GetReadVersion().Get(); one.err == nil {
		one.metadata, one.err = metadata.Get()
	}
}
