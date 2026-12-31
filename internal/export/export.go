// Package export writes the rows of a query to files: text and CSV, compressed or not,
// Parquet and DuckDB databases, in a directory or in storage with the protocol of S3.
//
// Rows are written as they come. What is kept in memory is a row group of Parquet, the
// parts of an upload that are under way and little else, whatever the size of the result.
// An export that fails leaves nothing behind.
package export

import (
	"errors"
	"fmt"
	"io"
	"path"
	"strings"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Format is what is in a file.
type Format string

// The formats.
const (
	Text    Format = "TEXT" // of MySQL's INTO OUTFILE
	CSV     Format = "CSV"  // RFC 4180
	Parquet Format = "PARQUET"
	DuckDB  Format = "DUCKDB"
	Dump    Format = "DUMP" // the bytes of a single row
)

// Compression of files, or of the pages in a Parquet file.
type Compression string

// The kinds of compression. The empty one stands for what is usual for the file.
const (
	None   Compression = "NONE"
	Gzip   Compression = "GZIP"
	Zstd   Compression = "ZSTD"
	Snappy Compression = "SNAPPY" // Parquet only
)

// Type is that of a column, as far as formats distinguish them.
type Type uint8

// The types.
const (
	String Type = iota
	Binary
	JSON
	Int8
	Int16
	Int32
	Int64
	Float
	Double
	Decimal
	Date
	Datetime  // on the clock of whoever has stored it
	Timestamp // a point in time
	Time
)

// Column describes a column of the result.
type Column struct {
	Name     string
	Type     Type
	Unsigned bool
	// Precision is how many digits a Decimal has, Scale how many of them follow the point.
	Precision, Scale int
	// Number tells that the text formats treat it as a number, which needs no quotes. That
	// is not so for BIT, which has a text of bytes.
	Number bool
	// Geometry tells that the values are geometries as MySQL stores them. The formats with
	// types have them as WKB, without the SRID before it.
	Geometry bool
	// Width is that of a field in a text without separators, or -1 if a column of long
	// texts needs all the room.
	Width int
}

// Options say what the files are like.
type Options struct {
	Format      Format
	Compression Compression
	Level       int // of the compression, 0 for the usual one
	Header      bool
	Fields      Fields
	Table       string // name of the table in a DuckDB file
	// MaxSize is after how many bytes the next file begins, 0 for a single file.
	MaxSize int64
	// Memory is how much a row group may take before it is written.
	Memory int64
	// Library is where libduckdb is, "" for the usual places, and Spool the directory in
	// which such a file is made.
	Library, Spool string
	// Manifest is the name of a file that tells which files there are, "" for none, and
	// List returns its content.
	Manifest string
	List     func(names []string) []byte
}

// Target is a place for files.
type Target interface {
	// Create begins a file. It fails with ErrExists if there is one and may not be replaced.
	Create(name string) (File, error)
}

// File is a file that is being written. Nobody has to call Close or Commit after an
// error, but Abort.
type File interface {
	io.Writer
	// Close writes what is left. All that can fail for lack of space, or because of the
	// other side, does so here.
	Close() error
	// Commit makes the file appear, if it has not already.
	Commit() error
	// Abort removes the file, even after Commit.
	Abort()
}

var (
	// ErrExists tells that there is a file with this name.
	ErrExists = errors.New("the file exists already")
	errOneRow = errors.New("the result consisted of more than one row")
)

// Error is what went wrong with a file.
type Error struct {
	Name string
	Err  error
}

func (e *Error) Error() string { return "'" + e.Name + "': " + e.Err.Error() }
func (e *Error) Unwrap() error { return e.Err }

// rowWriter puts rows into one file.
type rowWriter interface {
	write(vals []store.Value) error
	// size is about how large the file has become.
	size() int64
	// finish writes all that is left, but does not close the file.
	finish() error
	// stop gives up.
	stop()
}

// Writer writes the rows of one result.
type Writer struct {
	Rows int64
	// Lost counts dates and times that have no equivalent in the format and were written
	// as NULL.
	Lost int64

	name    string
	target  Target
	columns []Column
	opts    Options
	files   []written
	list    File // the manifest
	now     rowWriter
}

type written struct {
	name string
	File
	rows, size int64
}

// NewWriter begins an export.
func NewWriter(t Target, name string, columns []Column, o Options) (*Writer, error) {
	w := &Writer{name: name, target: t, columns: columns, opts: o}
	if o.Format == Parquet || o.Format == DuckDB {
		w.columns = distinctNames(columns)
	}
	if o.Manifest != "" { // if that is not possible, better know it now
		f, err := t.Create(o.Manifest)
		if err != nil {
			return nil, &Error{o.Manifest, err}
		}
		w.list = f
	}
	if err := w.next(); err != nil {
		w.Abort()
		return nil, err
	}
	return w, nil
}

// distinctNames gives each column a name of its own, whatever its case.
func distinctNames(columns []Column) []Column {
	out, seen := append([]Column{}, columns...), map[string]bool{}
	for i := range out {
		base := out[i].Name
		if base == "" {
			base = fmt.Sprintf("column_%d", i+1)
		}
		name := base
		for n := 1; seen[strings.ToLower(name)]; n++ {
			name = fmt.Sprintf("%s_%d", base, n)
		}
		seen[strings.ToLower(name)], out[i].Name = true, name
	}
	return out
}

// extensions are those that remain at the end of the name of a part.
var extensions = []string{".gz", ".gzip", ".zst", ".zstd", ".csv", ".tsv", ".txt", ".parquet"}

// PartName returns the name of a file if there are several: name.part_00000, but with the
// usual extensions at the end.
func PartName(name string, n int) string {
	base, end := name, ""
	for found := true; found; {
		found = false
		for _, e := range extensions {
			if strings.HasSuffix(strings.ToLower(base), e) && len(path.Base(base)) > len(e) {
				base, end, found = base[:len(base)-len(e)], base[len(base)-len(e):]+end, true
			}
		}
	}
	return fmt.Sprintf("%s.part_%05d%s", base, n, end)
}

func (w *Writer) next() error {
	name := w.name
	if w.opts.MaxSize > 0 {
		name = PartName(name, len(w.files))
	}
	f, err := w.target.Create(name)
	if err != nil {
		return &Error{name, err}
	}
	w.files = append(w.files, written{name: name, File: f})
	w.now, err = w.open(f)
	return w.wrap(err)
}

func (w *Writer) wrap(err error) error {
	if err == nil {
		return nil
	}
	return &Error{w.files[len(w.files)-1].name, err}
}

func (w *Writer) open(f io.Writer) (rowWriter, error) {
	switch w.opts.Format {
	case Parquet:
		return newParquet(f, w.columns, w.opts, &w.Lost)
	case DuckDB:
		d, err := newDuckDB(f, w.columns, w.opts, &w.Lost)
		if err != nil {
			return nil, err // d is not nil as a rowWriter
		}
		return d, nil
	}
	out, err := compressed(f, w.opts.Compression, w.opts.Level)
	if err != nil {
		return nil, err
	}
	if w.opts.Format == Dump {
		return &dumpWriter{out: out}, nil
	}
	return newText(out, w.columns, w.opts)
}

// Write writes a row. It does not keep vals.
func (w *Writer) Write(vals []store.Value) error {
	if w.opts.MaxSize > 0 && w.now.size() >= w.opts.MaxSize && w.files[len(w.files)-1].rows > 0 {
		if err := w.end(); err != nil {
			return err
		}
		if err := w.next(); err != nil {
			return err
		}
	}
	w.Rows++
	w.files[len(w.files)-1].rows++
	return w.wrap(w.now.write(vals))
}

func (w *Writer) end() error {
	f := &w.files[len(w.files)-1]
	now := w.now
	w.now = nil
	if err := now.finish(); err != nil {
		now.stop()
		return &Error{f.name, err}
	}
	f.size = now.size()
	if err := f.Close(); err != nil {
		return &Error{f.name, err}
	}
	return nil
}

// Close writes all that is left.
func (w *Writer) Close() error { return w.end() }

// Commit makes the files appear, and then the manifest, if there is to be one.
func (w *Writer) Commit() error {
	var names []string
	for _, f := range w.files {
		if err := f.Commit(); err != nil {
			return &Error{f.name, err}
		}
		names = append(names, f.name)
	}
	if w.list == nil {
		return nil
	}
	_, err := w.list.Write(w.opts.List(names))
	if err == nil {
		err = w.list.Close()
	}
	if err == nil {
		err = w.list.Commit()
	}
	if err != nil {
		return &Error{w.opts.Manifest, err}
	}
	return nil
}

// Abort removes everything that was written.
func (w *Writer) Abort() {
	if w.now != nil {
		w.now.stop()
		w.now = nil
	}
	for _, f := range w.files {
		f.Abort()
	}
	if w.list != nil {
		w.list.Abort()
	}
	w.files, w.list = nil, nil
}

// Files returns how many files there are.
func (w *Writer) Files() int { return len(w.files) }

// IsTooManyRows tells whether err is that of a Dump with more than one row.
func IsTooManyRows(err error) bool { return errors.Is(err, errOneRow) }

type dumpWriter struct {
	out  *packer
	rows int
}

func (d *dumpWriter) write(vals []store.Value) error {
	if d.rows++; d.rows > 1 {
		return errOneRow
	}
	for _, v := range vals {
		text := "\x00"
		if !v.IsNull() {
			text = v.String()
		}
		if _, err := io.WriteString(d.out, text); err != nil {
			return err
		}
	}
	return nil
}

func (d *dumpWriter) size() int64   { return d.out.size() }
func (d *dumpWriter) finish() error { return d.out.finish() }
func (d *dumpWriter) stop()         { d.out.stop() }
