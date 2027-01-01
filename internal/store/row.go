package store

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"math"
	"slices"
	"unsafe"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Row holds one value per table column, in column order.
type Row []Value

const (
	rowFormat = 1
	bigFormat = 2 // the row's length; its parts are stored under other keys. See also apartFormat

	// FoundationDB limits a value to 100,000 bytes.
	partSize = 90000
)

const (
	tagNull = iota
	tagInt
	tagUint
	tagString
	tagDecimal    // scale, varint
	tagBigDecimal // scale, length, digits
	tagFloat      // 8 bytes
	tagDatetime   // scale, uvarint
	tagDate       // uvarint
	tagBytes      // like tagString
	tagSingle     // like tagFloat, of a FLOAT column
	tagTime       // scale, varint
	tagMember     // uvarint, of an ENUM or SET column
	tagJSON       // like tagString
	tagPacked     // compressed, see compress.go
	tagUUID       // 16 bytes, like the next one
	tagInet6
	tagInet4 // 4 bytes
)

var errCorruptRow = errors.New("corrupt row encoding")

func packValues(prefix []byte, row Row, cols []int) []byte { return packIndex(prefix, row, cols, nil) }

func packIndex(prefix []byte, row Row, cols []int, ix *Index) []byte {
	tup := make(tuple.Tuple, len(cols))
	for i, c := range cols {
		tup[i] = row[c].keyPrefix(ix.Prefix(i))
	}
	return appendKey(prefix, tup.Pack()...)
}

func unsafeBytes(s string) []byte { return unsafe.Slice(unsafe.StringData(s), len(s)) }

func unsafeString(b []byte) string { return unsafe.String(unsafe.SliceData(b), len(b)) }

// keyPrefix is keyElement cut to n collation weights of text or n bytes, or
// whole if n is 0. Cutting weights rather than characters keeps equal text equal.
func (v Value) keyPrefix(n int) any {
	if n > 0 && v.K == String {
		if c := v.Collation(); c == IgnoreCase || c == IgnoreCasePad {
			n *= 2
		} else { // these weights are not one per character
			at := 0
			for i := range v.S {
				if at == n {
					v.S = v.S[:i]
					break
				}
				at++
			}
			n = 0
		}
	}
	e := v.keyElement()
	if b, isText := e.([]byte); isText && n > 0 && len(b) > n {
		return b[:n]
	}
	return e
}

// storedRow splits an encoded row into the value of its row key and further
// parts, if it is long or has a column that is kept there.
func (t *Table) storedRow(enc []byte) (val []byte, parts [][]byte) {
	if len(enc) <= longRow && !t.external {
		return enc, nil
	}
	if val, parts = t.setApart(enc, false); val != nil {
		return val, parts
	}
	if len(enc) <= partSize { // no value is large
		return enc, nil
	}
	return binary.AppendUvarint([]byte{bigFormat}, uint64(len(enc))), slices.Collect(slices.Chunk(enc, partSize))
}

// assembled returns the encoding of a row of which val is stored at its key, and the parts
// are in written if there are any.
func (t *Table) assembled(key fdb.Key, val []byte, written map[string][]byte) ([]byte, error) {
	n, err := partsOf(val)
	if err != nil || n == 0 {
		return val, err
	}
	parts := make([][]byte, n)
	for i := range parts {
		parts[i] = written[string(t.partKey(key, i))]
	}
	return t.rejoined(val, parts, nil)
}

func (t *Table) partKey(rowKey fdb.Key, n int) fdb.Key {
	return appendKey(appendKey(t.bigPrefix, rowKey[len(t.rowPrefix):]...), tuple.Tuple{n}.Pack()...)
}

// parts returns how many parts row is stored in besides its row key, or could be: how it
// was compressed then is not known, nor whether its large values were set apart.
func (t *Table) parts(row Row) int {
	size := 0
	for _, v := range row {
		size += 24 + len(v.S)
	}
	if size <= longRow && !t.external {
		return 0
	}
	return 2*size/partSize + 1 // two that follow each other hold more than partSize
}

// RowKey returns the key under which row is stored.
func (t *Table) RowKey(row Row) fdb.Key {
	if t.divided != nil {
		if l, err := t.leaf(row); err == nil {
			t = l
		}
	}
	return packValues(t.rowPrefix, row, t.PrimaryKey)
}

// KeyColumns lists the columns that order the entries of ix, or of the table
// itself if ix is nil.
func (t *Table) KeyColumns(ix *Index) []int {
	if ix == nil {
		return t.PrimaryKey
	}
	return append(slices.Clone(ix.Columns), t.PrimaryKey...)
}

