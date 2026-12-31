package geo

import (
	"encoding/binary"
	"math"
	"sort"
)

// This file is about how a spatial index finds bounding boxes in a sorted list of keys.
//
// The world is a square that is divided into 4 quarters, these again, and so on. A box
// belongs to the smallest cell that has its lower left corner in it and that, made twice
// as wide and high to the upper right, has all of the box in it (Böhm, Klump and Kriegel,
// "XZ-Ordering", 1999). So each box has exactly one entry, and its cell is about as large
// as the box wherever it is. A key is the path of quarters to the cell followed by the
// level, which puts the cells within a cell next to each other.

// Levels is the number of times the world is divided.
const Levels = 52

// CellSize is the length of a cell in a key.
const CellSize = 14

// Cell is a square: its position in units of the smallest cells, and its level.
type Cell struct {
	x, y  uint64
	level uint8
}

func (c Cell) size() uint64 { return 1 << (Levels - c.level) }

// Level returns how often the world was divided for c.
func (c Cell) Level() uint8 { return c.level }

// Append appends the key of c.
func (c Cell) Append(b []byte) []byte {
	hi, lo := spread(c.x>>26)<<1|spread(c.y>>26), spread(c.x&(1<<26-1))<<1|spread(c.y&(1<<26-1))
	// 52 bits each
	b = append(b, byte(hi>>44), byte(hi>>36), byte(hi>>28), byte(hi>>20), byte(hi>>12), byte(hi>>4), byte(hi<<4)|byte(lo>>48))
	b = append(b, byte(lo>>40), byte(lo>>32), byte(lo>>24), byte(lo>>16), byte(lo>>8), byte(lo))
	return append(b, c.level)
}

// spread puts a 0 between the bits of x, which has 26.
func spread(x uint64) uint64 {
	x = (x | x<<16) & 0x0000ffff0000ffff
	x = (x | x<<8) & 0x00ff00ff00ff00ff
	x = (x | x<<4) & 0x0f0f0f0f0f0f0f0f
	x = (x | x<<2) & 0x3333333333333333
	return (x | x<<1) & 0x5555555555555555
}

// place of coordinates in the world. In geographic systems this is a square of 360
// degrees. On a plane the middle half of the world is what is not farther than linear from
// the origin, and the rest is for larger numbers, by their logarithms.
const linear = 1 << 25

func (s *Space) scale(p Point) (x, y uint64) {
	if s.Geographic {
		full := 4 * s.quarter
		return grid((p.X + full/2) / full), grid((p.Y + full/4) / full)
	}
	return grid(planePart(p.X)), grid(planePart(p.Y))
}

func planePart(v float64) float64 {
	a := math.Abs(v)
	if a > linear {
		frac, exp := math.Frexp(a) // rises evenly, unlike a rounded logarithm
		a = 0.25 + 0.25*(float64(exp-26)+2*(frac-0.5))/1000
	} else {
		a /= 4 * linear
	}
	if v < 0 {
		return 0.5 - a
	}
	return 0.5 + a
}

func grid(v float64) uint64 {
	return uint64(min(max(v*(1<<Levels), 0), 1<<Levels-1))
}

// CellOf returns the cell for a box.
func (s *Space) CellOf(b Box) Cell {
	if s.Geographic && b.MaxX > 2*s.quarter { // across the antimeridian
		b.MinX, b.MaxX = -2*s.quarter, 2*s.quarter
	}
	x, y := s.scale(Point{b.MinX, b.MinY})
	x2, y2 := s.scale(Point{b.MaxX, b.MaxY})
	level := uint8(Levels)
	for ; level > 0; level-- {
		shift := Levels - level
		if x2>>shift-x>>shift <= 1 && y2>>shift-y>>shift <= 1 {
			break
		}
	}
	shift := Levels - level
	return Cell{x >> shift << shift, y >> shift << shift, level}
}

// Range is a part of the keys: those of the cells from From to To, To included with all
// that begin with it.
type Range struct{ From, To []byte }

// LevelSet says at which levels there are entries.
type LevelSet uint64

// Below reports whether there are entries in levels after l.
func (ls LevelSet) below(l uint8) bool { return ls>>(l+1) != 0 }

func (ls LevelSet) has(l uint8) bool { return ls>>l&1 != 0 }

// Add returns the set with level l.
func (ls LevelSet) Add(l uint8) LevelSet { return ls | 1<<l }

