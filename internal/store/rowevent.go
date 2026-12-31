package store

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"math"
	"math/big"
	"math/bits"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"
)

// Row changes are logged in the format of MySQL's binary log, see binlog.go.
// Types of events, columns and JSON values have the numbers that MySQL gives them.

const (
	TableMapEvent   = 19
	writeRowsEvent  = 30
	updateRowsEvent = 31
	deleteRowsEvent = 32

	maxRowsEvent = 64 << 10 // bytes of a rows event, unless one row has more
)

// logged is what the binary log says about a table.
type logged struct {
	columns  []int     // positions of those that MySQL has too
	as       []*Column // what they are there
	types    []loggedType
	tableMap []byte
	bitmap   []byte // that marks all columns
	key      []byte // that marks the primary key, or bitmap if there is none
}

func marked(bitmap []byte, n int) bool { return bitmap[n/8]&(1<<(n%8)) != 0 }

type loggedType struct {
	typ   byte
	meta  []byte
	bytes int // of a length or of a number
}

var loggedTables sync.Map // *Table to *logged

func (t *Table) logged() *logged {
	if l, ok := loggedTables.Load(t); ok {
		return l.(*logged)
	}
	l := &logged{}
	for i, c := range t.Columns {
		if !c.Hidden && !c.Implicit {
			l.columns = append(l.columns, i)
			c = c.InMySQL()
			l.as = append(l.as, c)
			l.types = append(l.types, c.loggedType())
		}
	}
	l.bitmap = make([]byte, (len(l.columns)+7)/8)
	for i := range l.columns {
		l.bitmap[i/8] |= 1 << (i % 8)
	}
	l.key = make([]byte, len(l.bitmap))
	for _, i := range t.PrimaryKey {
		n := slices.Index(l.columns, i)
		if n < 0 {
			l.key = l.bitmap
			break
		}
		l.key[n/8] |= 1 << (n % 8)
	}
	l.tableMap = t.mapEvent(l)
	loggedTables.Store(t, l)
	return l
}

func (c *Column) loggedType() loggedType {
	number := func(typ byte, size int) loggedType { return loggedType{typ, nil, size} }
	size := c.Length
	if !c.Binary {
		size *= 4
	}
	prefix := 1
	if size > 255 {
		prefix = 2
	}
	fraction := func(typ byte) loggedType { return loggedType{typ, []byte{byte(c.Scale)}, 0} }
	switch c.Type {
	case TinyInt:
		return number(1, 1)
	case SmallInt:
		return number(2, 2)
	case IntType:
		return number(3, 4)
	case MediumInt:
		return number(9, 3)
	case BigInt:
		return number(8, 8)
	case YearType:
		return number(13, 1)
	case FloatType:
		return loggedType{4, []byte{4}, 4}
	case DoubleType:
		return loggedType{5, []byte{8}, 8}
	case DecimalType:
		return loggedType{246, []byte{byte(c.Length), byte(c.Scale)}, 0}
	case DateType:
		return number(10, 3)
	case DatetimeType:
		return fraction(18)
	case TimestampType:
		return fraction(17)
	case TimeType:
		return fraction(19)
	case Char:
		return loggedType{254, []byte{254 ^ byte(size&0x300>>4), byte(size)}, prefix}
	case Varchar:
		return loggedType{15, []byte{byte(size), byte(size >> 8)}, prefix}
	case Text:
		n := 4
		switch {
		case c.Length < 1<<8:
			n = 1
		case c.Length < 1<<16:
			n = 2
		case c.Length < 1<<24:
			n = 3
		}
		return loggedType{252, []byte{byte(n)}, n}
	case JSONType:
		return loggedType{245, []byte{4}, 4}
	case VectorType:
		return loggedType{242, []byte{4}, 4}
	case GeometryType:
		return loggedType{255, []byte{4}, 4}
	case EnumType:
		n := 1
		if len(c.Members) > 255 {
			n = 2
		}
		return loggedType{254, []byte{247, byte(n)}, n}
	case SetType:
		n := (len(c.Members) + 7) / 8
		if n > 4 {
			n = 8
		}
		return loggedType{254, []byte{248, byte(n)}, n}
	}
	// BIT
	return loggedType{16, []byte{byte(c.Length % 8), byte(c.Length / 8)}, (c.Length + 7) / 8}
}