func (t *Table) keyFor(ix *Index, vals []Value) fdb.Key {
	prefix := t.rowPrefix
	if ix != nil {
		prefix = ix.prefix
	}
	tup := make(tuple.Tuple, len(vals))
	for i, v := range vals {
		tup[i] = v.keyPrefix(ix.Prefix(i))
	}
	return appendKey(prefix, tup.Pack()...)
}

// Bound limits a scan on one side.
type Bound struct {
	Value     Value
	Inclusive bool
}

// ScanRange returns the keys of ix (nil: the table) whose leading columns
// equal prefix and whose next column lies within lo and hi (nil: unbounded).
// The values must be in the domain of their columns, see sql.toKey.
func (t *Table) ScanRange(ix *Index, prefix []Value, lo, hi *Bound) fdb.KeyRange {
	base := t.keyFor(ix, prefix)
	r := prefixRange(base)
	cut := ix.Prefix(len(prefix))
	with := func(b *Bound) []byte {
		return appendKey(base, tuple.Tuple{b.Value.keyPrefix(cut)}.Pack()...)
	}
	// An encoded value is followed by nothing (last column) or by another
	// element, whose type code is always below 0xff.
	if lo != nil {
		if lo.Inclusive || cut > 0 {
			r.Begin = fdb.Key(with(lo))
		} else {
			r.Begin = appendKey(with(lo), 0xff)
		}
	} else if hi != nil {
		r.Begin = appendKey(base, 0x01) // skips NULL, which no comparison matches
	}
	if hi != nil {
		if hi.Inclusive || cut > 0 {
			r.End = appendKey(with(hi), 0xff)
		} else {
			r.End = fdb.Key(with(hi))
		}
	}
	if len(prefix) > 0 && lo == nil && hi == nil {
		r.Begin = base // a complete key has no further elements
	}
	return r
}

// EncodeRow encodes the columns that the row key does not hold.
//
//	format byte, count, then per column: column id, tag, payload
//
// Values of compressed columns are compressed as p tells, or not at all if it is nil.
func (t *Table) EncodeRow(row Row, p *Packing) []byte {
	size := 8
	for _, v := range row {
		size += 12 + len(v.S)
	}
	b := make([]byte, 0, size)
	b = append(b, rowFormat)
	b = binary.AppendUvarint(b, uint64(t.stored))
	for i, v := range row {
		if t.keyOnly[i] {
			continue
		}
		b = t.appendColumn(b, i, v, p)
	}
	return b
}

// appendColumn adds the value v of column i.
func (t *Table) appendColumn(b []byte, i int, v Value, p *Packing) []byte {
	b = binary.AppendUvarint(b, uint64(t.Columns[i].ID))
	switch v.K {
	case Null:
		b = append(b, tagNull)
	case Int:
		b = append(b, tagInt)
		b = binary.AppendVarint(b, int64(v.N))
	case Uint:
		b = append(b, tagUint)
		b = binary.AppendUvarint(b, v.N)
	case String, Bytes, JSON:
		switch v.K {
		case Bytes:
			b = append(b, tagBytes)
		case JSON:
			b = append(b, tagJSON)
		default:
			b = append(b, tagString)
		}
		if p != nil && t.packs && t.Columns[i].Compression != nil {
			var packed bool
			if b, packed = t.Columns[i].Compression.pack(b[:len(b)-1], b[len(b)-1], v.S, p); packed {
				return b
			}
			b = b[:len(b)+1] // the tag again
		}
		b = binary.AppendUvarint(b, uint64(len(v.S)))
		b = append(b, v.S...)
	case Decimal:
		if v.S != "" {
			b = append(b, tagBigDecimal, v.Scale)
			b = binary.AppendUvarint(b, uint64(len(v.S)))
			b = append(b, v.S...)
		} else {
			b = append(b, tagDecimal, v.Scale)
			b = binary.AppendVarint(b, int64(v.N))
		}
	case Float:
		b = append(b, tagFloat)
		if v.Scale == 1 {
			b[len(b)-1] = tagSingle
		}
		b = binary.BigEndian.AppendUint64(b, v.N)
	case Datetime:
		b = append(b, tagDatetime, v.Scale)
		b = binary.AppendUvarint(b, v.N)
	case Date:
		b = append(b, tagDate)
		b = binary.AppendUvarint(b, v.N)
	case Time:
		b = append(b, tagTime, v.Scale)
		b = binary.AppendVarint(b, v.Int())
	case Enum, Set:
		b = append(b, tagMember)
		b = binary.AppendUvarint(b, v.N)
	case UUID, Inet6, Inet4:
		b = append(append(b, tagUUID+byte(v.K-UUID)), v.S...)
	}
	return b
}