// Search returns ranges of keys in which all boxes are that have a point in common with
// b, in order, about most of them at most. levels are those with entries.
func (s *Space) Search(b Box, levels LevelSet, most int) []Range {
	boxes := []Box{b}
	if s.Geographic && b.MaxX > 2*s.quarter {
		west, east := b, b
		west.MaxX = 2 * s.quarter
		east.MinX, east.MaxX = -2*s.quarter, b.MaxX-4*s.quarter
		boxes = []Box{west, east}
	}
	type rect struct{ x, y, x2, y2 uint64 }
	var want []rect
	for _, b := range boxes {
		x, y := s.scale(Point{b.MinX, b.MinY})
		x2, y2 := s.scale(Point{b.MaxX, b.MaxY})
		want = append(want, rect{x, y, x2, y2})
	}
	type node struct {
		Cell
		all bool // the whole cell with everything below it
	}
	// relation of what can be in c and below it to the search: 0 nothing, 1 some, 2 all
	look := func(c Cell) int {
		size := c.size()
		found := 0
		for _, r := range want {
			if c.x > r.x2 || c.y > r.y2 || c.x+2*size <= r.x || c.y+2*size <= r.y {
				continue
			}
			if c.x >= r.x && c.x+size-1 <= r.x2 && c.y >= r.y && c.y+size-1 <= r.y2 {
				return 2 // every lower left corner is in the search
			}
			found = 1
		}
		return found
	}
	var out []node
	open := []Cell{{}} // of one level
	for len(open) > 0 {
		var next []Cell
		level := open[0].level
		if !levels.below(level) {
			for _, c := range open {
				if levels.has(level) {
					out = append(out, node{c, false})
				}
			}
			break
		}
		if len(out)+len(open) > most && level > 0 {
			for _, c := range open {
				out = append(out, node{c, true})
			}
			break
		}
		for _, c := range open {
			if look(c) == 2 {
				out = append(out, node{c, true})
				continue
			}
			if levels.has(level) {
				out = append(out, node{c, false})
			}
			half := c.size() / 2
			for q := range uint64(4) {
				child := Cell{c.x + q>>1*half, c.y + q&1*half, level + 1}
				if look(child) != 0 {
					next = append(next, child)
				}
			}
		}
		open = next
	}
	list := make([]Range, 0, len(out))
	for _, n := range out {
		from := n.Append(nil)
		to := from
		if n.all {
			size := n.size() - 1
			to = Cell{n.x + size, n.y + size, Levels}.Append(nil)
		}
		list = append(list, Range{from, to})
	}
	sort.Slice(list, func(i, j int) bool { return string(list[i].From) < string(list[j].From) })
	merged := list[:0]
	for _, r := range list {
		if n := len(merged); n > 0 && follows(merged[n-1].To, r.From) {
			if string(r.To) > string(merged[n-1].To) {
				merged[n-1].To = r.To
			}
			continue
		}
		merged = append(merged, r)
	}
	return merged
}

// follows reports whether there is no cell between a and b.
func follows(a, b []byte) bool {
	if string(b) <= string(a) {
		return true
	}
	if a[CellSize-1] != Levels { // the cell itself; what follows is in it
		return string(a[:CellSize-1]) == string(b[:CellSize-1]) && a[CellSize-1]+1 == b[CellSize-1]
	}
	// The last cell of a square: b has to be the next position.
	hi, lo := uint64(0), binary.BigEndian.Uint64(a[5:13])
	for _, c := range a[:5] {
		hi = hi<<8 | uint64(c)
	}
	if lo++; lo == 0 {
		hi++
	}
	var next [13]byte
	for i := range 5 {
		next[i] = byte(hi >> (8 * (4 - i)))
	}
	binary.BigEndian.PutUint64(next[5:], lo)
	return string(next[:]) == string(b[:CellSize-1])
}

// AppendBox appends a box as the value of an entry: 16 bytes for a point, else 32.
func AppendBox(b []byte, box Box) []byte {
	b = appendPoint(b, Point{box.MinX, box.MinY})
	if box.MinX == box.MaxX && box.MinY == box.MaxY {
		return b
	}
	return appendPoint(b, Point{box.MaxX, box.MaxY})
}

// ReadBox reads what AppendBox has written.
func ReadBox(b []byte) (box Box, ok bool) {
	if len(b) != 16 && len(b) != 32 {
		return box, false
	}
	at := func(i int) float64 { return math.Float64frombits(binary.LittleEndian.Uint64(b[i:])) }
	box = Box{at(0), at(8), at(0), at(8)}
	if len(b) == 32 {
		box.MaxX, box.MaxY = at(16), at(24)
	}
	return box, true
}