// AppendLength appends n as a number of variable size, as in MySQL's protocol.
func AppendLength(b []byte, n uint64) []byte {
	switch {
	case n < 251:
		return append(b, byte(n))
	case n < 1<<16:
		return append(b, 252, byte(n), byte(n>>8))
	case n < 1<<24:
		return append(b, 253, byte(n), byte(n>>8), byte(n>>16))
	}
	return binary.LittleEndian.AppendUint64(append(b, 254), n)
}

func appendText(b []byte, s string) []byte { return append(AppendLength(b, uint64(len(s))), s...) }

func appendTableID(b []byte, id int64) []byte {
	return append(binary.LittleEndian.AppendUint32(b, uint32(id)), byte(id>>32), byte(id>>40))
}

// mapEvent returns the body of the TABLE_MAP event that precedes the rows, with
// all that binlog_row_metadata=FULL demands.
func (t *Table) mapEvent(l *logged) []byte {
	b := append(appendTableID(nil, t.ID), 1, 0)
	b = append(append(append(b, byte(len(t.Schema))), t.Schema...), 0)
	b = append(append(append(b, byte(len(t.Name))), t.Name...), 0)
	b = AppendLength(b, uint64(len(l.columns)))
	var meta, signs, charsets, listCharsets, names, sets, enums, shapes, visible, key []byte
	null := make([]byte, (len(l.columns)+7)/8)
	numbers, hides := 0, false
	bit := func(list []byte, i int, set bool) []byte { // from the highest one
		if i%8 == 0 {
			list = append(list, 0)
		}
		if set {
			list[i/8] |= 128 >> (i % 8)
		}
		return list
	}
	position := map[int]int{}
	for n, i := range l.columns {
		c, typ := l.as[n], l.types[n]
		position[i] = n
		b = append(b, typ.typ)
		meta = append(meta, typ.meta...)
		if !c.NotNull {
			null[n/8] |= 1 << (n % 8)
		}
		charset := uint64(63)
		if !c.Binary {
			charset = uint64(c.Collation.ID())
		}
		switch {
		case c.Type.IsText():
			charsets = AppendLength(charsets, charset)
		case c.Type.IsList():
			listCharsets = AppendLength(listCharsets, charset)
			list := &enums
			if c.Type == SetType {
				list = &sets
			}
			*list = AppendLength(*list, uint64(len(c.Members)))
			for _, m := range c.Members {
				*list = appendText(*list, m)
			}
		case c.Type.IsFloat() || c.Type == DecimalType || c.Type.IsInteger() && c.Type != YearType && c.Type != BitType:
			signs = bit(signs, numbers, c.Unsigned)
			numbers++
		case c.Type == GeometryType:
			shapes = AppendLength(shapes, uint64(c.Shape))
		}
		names = appendText(names, c.Name)
		visible = bit(visible, n, !c.Invisible)
		hides = hides || c.Invisible
	}
	b = appendText(b, string(meta))
	b = append(b, null...)
	for _, i := range t.PrimaryKey {
		if n, ok := position[i]; ok {
			key = AppendLength(key, uint64(n))
		}
	}
	if !hides {
		visible = nil
	}
	for _, f := range []struct {
		kind byte
		data []byte
	}{{1, signs}, {3, charsets}, {4, names}, {5, sets}, {6, enums}, {7, shapes}, {8, key}, {11, listCharsets}, {12, visible}} {
		if len(f.data) > 0 {
			b = appendText(append(b, f.kind), string(f.data))
		}
	}
	return b
}