// textBytes is the size of the texts of a row, which is most of what a large one needs.
func (r Row) textBytes() (n int) {
	for i := range r {
		n += len(r[i].S)
	}
	return n
}

// DecodeRow rebuilds a row from its key and value. The row's strings share
// val's memory, so val must not be modified afterwards.
func (t *Table) DecodeRow(key fdb.Key, val []byte) (Row, error) {
	return t.decodeRow(make(Row, len(t.Columns)), key, val, nil)
}

// decodeRow is DecodeRow for some of the columns, nil for all.
func (t *Table) decodeRow(row Row, key fdb.Key, val []byte, wanted []bool) (Row, error) {
	copy(row, t.initial)
	if len(key) < len(t.rowPrefix) {
		return nil, errCorruptRow
	}
	if wanted == nil || slices.ContainsFunc(t.PrimaryKey, func(c int) bool { return wanted[c] }) {
		if err := t.decodeKey(row, key[len(t.rowPrefix):], t.PrimaryKey, nil); err != nil {
			return nil, err
		}
	}
	if len(val) == 0 {
		return nil, errCorruptRow
	}
	b := val[1:]
	switch val[0] {
	case rowFormat:
	case apartFormat: // without the values that are apart, which must not be wanted then
		_, n := binary.Uvarint(b)
		if n <= 0 {
			return nil, errCorruptRow
		}
		b = b[n:]
	case bigFormat:
		if wanted != nil && !t.wantsStored(wanted) {
			return row, nil
		}
		return nil, errCorruptRow
	default:
		return nil, errCorruptRow
	}
	return t.decodeColumns(row, b, wanted)
}

// decodeColumns fills in the columns that appendColumn has written, after their number.
func (t *Table) decodeColumns(row Row, b []byte, wanted []bool) (Row, error) {
	uvarint := func() (uint64, bool) {
		u, n := binary.Uvarint(b)
		if n <= 0 {
			return 0, false
		}
		b = b[n:]
		return u, true
	}
	text := func() (string, bool) {
		l, ok := uvarint()
		if !ok || l > uint64(len(b)) {
			return "", false
		}
		if l == 0 {
			return "", true
		}
		s := unsafe.String(&b[0], l)
		b = b[l:]
		return s, true
	}
	n, ok := uvarint()
	if !ok {
		return nil, errCorruptRow
	}
	for ; n > 0; n-- {
		id, ok := uvarint()
		if !ok || len(b) == 0 {
			return nil, errCorruptRow
		}
		if b[0]&isApart != 0 {
			pos, known := t.byID.at(id)
			_, _, text, _, ok := firstColumn(append([]byte{0}, b[:min(len(b), 4+2*binary.MaxVarintLen64)]...))
			if !ok || known && (wanted == nil || wanted[pos]) {
				return nil, errCorruptRow
			}
			b = b[text-1:]
			continue
		}
		tag := b[0]
		b = b[1:]
		var v Value
		if tag == tagPacked {
			if len(b) < 2 {
				return nil, errCorruptRow
			}
			method := Method(b[1])
			tag, b = b[0], b[2:]
			size, ok := uvarint()
			small, whole := text()
			if !ok || !whole || size > math.MaxInt32 {
				return nil, errCorruptRow
			}
			pos, known := t.byID.at(id)
			if !known || wanted != nil && !wanted[pos] {
				continue
			}
			var with *Dictionary
			if c := t.Columns[pos].Compression; c != nil {
				with = c.with
			}
			s, err := with.unpack(method, unsafeBytes(small), int(size))
			if err != nil {
				return nil, err
			}
			switch v = StringValue(s); tag {
			case tagBytes:
				v.K = Bytes
			case tagJSON:
				v.K = JSON
			}
			if t.partial[pos] {
				v = t.Columns[pos].restore(tag, v)
			}
			row[pos] = v
			continue
		}
		switch tag {
		case tagNull:
		case tagInt:
			i, m := binary.Varint(b)
			if m <= 0 {
				return nil, errCorruptRow
			}
			b = b[m:]
			v = IntValue(i)
		case tagUint:
			u, ok := uvarint()
			if !ok {
				return nil, errCorruptRow
			}
			v = UintValue(u)
		case tagDate:
			u, ok := uvarint()
			if !ok {
				return nil, errCorruptRow
			}
			v = Value{K: Date, N: u}
		case tagMember:
			u, ok := uvarint()
			if !ok {
				return nil, errCorruptRow
			}
			v.N = u // see restore
		case tagString, tagBytes, tagJSON:
			s, ok := text()
			if !ok {
				return nil, errCorruptRow
			}
			switch v = StringValue(s); tag {
			case tagBytes:
				v.K = Bytes
			case tagJSON:
				v.K = JSON
			}
		case tagDecimal, tagBigDecimal, tagDatetime, tagTime:
			if len(b) == 0 {
				return nil, errCorruptRow
			}
			v.Scale = b[0]
			b = b[1:]
			ok := true
			switch tag {
			case tagDecimal, tagTime:
				i, m := binary.Varint(b)
				if m <= 0 {
					return nil, errCorruptRow
				}
				b = b[m:]
				if v.K, v.N = Decimal, uint64(i); tag == tagTime {
					v.K = Time
				}
			case tagBigDecimal:
				v.K = Decimal
				v.S, ok = text()
			default:
				v.K = Datetime
				v.N, ok = uvarint()
			}
			if !ok {
				return nil, errCorruptRow
			}
		case tagFloat, tagSingle:
			if len(b) < 8 {
				return nil, errCorruptRow
			}
			if v = (Value{K: Float, N: binary.BigEndian.Uint64(b)}); tag == tagSingle {
				v.Scale = 1
			}
			b = b[8:]
		case tagUUID, tagInet6, tagInet4:
			size := 16
			if tag == tagInet4 {
				size = 4
			}
			if len(b) < size {
				return nil, errCorruptRow
			}
			v = Value{K: UUID + Kind(tag-tagUUID), S: unsafeString(b[:size])}
			b = b[size:]
		default:
			return nil, errCorruptRow
		}
		if pos, ok := t.byID.at(id); ok && (wanted == nil || wanted[pos]) {
			if t.partial[pos] {
				v = t.Columns[pos].restore(tag, v)
			}
			row[pos] = v
		}
	}
	return row, nil
}

