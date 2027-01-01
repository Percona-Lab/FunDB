package fdb

// #define FDB_API_VERSION 900
// #include <foundationdb/fdb_c.h>
// #include <string.h>
//
// // The other functions return at once and never call Go.
// #cgo noescape fundb_take_value
// #cgo nocallback fundb_take_value
//
// extern void fundbReady(void*);
//
// static void fundb_ready(FDBFuture *f, void *m) { fundbReady(m); }
//
// // fundb_wait returns 1 if the result is there; otherwise fundbReady is called
// // when it is.
// static int fundb_wait(FDBFuture *f, void *m) {
//     if (fdb_future_is_ready(f)) return 1;
//     fdb_future_set_callback(f, fundb_ready, m);
//     return 0;
// }
//
// // fundb_take_value copies a value and releases the result. If the value is
// // longer than size, neither happens and value is set.
// static fdb_error_t fundb_take_value(FDBFuture *f, uint8_t *to, int size, int *length, uint8_t const **value) {
//     fdb_bool_t present;
//     fdb_error_t err = fdb_future_get_value(f, &present, value, length);
//     if (err || !present) *length = -1;
//     else if (*length > size) return 0;
//     else if (*length > 0) memcpy(to, *value, *length);
//     *value = NULL;
//     fdb_future_destroy(f);
//     return err;
// }
import "C"

import (
	"sync"
	"unsafe"
)

// errCancelled is what a read returns after its transaction has ended.
const errCancelled = 1025

// pending is a result that the C library has not released. It is in the list of
// its transaction until somebody reads it.
type pending struct {
	core       *core
	ptr        *C.FDBFuture // nil once somebody has it
	prev, next *pending
}

// waiters are locked mutexes. The C library unlocks one when a result is there.
var waiters = sync.Pool{New: func() any {
	m := new(sync.Mutex)
	m.Lock()
	return m
}}

// claim waits for the result and returns it, for the caller to release.
func (p *pending) claim() (*C.FDBFuture, error) {
	f := p.core.remove(p)
	if f == nil {
		return nil, Error{Code: errCancelled}
	}
	await(f)
	return f, nil
}

func await(f *C.FDBFuture) {
	m := waiters.Get().(*sync.Mutex)
	if C.fundb_wait(f, unsafe.Pointer(m)) == 0 {
		m.Lock()
	}
	waiters.Put(m)
}

// future is a result of type T that may not be there yet. Several goroutines may
// ask for it.
type future[T any] struct {
	of      *transaction // is not to be collected before
	pending *pending
	take    func(*C.FDBFuture) (T, error) // also releases the result
	compute func() (T, error)             // instead of the above
	once    sync.Once
	v       T
	err     error
}

// answerSize is about what the C library needs for an answer besides the data.
const answerSize = 1 << 10

// Get waits for the result.
func (f *future[T]) Get() (T, error) {
	f.once.Do(func() {
		if f.compute != nil {
			f.v, f.err = f.compute()
			f.compute = nil
			return
		}
		var r *C.FDBFuture
		if r, f.err = f.pending.claim(); f.err == nil {
			f.v, f.err = f.take(r)
		}
		size := 0
		switch v := any(f.v).(type) {
		case []byte:
			size = len(v)
		case part:
			size = v.size
		}
		f.of.looked(size + answerSize)
		f.of, f.pending = nil, nil
	})
	return f.v, f.err
}

// Results by type.
type (
	FutureByteSlice = *future[[]byte] // nil: there is no such key
	FutureInt64     = *future[int64]
	FutureKeyArray  = *future[[]Key]

	// FutureNil has only an error.
	FutureNil struct{ f *future[struct{}] }
)

// Get waits until it is done.
func (f FutureNil) Get() error {
	_, err := f.f.Get()
	return err
}

func takeValue(f *C.FDBFuture) ([]byte, error) {
	var short [512]byte
	var value *C.uint8_t
	var length C.int
	if err := check(C.fundb_take_value(f, (*C.uint8_t)(&short[0]), C.int(len(short)), &length, &value)); err != nil || length < 0 {
		return nil, err
	}
	b := make([]byte, length)
	if value == nil {
		copy(b, short[:])
		return b, nil
	}
	copy(b, unsafe.Slice((*byte)(value), length))
	C.fdb_future_destroy(f)
	return b, nil
}

func takeInt64(f *C.FDBFuture) (int64, error) {
	var n C.int64_t
	err := check(C.fdb_future_get_int64(f, &n))
	C.fdb_future_destroy(f)
	return int64(n), err
}

func takeNothing(f *C.FDBFuture) (struct{}, error) {
	err := check(C.fdb_future_get_error(f))
	C.fdb_future_destroy(f)
	return struct{}{}, err
}

// The structures of keys in C are packed, which Go does not know.
const (
	keySize      = 12
	keyValueSize = 2 * keySize
)

// inC returns a key or value of the C library whose address and length are at p, which need not
// be a multiple of 8.
func inC(p unsafe.Pointer) []byte {
	var at struct {
		first  *byte
		length int32
	}
	copy((*[keySize]byte)(unsafe.Pointer(&at))[:], (*[keySize]byte)(p)[:])
	return unsafe.Slice(at.first, int(at.length))
}

// text copies one.
func text(p unsafe.Pointer) []byte {
	from := inC(p)
	b := make([]byte, len(from))
	copy(b, from)
	return b
}

// together is up to which size a value has its memory together with its key. So it takes one
// piece less, but whoever keeps one of them keeps both.
const together = 512

// pair copies a key and its value.
func pair(p unsafe.Pointer) KeyValue {
	key, value := inC(p), inC(unsafe.Add(p, keySize))
	if len(value) > together {
		return KeyValue{Key: text(p), Value: text(unsafe.Add(p, keySize))}
	}
	n := len(key)
	b := make([]byte, n+len(value))
	copy(b, key)
	copy(b[n:], value)
	return KeyValue{Key: b[:n:n], Value: b[n:]}
}

func takeKeys(f *C.FDBFuture) ([]Key, error) {
	defer C.fdb_future_destroy(f)
	var first *C.FDBKey
	var n C.int
	if err := check(C.fdb_future_get_key_array(f, &first, &n)); err != nil {
		return nil, err
	}
	out := make([]Key, n)
	for i := range out {
		out[i] = text(unsafe.Add(unsafe.Pointer(first), i*keySize))
	}
	return out, nil
}

// part is one answer to a read of a range.
type part struct {
	kvs  []KeyValue
	more bool
	size int // bytes
}

func takePart(f *C.FDBFuture) (part, error) {
	defer C.fdb_future_destroy(f)
	var first *C.FDBKeyValue
	var n C.int
	var more C.fdb_bool_t
	if err := check(C.fdb_future_get_keyvalue_array(f, &first, &n, &more)); err != nil {
		return part{}, err
	}
	out := part{kvs: make([]KeyValue, n), more: more != 0}
	for i := range out.kvs {
		at := unsafe.Add(unsafe.Pointer(first), i*keyValueSize)
		out.kvs[i] = pair(at)
		out.size += len(out.kvs[i].Key) + len(out.kvs[i].Value)
	}
	return out, nil
}

// Known returns a result that is there already.
func Known(value []byte) FutureByteSlice {
	return &future[[]byte]{compute: func() ([]byte, error) { return value, nil }}
}