// rowsBuilder collects changes in events.
type rowsBuilder struct {
	events []LogEvent
	table  *Table // of the last event
	typ    byte
	body   []byte
	// minimal is binlog_row_image=MINIMAL: of rows that change, only the key and
	// the new values are logged.
	minimal bool
	// The columns that the event has of rows before and after the change.
	before, after, changed []byte
}

func (r *rowsBuilder) add(c *rowChange) {
	tab := c.table.Whole()
	l := tab.logged()
	typ := byte(updateRowsEvent)
	if c.old == nil {
		typ = writeRowsEvent
	} else if c.row == nil {
		typ = deleteRowsEvent
	}
	before, after := l.bitmap, l.bitmap
	if r.minimal && c.old != nil {
		before = l.key
		if c.row != nil {
			r.changed = append(r.changed[:0], make([]byte, len(l.bitmap))...)
			some := false
			for n, i := range l.columns {
				if c.old[i] != c.row[i] {
					r.changed[n/8] |= 1 << (n % 8)
					some = true
				}
			}
			if after = r.changed; !some {
				after = l.bitmap
			}
		}
	}
	if r.table != tab {
		r.close(true)
		r.table = tab
		r.events = append(r.events, LogEvent{TableMapEvent, l.tableMap})
	} else if r.typ != typ || len(r.body) > maxRowsEvent || !bytes.Equal(r.before, before) || !bytes.Equal(r.after, after) {
		r.close(false)
	}
	if r.body == nil {
		r.typ = typ
		b := append(appendTableID(make([]byte, 0, 256), tab.ID), 0, 0, 2, 0)
		r.before, r.after = append(r.before[:0], before...), append(r.after[:0], after...)
		b = AppendLength(b, uint64(len(l.columns)))
		if typ != writeRowsEvent {
			b = append(b, before...)
		}
		if typ != deleteRowsEvent {
			b = append(b, after...)
		}
		r.body = b
	}
	if c.old != nil {
		r.body = tab.appendImage(r.body, l, before, c.old)
	}
	if c.row != nil {
		r.body = tab.appendImage(r.body, l, after, c.row)
	}
}

// close ends an event. last tells that no more changes of the table follow.
func (r *rowsBuilder) close(last bool) {
	if r.body == nil {
		return
	}
	// The replica need not check foreign keys, whose effects are logged too.
	const endOfStatement, noForeignKeyChecks = 1, 2
	r.body[6] = noForeignKeyChecks
	if last {
		r.body[6] |= endOfStatement
	}
	r.events = append(r.events, LogEvent{r.typ, r.body})
	r.body = nil
}

// appendImage appends the marked columns of a row.
func (t *Table) appendImage(b []byte, l *logged, columns []byte, row Row) []byte {
	at, count := len(b), 0
	for _, x := range columns {
		count += bits.OnesCount8(x)
	}
	for range (count + 7) / 8 {
		b = append(b, 0)
	}
	k := 0 // the column's number among those marked
	for n, i := range l.columns {
		if !marked(columns, n) {
			continue
		}
		if row[i].IsNull() {
			b[at+k/8] |= 1 << (k % 8)
		} else {
			v := row[i]
			if v.IsAddress() {
				v = StringValue(v.String())
			}
			b = l.as[n].appendLogged(b, l.types[n], v)
		}
		k++
	}
	return b
}

func appendLittle(b []byte, n uint64, size int) []byte {
	for range size {
		b = append(b, byte(n))
		n >>= 8
	}
	return b
}

func appendBig(b []byte, n uint64, size int) []byte {
	for size--; size >= 0; size-- {
		b = append(b, byte(n>>(8*size)))
	}
	return b
}

