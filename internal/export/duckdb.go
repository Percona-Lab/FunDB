package export

/*
#cgo LDFLAGS: -ldl
#include <dlfcn.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

// The part of DuckDB's C interface that is needed here. The library is loaded when the first
// database is written, so that FunDB runs without it.

typedef struct { void *hidden[16]; } fundb_duck_result; // duckdb_result, and more than enough

typedef struct {
	const char *(*library_version)(void);
	int (*open)(const char *, void **);
	void (*close)(void **);
	int (*connect)(void *, void **);
	void (*disconnect)(void **);
	int (*query)(void *, const char *, fundb_duck_result *);
	const char *(*result_error)(fundb_duck_result *);
	void (*destroy_result)(fundb_duck_result *);
	int (*appender_create)(void *, const char *, const char *, const char *, void **);
	const char *(*appender_error)(void *);
	int (*appender_close)(void *);
	int (*appender_destroy)(void **);
	int (*append_chunk)(void *, void *);
	void *(*create_type)(int);
	void *(*create_decimal)(uint8_t, uint8_t);
	void (*destroy_type)(void **);
	void *(*create_chunk)(void **, uint64_t);
	void (*destroy_chunk)(void **);
	void (*reset_chunk)(void *);
	void *(*chunk_vector)(void *, uint64_t);
	void (*chunk_size)(void *, uint64_t);
	void *(*vector_data)(void *);
	void (*vector_writable)(void *);
	uint64_t *(*vector_validity)(void *);
	void (*vector_text)(void *, uint64_t, const char *, uint64_t);
	uint64_t (*vector_size)(void);
} fundb_duck;

static fundb_duck *fundb_duck_load(const char *path, char **error) {
	void *lib = dlopen(path, RTLD_NOW | RTLD_LOCAL);
	if (!lib) {
		*error = strdup(dlerror());
		return NULL;
	}
	fundb_duck *d = calloc(1, sizeof *d);
	const char *missing = NULL;
#define FIND(member, name) if (!(*(void **)&d->member = dlsym(lib, "duckdb_" name))) missing = name
	FIND(library_version, "library_version");
	FIND(open, "open");
	FIND(close, "close");
	FIND(connect, "connect");
	FIND(disconnect, "disconnect");
	FIND(query, "query");
	FIND(result_error, "result_error");
	FIND(destroy_result, "destroy_result");
	FIND(appender_create, "appender_create_ext");
	FIND(appender_error, "appender_error");
	FIND(appender_close, "appender_close");
	FIND(appender_destroy, "appender_destroy");
	FIND(append_chunk, "append_data_chunk");
	FIND(create_type, "create_logical_type");
	FIND(create_decimal, "create_decimal_type");
	FIND(destroy_type, "destroy_logical_type");
	FIND(create_chunk, "create_data_chunk");
	FIND(destroy_chunk, "destroy_data_chunk");
	FIND(reset_chunk, "data_chunk_reset");
	FIND(chunk_vector, "data_chunk_get_vector");
	FIND(chunk_size, "data_chunk_set_size");
	FIND(vector_data, "vector_get_data");
	FIND(vector_writable, "vector_ensure_validity_writable");
	FIND(vector_validity, "vector_get_validity");
	FIND(vector_text, "vector_assign_string_element_len");
	FIND(vector_size, "vector_size");
#undef FIND
	if (missing) {
		*error = malloc(128);
		strcpy(*error, "it has no function duckdb_");
		strcat(*error, missing);
		free(d);
		dlclose(lib);
		return NULL;
	}
	return d;
}

static const char *fundb_duck_version(fundb_duck *d) { return d->library_version(); }
static int fundb_duck_open(fundb_duck *d, void **db, void **con) {
	if (d->open(NULL, db)) return 1;
	return d->connect(*db, con);
}
static void fundb_duck_shut(fundb_duck *d, void **db, void **con) {
	if (*con) d->disconnect(con);
	if (*db) d->close(db);
}
// Returns the error, which has to be freed, or NULL.
static char *fundb_duck_query(fundb_duck *d, void *con, const char *q) {
	fundb_duck_result r;
	memset(&r, 0, sizeof r);
	char *error = NULL;
	if (d->query(con, q, &r)) {
		const char *e = d->result_error(&r);
		error = strdup(e ? e : "unknown error");
	}
	d->destroy_result(&r);
	return error;
}
static int fundb_duck_appender(fundb_duck *d, void *con, const char *catalog, const char *table, void **a) {
	return d->appender_create(con, catalog, "main", table, a);
}
static const char *fundb_duck_appender_error(fundb_duck *d, void *a) { return a ? d->appender_error(a) : NULL; }
static int fundb_duck_append(fundb_duck *d, void *a, void *chunk, uint64_t n) {
	d->chunk_size(chunk, n);
	int r = d->append_chunk(a, chunk);
	d->reset_chunk(chunk);
	return r;
}
static int fundb_duck_appender_close(fundb_duck *d, void *a) { return d->appender_close(a); }
static void fundb_duck_appender_destroy(fundb_duck *d, void **a) { d->appender_destroy(a); }
static void *fundb_duck_type(fundb_duck *d, int id, int width, int scale) {
	return width ? d->create_decimal(width, scale) : d->create_type(id);
}
static void *fundb_duck_chunk(fundb_duck *d, void **types, uint64_t n) {
	void *c = d->create_chunk(types, n);
	for (uint64_t i = 0; i < n; i++) d->destroy_type(&types[i]);
	return c;
}
static void fundb_duck_chunk_destroy(fundb_duck *d, void **c) { d->destroy_chunk(c); }
static void *fundb_duck_vector(fundb_duck *d, void *c, uint64_t i) { return d->chunk_vector(c, i); }
static void *fundb_duck_data(fundb_duck *d, void *v) { return d->vector_data(v); }
static uint64_t *fundb_duck_validity(fundb_duck *d, void *v) {
	d->vector_writable(v);
	return d->vector_validity(v);
}
static void fundb_duck_text(fundb_duck *d, void *v, uint64_t i, const char *s, uint64_t n) { d->vector_text(v, i, s, n); }
static uint64_t fundb_duck_size(fundb_duck *d) { return d->vector_size(); }
*/
import "C"

