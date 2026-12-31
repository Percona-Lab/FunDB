package store

import (
	"encoding/binary"
	"math/bits"
	"sync"
)

// The library for LZ4 can use a dictionary for decompressing only, so this is a compressor
// that does. The format of a block is a series of
//
//	token (length of literals, length of match - 4), more of the first length, literals,
//	offset of the match (2 bytes), more of the second length
//
// where the last 5 bytes are literals and no match begins in the last 12.
const (
	lz4Window   = 65535 // the farthest that a match can be
	lz4Hashes   = 1 << 14
	lz4Smallest = 4
	lz4Tail     = 5
	lz4Last     = 12
)

type lz4Dictionary struct {
	text   []byte
	places [lz4Hashes]int32 // where bytes with a hash are in it, plus 1
	pool   sync.Pool        // of *[lz4Hashes]int32
}

func newLZ4Dictionary(text []byte) *lz4Dictionary {
	d := &lz4Dictionary{text: text}
	d.pool.New = func() any { return new([lz4Hashes]int32) }
	for i := 0; i+lz4Smallest <= len(text); i++ {
		d.places[lz4Hash(text, i)] = int32(i + 1)
	}
	return d
}

func lz4Hash(b []byte, i int) uint32 {
	return binary.LittleEndian.Uint32(b[i:]) * 2654435761 >> 18
}

// compress appends the block of s to out. Places are counted from the beginning of the
// dictionary, behind which s is.
func (d *lz4Dictionary) compress(s, out []byte) []byte {
	places := d.pool.Get().(*[lz4Hashes]int32)
	defer d.pool.Put(places)
	*places = d.places
	before := len(d.text)
	done, misses := 0, 0
	for i := 0; i < len(s)-lz4Last; {
		h := lz4Hash(s, i)
		at := int(places[h]) - 1
		places[h] = int32(before + i + 1)
		n := 0
		if at >= 0 && before+i-at <= lz4Window {
			if n = d.match(s, at, i); n >= lz4Smallest {
				for i > done && at > 0 && d.byteAt(s, at-1) == s[i-1] { // it may have begun before
					i, at, n = i-1, at-1, n+1
				}
			}
		}
		if n < lz4Smallest {
			i += 1 + misses>>6 // what does not compress is passed over faster
			misses++
			continue
		}
		misses = 0
		out = lz4Sequence(out, s[done:i], before+i-at, n)
		i += n
		if done = i; i-2 < len(s)-lz4Last {
			places[lz4Hash(s, i-2)] = int32(before + i - 2 + 1)
		}
	}
	return lz4Sequence(out, s[done:], 0, 0)
}

func (d *lz4Dictionary) byteAt(s []byte, at int) byte {
	if at < len(d.text) {
		return d.text[at]
	}
	return s[at-len(d.text)]
}

// match returns how many bytes of s from i on are the same as those from place at on.
func (d *lz4Dictionary) match(s []byte, at, i int) (n int) {
	rest := s[i : len(s)-lz4Tail]
	if at < len(d.text) {
		if n = common(d.text[at:], rest); at+n < len(d.text) {
			return n
		}
		at, rest = len(d.text), rest[n:] // it can go on in s
	}
	return n + common(s[at-len(d.text):], rest)
}

func common(a, b []byte) (n int) {
	most := min(len(a), len(b))
	for ; n+8 <= most; n += 8 {
		if x := binary.LittleEndian.Uint64(a[n:]) ^ binary.LittleEndian.Uint64(b[n:]); x != 0 {
			return n + bits.TrailingZeros64(x)/8
		}
	}
	for n < most && a[n] == b[n] {
		n++
	}
	return n
}

// lz4Sequence appends literals and a match, which the last sequence does not have.
func lz4Sequence(out, literals []byte, offset, match int) []byte {
	token := len(out)
	out = append(out, byte(min(len(literals), 15)<<4))
	if len(literals) >= 15 {
		out = lz4Length(out, len(literals)-15)
	}
	out = append(out, literals...)
	if match == 0 {
		return out
	}
	out = append(out, byte(offset), byte(offset>>8))
	match -= lz4Smallest
	out[token] |= byte(min(match, 15))
	if match >= 15 {
		out = lz4Length(out, match-15)
	}
	return out
}

func lz4Length(out []byte, n int) []byte {
	for ; n >= 255; n -= 255 {
		out = append(out, 255)
	}
	return append(out, byte(n))
}