// appendLogged appends a value that is not NULL.
func (c *Column) appendLogged(b []byte, l loggedType, v Value) []byte {
	// Fractions of a second take one byte for two digits.
	fraction := func(us int) []byte {
		size := (c.Scale + 1) / 2
		return appendBig(b, uint64(us/[]int{1e6, 1e4, 100, 1}[size]), size)
	}
	switch c.Type {
	case YearType:
		if v.N == 0 {
			return append(b, 0)
		}
		return append(b, byte(v.N-1900))
	case FloatType:
		return binary.LittleEndian.AppendUint32(b, math.Float32bits(float32(math.Float64frombits(v.N))))
	case DecimalType:
		return appendDecimal(b, v.Rescale(c.Scale), c.Length, c.Scale)
	case DateType:
		f := v.Fields()
		return appendLittle(b, uint64(f[2]|f[1]<<5|f[0]<<9), 3)
	case DatetimeType:
		f := v.Fields()
		n := uint64((f[0]*13+f[1])<<5|f[2])<<17 | uint64(f[3]<<12|f[4]<<6|f[5])
		b = appendBig(b, n+0x8000000000, 5)
		return fraction(f[6])
	case TimestampType:
		if v.N == 0 {
			b = appendBig(b, 0, 4)
			return fraction(0)
		}
		t := v.Time()
		b = appendBig(b, uint64(t.Unix()), 4)
		return fraction(t.Nanosecond() / int(time.Microsecond))
	case TimeType:
		neg, h, m, s, us := v.clockFields()
		n := (h<<12|m<<6|s)<<24 | us
		if neg {
			n = -n
		}
		if c.Scale > 4 {
			return appendBig(b, uint64(n+0x800000000000), 6)
		}
		b = appendBig(b, uint64(n>>24+0x800000), 3)
		switch size := (c.Scale + 1) / 2; size {
		case 1:
			b = append(b, byte(n%(1<<24)/10000))
		case 2:
			b = appendBig(b, uint64(n%(1<<24)/100)&0xffff, 2)
		}
		return b
	case Char:
		s := v.S
		if c.Binary {
			s = strings.TrimRight(s, "\x00")
		} else {
			s = strings.TrimRight(s, " ")
		}
		return append(appendLittle(b, uint64(len(s)), l.bytes), s...)
	case Varchar, Text, VectorType, GeometryType:
		return append(appendLittle(b, uint64(len(v.S)), l.bytes), v.S...)
	case JSONType:
		doc := binaryJSON(v.S)
		return append(appendLittle(b, uint64(len(doc)), 4), doc...)
	case BitType:
		return appendBig(b, v.N, l.bytes)
	}
	// Integers, DOUBLE, ENUM and SET
	return appendLittle(b, v.N, l.bytes)
}

// digitBytes is how many bytes so many decimal digits take.
var digitBytes = [...]int{0, 1, 1, 2, 2, 3, 3, 4, 4, 4}

func appendDecimal(b []byte, v Value, precision, scale int) []byte {
	n := v.Unscaled()
	digits := new(big.Int).Abs(n).String()
	if len(digits) < precision {
		digits = strings.Repeat("0", precision-len(digits)) + digits
	}
	start := len(b)
	put := func(s string) {
		if s != "" {
			x, _ := strconv.ParseUint(s, 10, 32)
			b = appendBig(b, x, digitBytes[len(s)])
		}
	}
	whole := precision - scale
	first := whole % 9
	put(digits[:first])
	i := first
	for ; i+9 <= whole; i += 9 {
		put(digits[i : i+9])
	}
	for ; i+9 <= precision; i += 9 {
		put(digits[i : i+9])
	}
	put(digits[i:precision])
	if n.Sign() < 0 {
		for i := start; i < len(b); i++ {
			b[i] ^= 0xff
		}
	}
	b[start] ^= 0x80
	return b
}

// JSONSize returns how many bytes a document takes in that format.
func JSONSize(text string) int { return len(binaryJSON(text)) }

