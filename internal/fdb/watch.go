package fdb

// #define FDB_API_VERSION 900
// #include <foundationdb/fdb_c.h>
import "C"

import "sync"

// Watch tells when a key gets another value than the one that its transaction saw. It
// begins with the commit, also if the transaction only reads, and goes on after that.
type Watch struct {
	mu      sync.Mutex
	ptr     *C.FDBFuture // nil once it is over
	waiting bool
}

// Watch watches a key, which is one of the transaction's own if there are layers. Either
// Wait or Cancel has to be called for it.
func (t Transaction) Watch(key KeyConvertible) *Watch {
	w := &Watch{}
	k := key.FDBKey()
	t.prepare(func(p *C.FDBTransaction) { w.ptr = C.fdb_transaction_watch(p, pointer(k), C.int(len(k))) })
	return w
}

// Wait returns once the key has changed. An error tells that nobody watches any more.
func (w *Watch) Wait() error {
	w.mu.Lock()
	f := w.ptr
	w.waiting = true
	w.mu.Unlock()
	if f == nil {
		return Error{Code: errCancelled}
	}
	await(f)
	w.mu.Lock()
	defer w.mu.Unlock()
	w.ptr = nil
	_, err := takeNothing(f)
	return err
}

// Cancel ends the watch, for which Wait then returns an error. There need not be one.
func (w *Watch) Cancel() {
	if w == nil {
		return
	}
	w.mu.Lock()
	defer w.mu.Unlock()
	switch {
	case w.ptr == nil:
	case w.waiting:
		C.fdb_future_cancel(w.ptr)
	default:
		C.fdb_future_destroy(w.ptr)
		w.ptr = nil
	}
}
