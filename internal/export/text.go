package export

import (
	"math"
	"slices"
	"strings"
	"unicode/utf8"

	"golang.org/x/text/encoding/charmap"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Fields are the options of MySQL's INTO OUTFILE.
type Fields struct {
	Terminator string
	Enclosed   int // a byte, or -1
	Optionally bool
	Escaped    int // the same
	Start, End string
	// Charset is what texts are converted to: utf8mb4, utf8mb3, latin1, ascii or binary.
	Charset string
	// Unconvertible is told about texts that have characters which Charset lacks, from the
	// first of them on.
	Unconvertible func(column string, text string)
}

// textWriter writes the format of INTO OUTFILE, or CSV. LOAD DATA with the same options
// reads the former.
type textWriter struct {
	out     *packer
	columns []Column
	Fields
	csv     bool
	fixed   bool // no separators, but fields of a fixed width
	buf     []byte
	special [256]bool // characters that are escaped in fields without quotes
	inside  [256]bool // and in those with them
	// A quote that would mean something else after the escape character, such as n, is
	// doubled instead.
	double  int
	numeric bool // numbers can have special characters too
}

// escapes are the characters with a meaning after the escape character.
const escapes = "ntrb0ZN"

// numeric are those of numbers.
const numeric = ".0123456789e+-"

// Ambiguous tells that LOAD DATA could misread a file with these separators.
func (f *Fields) Ambiguous(columns []Column) bool {
	first := f.Terminator
	if f.Enclosed >= 0 {
		first = string([]byte{byte(f.Enclosed)})
	}
	numbers := slices.ContainsFunc(columns, func(c Column) bool { return c.Number })
	texts := slices.ContainsFunc(columns, func(c Column) bool { return !c.Number })
	of := func(s, set string) bool { return s != "" && strings.IndexByte(set, s[0]) >= 0 }
	return f.Enclosed < 0 && of(first, escapes) && (texts || of(first, numeric)) ||
		(f.Optionally || f.Enclosed < 0) && numbers && of(f.Terminator, numeric)
}

func newText(out *packer, columns []Column, o Options) (*textWriter, error) {
	w := &textWriter{out: out, columns: columns, Fields: o.Fields, csv: o.Format == CSV, double: -1}
	if w.End == "" && !w.csv {
		w.End = w.Terminator
	}
	first := func(s string) int {
		if s == "" {
			return -1
		}
		return int(s[0])
	}
	if !w.csv {
		w.fixed = w.Terminator == "" && w.Enclosed < 0 && !slices.ContainsFunc(columns, func(c Column) bool { return c.Width < 0 })
		if w.Enclosed < 0 {
			w.Optionally = true
		}
		if w.Terminator == "" {
			w.Optionally = false
		}
		field := first(w.Terminator)
		mark := field // what ends a field, or its quotes
		if w.Enclosed >= 0 {
			mark = w.Enclosed
		}
		for _, c := range []int{w.Escaped, first(w.End), 0} {
			if c >= 0 {
				w.special[c], w.inside[c] = true, true
			}
		}
		if field >= 0 { // there is no way to write an ambiguous one, and MySQL leaves it as it is
			w.special[field] = !w.Ambiguous(columns)
		}
		if w.Enclosed >= 0 {
			if w.inside[w.Enclosed] = true; strings.IndexByte(escapes, byte(w.Enclosed)) >= 0 {
				w.double = w.Enclosed
			}
		}
		w.numeric = mark >= 0 && strings.IndexByte(numeric, byte(mark)) >= 0
	}
	if o.Header {
		names := make([]store.Value, len(columns))
		texts := make([]Column, len(columns))
		for i, c := range columns {
			names[i], texts[i].Name = store.StringValue(c.Name), c.Name
		}
		w.columns = texts
		err := w.write(names)
		w.columns = columns
		return w, err
	}
	return w, nil
}

func (w *textWriter) write(vals []store.Value) error {
	b := append(w.buf[:0], w.Start...)
	for i, v := range vals {
		if i > 0 {
			b = append(b, w.Terminator...)
		}
		c := &w.columns[i]
		switch {
		case w.csv:
			b = w.quoted(b, c, v)
		case w.fixed:
			b = w.padded(b, c, v)
		default:
			b = w.field(b, c, v)
		}
	}
	b = append(b, w.End...)
	if w.buf = b; cap(b) > blockSize {
		w.buf = nil
	}
	_, err := w.out.Write(b)
	return err
}

func (w *textWriter) field(b []byte, c *Column, v store.Value) []byte {
	if v.IsNull() {
		if w.Escaped < 0 {
			return append(b, "NULL"...)
		}
		return append(b, byte(w.Escaped), 'N')
	}
	enclosed := w.Enclosed >= 0 && !(w.Optionally && c.Number)
	if enclosed {
		b = append(b, byte(w.Enclosed))
	}
	b = w.escape(b, w.convert(c, v), c, enclosed)
	if enclosed {
		b = append(b, byte(w.Enclosed))
	}
	return b
}

func (w *textWriter) escape(b []byte, s string, c *Column, enclosed bool) []byte {
	if w.Escaped < 0 || c.Number && !w.numeric {
		return append(b, s...)
	}
	special := &w.special
	if enclosed {
		special = &w.inside
	}
	from := 0
	for i := 0; i < len(s); i++ {
		if !special[s[i]] || s[i] >= utf8.RuneSelf && !c.bytes() && multibyte(w.Charset) {
			continue
		}
		b = append(b, s[from:i]...)
		switch {
		case enclosed && int(s[i]) == w.double:
			b = append(b, s[i], s[i])
		case s[i] == 0:
			b = append(b, byte(w.Escaped), '0')
		default:
			b = append(b, byte(w.Escaped), s[i])
		}
		from = i + 1
	}
	return append(b, s[from:]...)
}

// bytes tells whether the text of the column consists of bytes rather than characters, which
// is so with BIT too.
func (c *Column) bytes() bool { return c.Type == Binary || c.Type == Int64 && !c.Number }

// multibyte tells whether bytes above 127 are parts of characters.
func multibyte(charset string) bool { return strings.HasPrefix(charset, "utf8") || charset == "" }

func (w *textWriter) padded(b []byte, c *Column, v store.Value) []byte {
	s := ""
	if !v.IsNull() {
		s = w.convert(c, v)
	}
	s = s[:min(len(s), c.Width)]
	from := len(b)
	if b = append(b, s...); !v.IsNull() && w.Escaped >= 0 {
		b = w.escape(b[:from], s, c, false)
	}
	for n := len(s); n < c.Width; n++ {
		b = append(b, ' ')
	}
	return b
}

// quoted writes a field of CSV, with quotes if it needs them. NULL has none and differs in
// that from an empty text.
func (w *textWriter) quoted(b []byte, c *Column, v store.Value) []byte {
	if v.IsNull() {
		return b
	}
	s := w.convert(c, v)
	if s != "" && (c.Number || !strings.ContainsAny(s, "\"\r\n") && !strings.Contains(s, w.Terminator) && !strings.Contains(s, w.End)) {
		return append(b, s...)
	}
	b = append(b, '"')
	for i := range len(s) {
		if s[i] == '"' {
			b = append(b, '"')
		}
		b = append(b, s[i])
	}
	return append(b, '"')
}

// convert returns the text of v in the character set of the file.
func (w *textWriter) convert(c *Column, v store.Value) string {
	s := v.String()
	if c.Number || c.bytes() || w.Charset == "" || w.Charset == "binary" || w.Charset == "utf8mb4" {
		return s
	}
	last := rune(math.MaxInt32)
	switch w.Charset {
	case "ascii":
		last = utf8.RuneSelf - 1
	case "utf8mb3":
		last = 0xffff
	}
	latin := w.Charset == "latin1"
	plain := true
	for i := range len(s) {
		if s[i] >= utf8.RuneSelf {
			plain = false
			break
		}
	}
	if plain {
		return s
	}
	out, bad := make([]byte, 0, len(s)), -1
	for i, r := range s {
		if latin {
			if x, known := charmap.Windows1252.EncodeRune(r); known {
				out = append(out, x)
				continue
			}
		} else if r <= last {
			out = utf8.AppendRune(out, r)
			continue
		}
		if out = append(out, '?'); bad < 0 {
			bad = i
		}
	}
	if bad >= 0 && w.Unconvertible != nil {
		w.Unconvertible(c.Name, s[bad:])
	}
	return string(out)
}

func (w *textWriter) size() int64   { return w.out.size() }
func (w *textWriter) finish() error { return w.out.finish() }
func (w *textWriter) stop()         { w.out.stop() }