import (
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"unsafe"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file writes a DuckDB database with one table. Only DuckDB itself can do that, so its
// library makes the file in a directory of this machine, from where it goes to its place.

// storageVersion is that of the format: DuckDB can read it from this version on.
const storageVersion = "v1.2.0"

var (
	ducksMu sync.Mutex
	ducks   = map[string]*C.fundb_duck{}
)

func loadDuckDB(path string) (*C.fundb_duck, error) {
	names := []string{path}
	if path == "" {
		names = []string{"libduckdb.so", "/usr/local/lib/libduckdb.so", "/usr/lib/libduckdb.so"}
	}
	ducksMu.Lock()
	defer ducksMu.Unlock()
	reason := ""
	for _, n := range names {
		if d := ducks[n]; d != nil {
			return d, nil
		}
		name, why := C.CString(n), (*C.char)(nil)
		d := C.fundb_duck_load(name, &why)
		C.free(unsafe.Pointer(name))
		if d == nil {
			reason = C.GoString(why)
			C.free(unsafe.Pointer(why))
			continue
		}
		var major, minor int
		v := C.GoString(C.fundb_duck_version(d))
		if _, err := fmt.Sscanf(v, "v%d.%d", &major, &minor); err != nil || major < 1 || major == 1 && minor < 2 {
			return nil, fmt.Errorf("DuckDB 1.2 or later is needed, and this is %s", v)
		}
		ducks[n] = d
		return d, nil
	}
	return nil, errors.New("the format needs the library of DuckDB, which cannot be loaded; see the option -duckdb-library: " + reason)
}

type duckWriter struct {
	to       io.Writer
	columns  []Column
	lost     *int64
	dir      string
	file     string
	d        *C.fundb_duck
	db, con  unsafe.Pointer
	appender unsafe.Pointer
	chunk    unsafe.Pointer
	vectors  []duckVector
	most, n  int
	sent     int64
}

type duckVector struct {
	vector, data unsafe.Pointer
	valid        []uint64 // nil if there is no NULL yet
	unit         int      // bytes of a value, 0 for texts
}

// The numbers of DuckDB's types.
var duckTypes = map[Type][3]any{ // number, name, bytes
	String: {17, "VARCHAR", 0}, JSON: {17, "JSON", 0}, Binary: {18, "BLOB", 0},
	Float: {10, "FLOAT", 4}, Double: {11, "DOUBLE", 8},
	Date: {13, "DATE", 4}, Datetime: {12, "TIMESTAMP", 8}, Timestamp: {31, "TIMESTAMPTZ", 8}, Time: {14, "TIME", 8},
}

func duckType(c *Column) (id int, name string, unit int) {
	switch {
	case c.Type == Decimal && c.Precision > 38: // more than a DECIMAL has there
		return 17, "VARCHAR", 0
	case c.Type == Decimal:
		unit = 16
		switch {
		case c.Precision <= 4:
			unit = 2
		case c.Precision <= 9:
			unit = 4
		case c.Precision <= 18:
			unit = 8
		}
		return 0, fmt.Sprintf("DECIMAL(%d,%d)", max(c.Precision, 1), c.Scale), unit
	case c.Type >= Int8 && c.Type <= Int64:
		n := int(c.Type - Int8)
		name = [...]string{"TINYINT", "SMALLINT", "INTEGER", "BIGINT"}[n]
		if c.Unsigned {
			return 6 + n, "U" + name, 1 << n
		}
		return 2 + n, name, 1 << n
	}
	t := duckTypes[c.Type]
	return t[0].(int), t[1].(string), t[2].(int)
}

func duckName(s string) string { return `"` + strings.ReplaceAll(s, `"`, `""`) + `"` }

func newDuckDB(to io.Writer, columns []Column, o Options, lost *int64) (w *duckWriter, err error) {
	w = &duckWriter{to: to, columns: columns, lost: lost}
	defer func() {
		if err != nil {
			w.stop()
			w = nil
		}
	}()
	if w.d, err = loadDuckDB(o.Library); err != nil {
		return w, err
	}
	if w.dir, err = os.MkdirTemp(o.Spool, "fundb-export-"); err != nil {
		return w, err
	}
	w.file = filepath.Join(w.dir, "file.duckdb")
	if C.fundb_duck_open(w.d, &w.db, &w.con) != 0 {
		return w, errors.New("DuckDB does not start")
	}
	text := func(s string) string { return "'" + strings.ReplaceAll(s, "'", "''") + "'" }
	if err = w.query("SET autoinstall_known_extensions = false; SET autoload_known_extensions = false; SET temp_directory = " + text(filepath.Join(w.dir, "tmp")) +
		fmt.Sprintf("; SET threads = %d; SET memory_limit = '%dMB'", max(runtime.GOMAXPROCS(0)/4, 1), max(o.Memory>>20, 256))); err != nil {
		return w, err
	}
	if err = w.query("ATTACH " + text(w.file) + " AS out (STORAGE_VERSION '" + storageVersion + "')"); err != nil {
		return w, err
	}
	create := func(json string) error {
		var list []string
		for i := range columns {
			_, name, _ := duckType(&columns[i])
			if name == "JSON" {
				name = json
			}
			list = append(list, duckName(columns[i].Name)+" "+name)
		}
		return w.query("CREATE TABLE out." + duckName(o.Table) + " (" + strings.Join(list, ", ") + ")")
	}
	if err = create("JSON"); err != nil { // the library can lack the extension for it
		if again := create("VARCHAR"); again != nil {
			return w, err
		}
	}
	catalog, table := C.CString("out"), C.CString(o.Table)
	defer C.free(unsafe.Pointer(catalog))
	defer C.free(unsafe.Pointer(table))
	if C.fundb_duck_appender(w.d, w.con, catalog, table, &w.appender) != 0 {
		return w, w.appending()
	}
	types := (*[1 << 16]unsafe.Pointer)(C.calloc(C.size_t(len(columns)), C.size_t(unsafe.Sizeof(w.db))))[:len(columns):len(columns)]
	defer C.free(unsafe.Pointer(&types[0]))
	w.vectors = make([]duckVector, len(columns))
	for i := range columns {
		c := &columns[i]
		id, _, unit := duckType(c)
		width := 0
		if id == 0 {
			width = max(c.Precision, 1)
		}
		types[i], w.vectors[i].unit = C.fundb_duck_type(w.d, C.int(id), C.int(width), C.int(c.Scale)), unit
	}
	w.chunk = C.fundb_duck_chunk(w.d, &types[0], C.uint64_t(len(columns)))
	if w.most = int(C.fundb_duck_size(w.d)); w.chunk == nil || w.most == 0 {
		return w, errors.New("DuckDB cannot hold these columns")
	}
	w.look()
	return w, nil
}

// look finds where the vectors have their data.
func (w *duckWriter) look() {
	for i := range w.vectors {
		v := &w.vectors[i]
		v.vector = C.fundb_duck_vector(w.d, w.chunk, C.uint64_t(i))
		v.data, v.valid = C.fundb_duck_data(w.d, v.vector), nil
	}
}

func (w *duckWriter) query(q string) error {
	text := C.CString(q)
	defer C.free(unsafe.Pointer(text))
	if e := C.fundb_duck_query(w.d, w.con, text); e != nil {
		defer C.free(unsafe.Pointer(e))
		return errors.New("DuckDB: " + C.GoString(e))
	}
	return nil
}

func (w *duckWriter) appending() error {
	text := "it does not take the rows"
	if e := C.fundb_duck_appender_error(w.d, w.appender); e != nil {
		text = C.GoString(e)
	}
	return errors.New("DuckDB: " + text)
}

func (w *duckWriter) write(vals []store.Value) error {
	for i, v := range vals {
		if err := w.put(&w.vectors[i], &w.columns[i], v); err != nil {
			return err
		}
	}
	if w.n++; w.n == w.most {
		return w.flush()
	}
	return nil
}

func (w *duckWriter) put(to *duckVector, c *Column, v store.Value) (err error) {
	null := v.IsNull()
	var n uint64
	switch {
	case null:
	case to.unit == 0:
		s := v.String()
		if c.Geometry {
			_, s = wkbOf(v)
		}
		if c.Type == Decimal {
			if d, ok := v.ToDecimal(); ok {
				s = d.Rescale(c.Scale).String()
			}
		}
		if len(s) > 1<<31 {
			return errTooLarge
		}
		C.fundb_duck_text(w.d, to.vector, C.uint64_t(w.n), (*C.char)(unsafe.Pointer(unsafe.StringData(s))), C.uint64_t(len(s)))
		return nil
	case c.Type == Float || c.Type == Double:
		n = floatBits(c, v)
	case c.Type == Decimal:
		small, large, err := decimalOf(c, v)
		if err != nil {
			return err
		}
		if to.unit == 16 {
			var room [16]byte
			b := appendFixed(room[:0], small, large, 16)
			for k := range 16 { // the lowest byte is first here
				*(*byte)(unsafe.Add(to.data, 16*w.n+k)) = b[15-k]
			}
			return nil
		}
		n = uint64(small)
	case c.Type == Date, c.Type == Datetime, c.Type == Timestamp, c.Type == Time:
		var t int64
		switch c.Type {
		case Date:
			t, null = daysOf(v)
		case Time:
			t, null = clockOf(v)
		default:
			t, null = microsOf(v)
		}
		if null {
			*w.lost++
		}
		n = uint64(t)
	default:
		if n, err = integerOf(c, v); err != nil {
			return err
		}
	}
	if null {
		if to.valid == nil {
			p := C.fundb_duck_validity(w.d, to.vector)
			to.valid = unsafe.Slice((*uint64)(unsafe.Pointer(p)), (w.most+63)/64)
		}
		to.valid[w.n/64] &^= 1 << (w.n % 64)
		return nil
	}
	at := unsafe.Add(to.data, to.unit*w.n)
	switch to.unit {
	case 1:
		*(*uint8)(at) = uint8(n)
	case 2:
		*(*uint16)(at) = uint16(n)
	case 4:
		*(*uint32)(at) = uint32(n)
	default:
		*(*uint64)(at) = n
	}
	return nil
}

func (w *duckWriter) flush() error {
	if w.n == 0 {
		return nil
	}
	n := w.n
	w.n = 0
	if C.fundb_duck_append(w.d, w.appender, w.chunk, C.uint64_t(n)) != 0 {
		return w.appending()
	}
	w.look()
	return nil
}

func (w *duckWriter) size() int64 { return w.sent }

func (w *duckWriter) finish() error {
	if err := w.flush(); err != nil {
		return err
	}
	if C.fundb_duck_appender_close(w.d, w.appender) != 0 {
		return w.appending()
	}
	if err := w.query("CHECKPOINT out"); err != nil {
		return err
	}
	if err := w.query("DETACH out"); err != nil {
		return err
	}
	w.shut()
	f, err := os.Open(w.file)
	if err == nil {
		w.sent, err = io.Copy(w.to, f)
		f.Close()
	}
	w.stop()
	return err
}

func (w *duckWriter) shut() {
	if w.chunk != nil {
		C.fundb_duck_chunk_destroy(w.d, &w.chunk)
	}
	if w.appender != nil {
		C.fundb_duck_appender_destroy(w.d, &w.appender)
	}
	if w.d != nil {
		C.fundb_duck_shut(w.d, &w.db, &w.con)
	}
	w.chunk, w.appender = nil, nil
}

func (w *duckWriter) stop() {
	w.shut()
	if w.dir != "" {
		os.RemoveAll(w.dir)
		w.dir = ""
	}
}