// restore adds to a stored value what only the column's definition tells.
func (c *Column) restore(tag byte, v Value) Value {
	switch tag {
	case tagMember:
		return c.Member(v.N)
	case tagString:
		return v.Collated(c.Collation)
	}
	return v
}

// decodeKey fills row with the key columns that keys can give back. texts marks the places of
// texts that are to be taken too if the row does not have them yet, see fromWeights.
func (t *Table) decodeKey(row Row, key []byte, cols []int, texts []bool) error {
	if t.decodeSimpleKey(row, key, cols, texts) {
		return nil
	}
	tup, err := tuple.Unpack(key)
	if err != nil {
		return fmt.Errorf("corrupt key: %w", err)
	}
	if len(tup) != len(cols) {
		return errCorruptRow
	}
	for i, c := range cols {
		if col := t.Columns[c]; !col.Type.LostInKeys() {
			if row[c], err = valueFromKey(tup[i], col); err != nil {
				return err
			}
		} else if w, isText := tup[i].([]byte); isText && texts != nil && texts[i] && row[c].IsNull() {
			if row[c], err = col.fromWeights(w); err != nil {
				return err
			}
		}
	}
	return nil
}

// decodeSimpleKey is decodeKey for keys of integers, dates, addresses and text. It returns
// false for others.
func (t *Table) decodeSimpleKey(row Row, key []byte, cols []int, texts []bool) bool {
	for i, c := range cols {
		if len(key) == 0 {
			return false
		}
		col, code := t.Columns[c], key[0]
		key = key[1:]
		switch {
		case code == 0: // NULL
			if !col.Type.LostInKeys() {
				row[c] = Value{}
			}
		case code == 1 && texts != nil && texts[i] && row[c].IsNull():
			w := make([]byte, 0, len(key))
			for {
				at := bytes.IndexByte(key, 0)
				if at < 0 {
					return false
				}
				w, key = append(w, key[:at]...), key[at+1:]
				if len(key) == 0 || key[0] != 0xff {
					break
				}
				w, key = append(w, 0), key[1:]
			}
			v, err := col.fromWeights(w)
			if err != nil {
				return false // decodeKey tells why
			}
			row[c] = v
		case (code == 1 || code == 2) && col.Type.LostInKeys():
			for { // to a 0 without 0xFF after it
				i := bytes.IndexByte(key, 0)
				if i < 0 {
					return false
				}
				key = key[i+1:]
				if len(key) == 0 || key[0] != 0xff {
					break
				}
				key = key[1:]
			}
		case code == 1 && col.Type.IsAddress():
			kind, size, _ := col.Type.AddressKind()
			s := make([]byte, 0, 16)
			for len(key) > 0 && len(s) <= size {
				if key[0] == 0 {
					if len(key) < 2 || key[1] != 0xff {
						break
					}
					s = append(s, 0)
					key = key[2:]
					continue
				}
				s = append(s, key[0])
				key = key[1:]
			}
			if len(s) != size || len(key) == 0 || key[0] != 0 {
				return false
			}
			key = key[1:]
			row[c] = Value{K: kind, S: unsafeString(s)}
		case code > 0x0c && code <= 0x1c && !col.Type.IsAddress() && !col.Type.IsText() && !col.Type.IsFloat() && !col.Type.IsList() && col.Type != DecimalType:
			size := int(code) - 0x14
			negative := size < 0
			if negative {
				size = -size
			}
			if len(key) < size {
				return false
			}
			n := uint64(0)
			for _, b := range key[:size] {
				n = n<<8 | uint64(b)
			}
			key = key[size:]
			if negative {
				if n -= 1<<(8*size) - 1; col.Unsigned || col.Type.IsTime() {
					return false
				}
			} else if !col.Unsigned && n > math.MaxInt64 {
				return false
			}
			row[c] = integerFromKey(n, col)
		default:
			return false
		}
	}
	return len(key) == 0
}

