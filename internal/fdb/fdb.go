// Package fdb is a client for FoundationDB on top of its C library.
//
// It has the part of FoundationDB's own Go binding that FunDB needs, with the same
// names, and differs in when it releases what the C library has allocated. The
// binding leaves that to Go's garbage collector. With a hundred thousand reads per
// second, that is a lot to release at once in each cycle, for which the threads of
// the C library stop. Here, a result is released once it has been read, and a
// transaction by Cancel, together with all results that nobody has read.
package fdb

// #define FDB_API_VERSION 900
// #include <foundationdb/fdb_c.h>
// #include <stdlib.h>
import "C"

import (
	"fmt"
	"sync"
	"unsafe"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
)

// These types are the binding's, so that its tuple layer fits.
type (
	Key            = fdb.Key
	KeyConvertible = fdb.KeyConvertible
	KeyValue       = fdb.KeyValue
	KeyRange       = fdb.KeyRange
	ExactRange     = fdb.ExactRange
	RangeOptions   = fdb.RangeOptions
	StreamingMode  = fdb.StreamingMode
	Error          = fdb.Error
)

// The streaming modes in use.
const (
	StreamingModeIterator = fdb.StreamingModeIterator
	StreamingModeWantAll  = fdb.StreamingModeWantAll
	StreamingModeExact    = fdb.StreamingModeExact
)

const headerVersion = 900

func check(code C.fdb_error_t) error {
	if code != 0 {
		return Error{Code: int(code)}
	}
	return nil
}

// pointer returns the address of the first byte, or nil if there is none.
func pointer(b []byte) *C.uint8_t { return (*C.uint8_t)(unsafe.Pointer(unsafe.SliceData(b))) }

// APIVersion has to be called once and first.
func APIVersion(version int) error {
	return check(C.fdb_select_api_version_impl(C.int(version), headerVersion))
}

// NetworkOptions apply to the whole process and are set before the first database
// is opened.
type NetworkOptions struct{}

// Options returns the options of the network.
func Options() NetworkOptions { return NetworkOptions{} }

func (NetworkOptions) set(o C.FDBNetworkOption, value []byte) error {
	return check(C.fdb_network_set_option(o, pointer(value), C.int(len(value))))
}

func number(n int64) []byte { return unsafe.Slice((*byte)(unsafe.Pointer(&n)), 8) }

// SetExternalClientLibrary adds a libfdb_c to use.
func (o NetworkOptions) SetExternalClientLibrary(path string) error {
	return o.set(C.FDB_NET_OPTION_EXTERNAL_CLIENT_LIBRARY, []byte(path))
}

// SetClientThreadsPerVersion has several copies of it loaded.
func (o NetworkOptions) SetClientThreadsPerVersion(n int64) error {
	return o.set(C.FDB_NET_OPTION_CLIENT_THREADS_PER_VERSION, number(n))
}

// SetDisableLocalClient has only them used.
func (o NetworkOptions) SetDisableLocalClient() error {
	return o.set(C.FDB_NET_OPTION_DISABLE_LOCAL_CLIENT, nil)
}

// SetCallbacksOnExternalThreads saves results the way through the main thread.
func (o NetworkOptions) SetCallbacksOnExternalThreads() error {
	return o.set(C.FDB_NET_OPTION_CALLBACKS_ON_EXTERNAL_THREADS, nil)
}

// SetKnob changes one of the C library's internal settings.
func (o NetworkOptions) SetKnob(name, value string) error {
	return o.set(C.FDB_NET_OPTION_KNOB, []byte(name+"="+value))
}

var startNetwork = sync.OnceValue(func() error {
	if err := check(C.fdb_setup_network()); err != nil {
		return err
	}
	go func() {
		if err := check(C.fdb_run_network()); err != nil {
			panic(fmt.Sprintf("FoundationDB's network thread: %v", err))
		}
	}()
	return nil
})

// Database is a connection to a cluster. There is no need to close it.
type Database struct{ ptr *C.FDBDatabase }

// OpenDatabase opens the cluster of a cluster file; "" is the default one.
func OpenDatabase(clusterFile string) (d Database, err error) {
	if err := startNetwork(); err != nil {
		return d, err
	}
	var name *C.char
	if clusterFile != "" {
		name = C.CString(clusterFile)
		defer C.free(unsafe.Pointer(name))
	}
	err = check(C.fdb_create_database(name, &d.ptr))
	return d, err
}

// OpenWithConnectionString opens a cluster by what is in its file.
func OpenWithConnectionString(s string) (d Database, err error) {
	if err := startNetwork(); err != nil {
		return d, err
	}
	name := C.CString(s)
	defer C.free(unsafe.Pointer(name))
	err = check(C.fdb_create_database_from_connection_string(name, &d.ptr))
	return d, err
}

// SetTransactionTimeout limits how long each transaction takes.
func (d Database) SetTransactionTimeout(milliseconds int64) error {
	v := number(milliseconds)
	return check(C.fdb_database_set_option(d.ptr, C.FDB_DB_OPTION_TRANSACTION_TIMEOUT, pointer(v), C.int(len(v))))
}
