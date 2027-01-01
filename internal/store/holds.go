package store

import (
	"encoding/binary"
	"errors"
	"fmt"
	"slices"
	"strings"
)

// The key of an index entry has the collation weights of a text, from which the text often
// cannot be told. So that queries need not read the row for it, the value of the entry can
// have columns as they are: Index.Holds lists them. These are the texts of the key, including
// those of the primary key, and what INCLUDE names. The value then is
//
//	holdsFormat, length of the primary key, the primary key of a unique entry,
//	number of columns, then as in EncodeRow
//
// A text that follows from its weights is left out: one of ASCII characters without capital
// letters, for the collations that ignore case.
//
// The format byte cannot begin a primary key, which is all that the value of other unique
// entries has. It is there for every entry of an index with Holds, so an entry that an older
// server has written is noticed.
const holdsFormat = 0xfe

// errOldEntry is for an index entry that lacks the columns that it should hold.
var errOldEntry = errors.New("an entry was written by an older version of FunDB; ALTER TABLE ... FORCE builds the indexes again")

// asciiOf has the character without capital letters for each weight of an ASCII character,
// and 0 for others.
var asciiOf []byte

func init() {
	asciiOf = make([]byte, int(slices.Max(asciiWeights[:]))+1)
	for c, w := range asciiWeights {
		if w != 0 && !(c >= 'A' && c <= 'Z') {
			if asciiOf[w] != 0 {
				panic("two ASCII characters with the same weight")
			}
			asciiOf[w] = byte(c)
		}
	}
}

// exact tells that the key has the texts of column c as they are.
func (c *Column) exact() bool { return c.Type.IsText() && (c.Binary || c.Collation == Binary) }

// follows tells whether a text follows from its weights, as fromWeights returns it.
func (c *Column) follows(s string) bool {
	if c.exact() {
		return true
	}
	switch c.Collation {
	case BinaryPad:
		return !strings.HasSuffix(s, " ")
	case IgnoreCase, IgnoreCasePad:
		for i := range len(s) {
			if b := s[i]; b >= 0x80 || b >= 'A' && b <= 'Z' || asciiWeights[b] == 0 {
				return false
			}
		}
		return c.Collation == IgnoreCase || !strings.HasSuffix(s, " ")
	}
	return false
}

// fromWeights returns the text with these weights for which follows is true.
func (c *Column) fromWeights(w []byte) (Value, error) {
	if c.Binary {
		return BytesValue(string(w)), nil
	}
	s := ""
	switch {
	case c.Collation.ByCode():
		s = string(w)
	case (c.Collation == IgnoreCase || c.Collation == IgnoreCasePad) && len(w)%2 == 0:
		b := make([]byte, len(w)/2)
		for i := range b {
			weight := int(binary.BigEndian.Uint16(w[2*i:]))
			if weight >= len(asciiOf) || asciiOf[weight] == 0 {
				return Value{}, errCorruptRow
			}
			b[i] = asciiOf[weight]
		}
		s = unsafeString(b)
	default:
		return Value{}, errCorruptRow
	}
	return StringValue(s).Collated(c.Collation), nil
}

// LayOut decides what the entries of a new index hold besides their key.
func (t *Table) LayOut(ix *Index) {
	ix.Holds = nil
	for _, c := range ix.Include {
		if !t.gives(ix, c) {
			ix.Holds = append(ix.Holds, c)
		}
	}
	if !ix.Bare {
		for _, c := range t.textsOf(ix) {
			if !slices.Contains(ix.Holds, c) {
				ix.Holds = append(ix.Holds, c)
			}
		}
	}
	slices.Sort(ix.Holds)
}

// textsOf returns the columns in the key of ix whose texts cannot be told from it.
func (t *Table) textsOf(ix *Index) (out []int) {
	for i, c := range t.KeyColumns(ix) {
		if col := t.Columns[c]; col.Type.IsText() && col.Generated == "" && !col.exact() && ix.Prefix(i) == 0 && !slices.Contains(out, c) {
			out = append(out, c)
		}
	}
	return out
}

// LacksTexts tells that an index does not hold texts that it could.
func (t *Table) LacksTexts(ix *Index) bool {
	return ix.Bare && slices.ContainsFunc(t.textsOf(ix), func(c int) bool { return !slices.Contains(ix.Include, c) })
}

// gives tells whether the keys of ix have the values of column c.
func (t *Table) gives(ix *Index, c int) bool {
	col := t.Columns[c]
	if col.Type.LostInKeys() && !col.exact() {
		return false
	}
	for i, k := range t.KeyColumns(ix) {
		if k == c && ix.Prefix(i) == 0 {
			return true
		}
	}
	return false
}

// Has tells whether the entries of ix have the values of column c, so that the row is not
// needed for it.
func (ix *Index) Has(c int) bool { return ix.has[c] }

// bindHolds finds out which texts have to be taken from the keys.
func (t *Table) bindHolds(ix *Index) {
	cols, ordinary := t.KeyColumns(ix), ix.Text == nil && ix.Vector == nil && ix.Spatial == nil
	ix.has = make([]bool, len(t.Columns))
	for c, col := range t.Columns {
		ix.has[c] = col.Generated == "" && (ordinary || !col.Type.LostInKeys()) && (slices.Contains(ix.Holds, c) || t.gives(ix, c))
	}
	if !ordinary {
		return
	}
	ix.texts, ix.given = make([]bool, len(cols)), make([]bool, len(t.Columns))
	for i, c := range cols {
		if col := t.Columns[c]; col.Type.IsText() && ix.Prefix(i) == 0 && (col.exact() || slices.Contains(ix.Holds, c)) {
			ix.texts[i], ix.given[c] = true, true
		}
	}
}

// entryValue returns the value of an entry, pk being the primary key if it is unique.
func (t *Table) entryValue(ix *Index, row Row, pk []byte) []byte {
	if len(ix.Holds) == 0 {
		return pk
	}
	size, n := 8+len(pk), 0
	left := func(c int) bool { return ix.given[c] && (row[c].IsNull() || t.Columns[c].follows(row[c].S)) }
	for _, c := range ix.Holds {
		if !left(c) {
			size += 12 + len(row[c].S)
			n++
		}
	}
	b := append(make([]byte, 0, size), holdsFormat)
	b = append(binary.AppendUvarint(b, uint64(len(pk))), pk...)
	b = binary.AppendUvarint(b, uint64(n))
	for _, c := range ix.Holds {
		if !left(c) {
			b = t.appendColumn(b, c, row[c], nil)
		}
	}
	return b
}

// splitEntry returns the primary key in the value of an index entry, nil if it is part of the
// entry's key, and the columns after it.
func splitEntry(v []byte) (pk, held []byte, err error) {
	if len(v) == 0 || v[0] != holdsFormat {
		return v, nil, nil
	}
	size, n := binary.Uvarint(v[1:])
	if n <= 0 || size >= uint64(len(v)-n) {
		return nil, nil, errCorruptRow
	}
	v = v[1+n:]
	return v[:size:size], v[size:], nil
}

// ownerKey returns the key of the row that the value v of a unique entry belongs to.
func (t *Table) ownerKey(v []byte) ([]byte, error) {
	pk, _, err := splitEntry(v)
	if err != nil || len(pk) == 0 {
		return nil, fmt.Errorf("index of table %s: %w", t.Name, errCorruptRow)
	}
	return appendKey(t.rowPrefix, pk...), nil
}