// binaryJSON converts a document to the format in which MySQL stores it.
func binaryJSON(text string) []byte {
	d := json.NewDecoder(strings.NewReader(text))
	d.UseNumber()
	var v any
	if err := d.Decode(&v); err != nil {
		return []byte{4, 0} // null; it cannot happen, as documents are checked
	}
	typ, b := encodeJSON(v)
	return append([]byte{typ}, b...)
}

func encodeJSON(v any) (typ byte, b []byte) {
	switch x := v.(type) {
	case nil:
		return 4, []byte{0}
	case bool:
		if x {
			return 4, []byte{1}
		}
		return 4, []byte{2}
	case json.Number:
		s := x.String()
		if i, err := strconv.ParseInt(s, 10, 64); err == nil {
			switch {
			case i == int64(int16(i)):
				return 5, appendLittle(nil, uint64(i), 2)
			case i == int64(int32(i)):
				return 7, appendLittle(nil, uint64(i), 4)
			}
			return 9, appendLittle(nil, uint64(i), 8)
		}
		if u, err := strconv.ParseUint(s, 10, 64); err == nil {
			return 10, appendLittle(nil, u, 8)
		}
		f, _ := strconv.ParseFloat(s, 64)
		if !strings.ContainsAny(s, "e") && FloatValue(f).String() != strings.TrimSuffix(s, ".0") {
			if d, ok := ParseDecimal(s); ok { // as an opaque value of type DECIMAL
				precision := max(d.Digits(), int(d.Scale))
				b = appendDecimal([]byte{246, 0, byte(precision), d.Scale}, d, precision, int(d.Scale))
				b[1] = byte(len(b) - 2)
				return 15, b
			}
		}
		return 11, appendLittle(nil, math.Float64bits(f), 8)
	case string:
		n := len(x)
		for ; n > 127; n >>= 7 {
			b = append(b, byte(n)|128)
		}
		return 12, append(append(b, byte(n)), x...)
	case []any:
		return encodeList(nil, x)
	case map[string]any:
		keys := make([]string, 0, len(x))
		for k := range x {
			keys = append(keys, k)
		}
		slices.SortFunc(keys, func(a, b string) int {
			if len(a) != len(b) {
				return len(a) - len(b)
			}
			return strings.Compare(a, b)
		})
		vals := make([]any, len(keys))
		for i, k := range keys {
			vals[i] = x[k]
		}
		return encodeList(keys, vals)
	}
	return 4, []byte{0}
}

// encodeList encodes an array, or an object if there are keys.
func encodeList(keys []string, vals []any) (typ byte, b []byte) {
	types, parts := make([]byte, len(vals)), make([][]byte, len(vals))
	for i, v := range vals {
		types[i], parts[i] = encodeJSON(v)
	}
	if keys == nil {
		typ = 2
	}
	for _, wide := range []int{2, 4} { // bytes of a count or an offset
		head := 2*wide + len(vals)*(1+wide)
		if typ < 2 {
			head += len(keys) * (wide + 2)
		}
		b = append(appendLittle(b[:0], uint64(len(vals)), wide), make([]byte, head-wide)...)
		at := 2 * wide
		entry := func(n uint64, size int) {
			for i := range size {
				b[at+i] = byte(n >> (8 * i))
			}
			at += size
		}
		for _, k := range keys {
			entry(uint64(len(b)), wide)
			entry(uint64(len(k)), 2)
			b = append(b, k...)
		}
		for i := range vals {
			entry(uint64(types[i]), 1)
			if t := types[i]; t == 4 || t == 5 || t == 7 && wide == 4 {
				var inline [8]byte
				copy(inline[:], parts[i])
				entry(binary.LittleEndian.Uint64(inline[:]), wide)
				continue
			}
			entry(uint64(len(b)), wide)
			b = append(b, parts[i]...)
		}
		at = wide
		entry(uint64(len(b)), wide)
		if wide == 2 && len(b) >= 1<<16 {
			typ++
			continue
		}
		break
	}
	return typ, bytes.Clone(b)
}