// decodeIndexEntry returns the row's key or, with columns, a row with those columns that the
// index entry has; others are left NULL.
func (t *Table) decodeIndexEntry(ix *Index, kv fdb.KeyValue, columns bool) (fdb.Key, Row, error) {
	if ix.Spatial != nil {
		return t.decodeSpatialEntry(ix, kv, columns)
	}
	entry := kv.Key[len(ix.prefix):]
	pk, held, err := splitEntry(kv.Value)
	if err != nil {
		return nil, nil, err
	}
	if len(pk) > 0 && !columns { // unique: columns -> primary key
		return appendKey(t.rowPrefix, pk...), nil, nil
	}
	if columns {
		if len(ix.Holds) > 0 && held == nil {
			return nil, nil, fmt.Errorf("index %s of table %s: %w", ix.Name, t.Name, errOldEntry)
		}
		row := make(Row, len(t.Columns))
		if held != nil { // first, as a text follows from the key only if it is not here
			if _, err := t.decodeColumns(row, held, nil); err != nil {
				return nil, nil, err
			}
		}
		if len(pk) == 0 {
			return nil, row, t.decodeKey(row, entry, t.KeyColumns(ix), ix.texts)
		}
		if err := t.decodeKey(row, entry, ix.Columns, ix.texts); err != nil {
			return nil, nil, err
		}
		return nil, row, t.decodeKey(row, pk, t.PrimaryKey, ix.texts[len(ix.Columns):])
	}
	tup, err := tuple.Unpack(entry)
	if err != nil || len(tup) != len(ix.Columns)+len(t.PrimaryKey) {
		return nil, nil, errCorruptRow
	}
	return appendKey(t.rowPrefix, tup[len(ix.Columns):].Pack()...), nil, nil
}

// KeyRow returns a row with only the columns of its key k.
func (t *Table) KeyRow(k fdb.Key) (Row, error) {
	row := make(Row, len(t.Columns))
	return row, t.decodeKey(row, k[len(t.rowPrefix):], t.PrimaryKey, nil)
}

// uniqueEntry returns the key of row's entry in ix if no other row can have the same, or nil.
func (t *Table) uniqueEntry(ix *Index, row Row) fdb.Key {
	if !ix.Unique || t.noOverlaps(ix) {
		return nil
	}
	for _, c := range ix.Columns {
		if row[c].IsNull() {
			return nil
		}
	}
	return packIndex(ix.prefix, row, ix.Columns, ix)
}

// indexEntry returns the key and value of row's entry in ix. unique is true
// when no other row may have the same key (NULLs never collide in MySQL).
func (t *Table) indexEntry(ix *Index, row Row) (key fdb.Key, val []byte, unique bool) {
	unique = ix.Unique
	for _, c := range ix.Columns {
		unique = unique && !row[c].IsNull()
	}
	if unique {
		return packIndex(ix.prefix, row, ix.Columns, ix), t.entryValue(ix, row, packValues(nil, row, t.PrimaryKey)), true
	}
	cols := append(append(make([]int, 0, len(ix.Columns)+len(t.PrimaryKey)), ix.Columns...), t.PrimaryKey...)
	return packIndex(ix.prefix, row, cols, ix), t.entryValue(ix, row, nil), false
}
