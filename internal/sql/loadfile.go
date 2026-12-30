package sql

import (
	"bytes"
	"io"
)

// This file takes the lines and fields of LOAD DATA apart, by the same rules as MySQL,
// also for files that do not quite follow their own format.

// loadFormat is what FIELDS and LINES say.
type loadFormat struct {
	field, line, start string
	enclosed, escaped  int // a byte, or -1
	charset            string
}

// loadField is one of a line.
type loadField struct {
	text string
	null bool
}

// loadLine is one line. extra tells that there is more in it than fields were asked for.
type loadLine struct {
	fields []loadField
	extra  bool
}

type loadReader struct {
	loadFormat
	r        io.Reader
	buf      []byte
	at, end  int
	eof      bool
	err      error
	waits    func() // called before a read that may take a while
	size     int64  // bytes read
	ended    bool   // the last field was that of its line
	starting bool   // at the beginning of a line
	text     []byte
}

func newLoadReader(r io.Reader, f loadFormat, waits func()) *loadReader {
	if f.line == f.field {
		f.line = "" // a line ends after its last field
	}
	return &loadReader{loadFormat: f, r: r, buf: make([]byte, 64<<10), waits: waits, starting: f.start != ""}
}

const endOfFile = -1

func (l *loadReader) more() bool {
	if l.eof {
		return false
	}
	l.waits()
	copy(l.buf, l.buf[l.at:l.end])
	l.at, l.end = 0, l.end-l.at
	for {
		n, err := l.r.Read(l.buf[l.end:])
		l.end += n
		l.size += int64(n)
		if err != nil {
			l.eof = true
			if err != io.EOF {
				l.err = err
			}
		}
		if n > 0 || err != nil {
			return n > 0
		}
	}
}

func (l *loadReader) get() int {
	if l.at == l.end && !l.more() {
		return endOfFile
	}
	l.at++
	return int(l.buf[l.at-1])
}

// follows skips the rest of a mark whose first byte was read, if that comes next.
func (l *loadReader) follows(mark string) bool {
	rest := mark[1:]
	for l.end-l.at < len(rest) {
		if !l.more() {
			return false
		}
	}
	if string(l.buf[l.at:l.at+len(rest)]) != rest {
		return false
	}
	l.at += len(rest)
	return true
}

func opens(mark string, c int) bool { return mark != "" && int(mark[0]) == c }

// special has the bytes that are more than themselves within a field.
func (l *loadReader) special(within bool) string {
	var b []byte
	if l.escaped >= 0 {
		b = append(b, byte(l.escaped))
	}
	if within {
		return string(append(b, byte(l.enclosed)))
	}
	for _, m := range []string{l.field, l.line} {
		if m != "" {
			b = append(b, m[0])
		}
	}
	return string(b)
}

// next reads a field. ok is false if there is none.
func (l *loadReader) next() (f loadField, ok bool) {
	if l.ended {
		return f, false
	}
	if l.starting {
		l.starting = false
		for {
			c := l.get()
			if c == endOfFile {
				l.ended = true
				return f, false
			}
			if opens(l.start, c) && l.follows(l.start) {
				break
			}
		}
	}
	first := l.get()
	if first == endOfFile {
		l.ended = true
		return f, false
	}
	l.text = l.text[:0]
	null, enclosed := false, first == l.enclosed
	if !enclosed {
		l.at--
	}
	special := l.special(enclosed)
	done := func(isEnclosed bool) (loadField, bool) {
		f := loadField{text: string(l.text)}
		f.null = len(l.text) == 1 && null || !isEnclosed && l.enclosed >= 0 && f.text == "NULL"
		return f, true
	}
	for {
		if n := bytes.IndexAny(l.buf[l.at:l.end], special); special == "" || n < 0 {
			l.text = append(l.text, l.buf[l.at:l.end]...)
			l.at = l.end
		} else {
			l.text = append(l.text, l.buf[l.at:l.at+n]...)
			l.at += n
		}
		c := l.get()
		if c == endOfFile {
			break
		}
		if c == l.escaped {
			if c = l.get(); c == endOfFile {
				l.text = append(l.text, byte(l.escaped))
				break
			}
			if l.escaped != l.enclosed || c == l.escaped {
				switch c {
				case '0':
					c = 0
				case 'b':
					c = '\b'
				case 'n':
					c = '\n'
				case 'r':
					c = '\r'
				case 't':
					c = '\t'
				case 'Z':
					c = 26
				case 'N':
					null = true
				}
				l.text = append(l.text, byte(c))
				continue
			}
			l.at--
			c = l.escaped
		}
		switch {
		case !enclosed && opens(l.line, c) && l.follows(l.line):
			l.ended = true
			return done(false)
		case enclosed && c == l.enclosed:
			c2 := l.get()
			switch {
			case c2 == l.enclosed: // twice for once
				l.text = append(l.text, byte(c))
				continue
			case c2 == endOfFile || opens(l.line, c2) && l.follows(l.line):
				l.ended = true
				return done(true)
			case opens(l.field, c2) && l.follows(l.field):
				return done(true)
			}
			l.at--
		case !enclosed && opens(l.field, c) && l.follows(l.field):
			return done(false)
		}
		l.text = append(l.text, byte(c))
	}
	l.ended = true
	if enclosed { // it has no end: the mark at the beginning is part of it
		l.text = append([]byte{byte(l.enclosed)}, l.text...)
	}
	return done(false)
}

// skip goes on to the next line. more tells that there was something left in this one, end
// that there is none.
func (l *loadReader) skip() (more, end bool) {
	l.starting = l.start != ""
	if l.ended || l.eof && l.at == l.end {
		l.ended = false
		return false, l.eof && l.at == l.end
	}
	if l.line == "" {
		return false, false
	}
	for {
		c := l.get()
		switch {
		case c == endOfFile:
			return more, true
		case c == l.escaped:
			more = true
			if l.get() == endOfFile {
				return more, true
			}
			continue
		case opens(l.line, c) && l.follows(l.line):
			return more, false
		}
		more = true
	}
}

// read returns the next line, with at most n fields.
func (l *loadReader) read(n int) (line loadLine, ok bool) {
	line.fields = make([]loadField, 0, n)
	for len(line.fields) < n {
		f, found := l.next()
		if !found {
			break
		}
		line.fields = append(line.fields, f)
	}
	if len(line.fields) == 0 && n > 0 {
		return line, false
	}
	line.extra, _ = l.skip()
	return line, l.err == nil
}
