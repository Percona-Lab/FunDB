package export

import "encoding/binary"

// thrift writes the compact protocol of Apache Thrift, which the headers and the footer of
// a Parquet file are in.
type thrift struct {
	b     []byte
	last  int   // number of the field before
	outer []int // the same for the structures around this one
}

// The types of that protocol.
const (
	thriftTrue   = 1
	thriftFalse  = 2
	thriftByte   = 3
	thriftI16    = 4
	thriftI32    = 5
	thriftI64    = 6
	thriftBinary = 8
	thriftList   = 9
	thriftStruct = 12
)

func (t *thrift) field(id int, kind byte) {
	if d := id - t.last; d > 0 && d < 16 {
		t.b = append(t.b, byte(d)<<4|kind)
	} else {
		t.b = binary.AppendVarint(append(t.b, kind), int64(id))
	}
	t.last = id
}

func (t *thrift) i16(id int, v int64) { t.field(id, thriftI16); t.b = binary.AppendVarint(t.b, v) }
func (t *thrift) i32(id int, v int64) { t.field(id, thriftI32); t.b = binary.AppendVarint(t.b, v) }
func (t *thrift) i64(id int, v int64) { t.field(id, thriftI64); t.b = binary.AppendVarint(t.b, v) }

func (t *thrift) i8(id int, v byte) { t.field(id, thriftByte); t.b = append(t.b, v) }

func (t *thrift) bool(id int, v bool) {
	if v {
		t.field(id, thriftTrue)
	} else {
		t.field(id, thriftFalse)
	}
}

func (t *thrift) text(id int, s string) { t.field(id, thriftBinary); t.string(s) }

func (t *thrift) string(s string) {
	t.b = append(binary.AppendUvarint(t.b, uint64(len(s))), s...)
}

// begin starts a structure, as field id or, with 0, as an element of a list.
func (t *thrift) begin(id int) {
	if id > 0 {
		t.field(id, thriftStruct)
	}
	t.outer, t.last = append(t.outer, t.last), 0
}

func (t *thrift) end() {
	t.b = append(t.b, 0)
	t.last, t.outer = t.outer[len(t.outer)-1], t.outer[:len(t.outer)-1]
}

func (t *thrift) list(id, n int, kind byte) {
	t.field(id, thriftList)
	if n < 15 {
		t.b = append(t.b, byte(n)<<4|kind)
	} else {
		t.b = binary.AppendUvarint(append(t.b, 0xf0|kind), uint64(n))
	}
}
