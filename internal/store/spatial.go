package store

import (
	"bytes"
	"slices"
	"sync/atomic"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/geo"
)

// This file is about SPATIAL indexes. A row has one entry, under the cell that its bounding
// box belongs to:
//
//	entrySpace, cell, primary key -> bounding box
//	levelSpace, level             -> nothing
//
// The second kind tells which sizes of cells have entries, or had some, so that a search
// need not look at the others. An empty geometry has an entry without a bounding box, after
// all others and with the level noPlace. The keys for levels are never deleted.

// SpatialIndex is what makes an index a SPATIAL index. It says on which earth the
// coordinates are, as those who write rows do not look up spatial reference systems.
type SpatialIndex struct {
	// Axis is the semi-major axis in metres, 0 if the coordinates are on a plane.
	Axis       float64 `json:"axis,omitempty"`
	Flattening float64 `json:"flattening,omitempty"`
	Unit       float64 `json:"unit,omitempty"` // radians

	space *geo.Space
}

const (
	entrySpace = 0x01
	levelSpace = 0x02
	noPlace    = 63
)

// NewSpatialIndex returns the definition for an index on coordinates in a space.
func NewSpatialIndex(s *geo.Space) *SpatialIndex {
	if !s.Geographic {
		return &SpatialIndex{}
	}
	return &SpatialIndex{Axis: s.A, Flattening: s.F, Unit: s.Unit}
}

// Space returns where the coordinates are.
func (x *SpatialIndex) Space() *geo.Space {
	if x.space != nil {
		return x.space
	}
	if x.Axis == 0 {
		return geo.Plane
	}
	return geo.NewSpace(x.Axis, x.Flattening, x.Unit)
}

// Same tells whether two indexes would have the same entries.
func (x *SpatialIndex) Same(o *SpatialIndex) bool {
	return x.Axis == o.Axis && x.Flattening == o.Flattening && x.Unit == o.Unit
}

// bind returns a copy that has what the entries need.
func (x *SpatialIndex) bind() *SpatialIndex {
	return &SpatialIndex{Axis: x.Axis, Flattening: x.Flattening, Unit: x.Unit, space: x.Space()}
}

func (ix *Index) levelKey(level uint8) fdb.Key {
	return append(slices.Clip(ix.prefix), levelSpace, level)
}

// isLevel tells whether k is a key of that kind in ix.
func (ix *Index) isLevel(k []byte) bool {
	return ix.Spatial != nil && len(k) == len(ix.prefix)+2 && k[len(ix.prefix)] == levelSpace
}

// spatialEntry returns the entry of a row, or nil if the value is NULL.
func (t *Table) spatialEntry(ix *Index, row Row) (k fdb.Key, v []byte, level uint8) {
	if row == nil || row[ix.Columns[0]].IsNull() {
		return nil, nil, 0
	}
	space := ix.Spatial.Space()
	box, ok := space.StoredBox(row[ix.Columns[0]].S)
	if !ok {
		v = []byte{}
		if _, isPoint := geo.PointOf(row[ix.Columns[0]].S); isPoint { // not on the globe
			v = geo.AppendBox(nil, box)
		}
		return append(ix.emptyKey(), packValues(nil, row, t.PrimaryKey)...), v, noPlace
	}
	cell := space.CellOf(box)
	k = make(fdb.Key, 0, len(ix.prefix)+1+geo.CellSize+20)
	k = append(append(k, ix.prefix...), entrySpace)
	k = append(cell.Append(k), packValues(nil, row, t.PrimaryKey)...)
	return k, geo.AppendBox(nil, box), cell.Level()
}

// emptyKey begins the entries of empty geometries, and of those with coordinates that do not exist.
func (ix *Index) emptyKey() fdb.Key {
	return append(append(slices.Clip(ix.prefix), entrySpace), bytes.Repeat([]byte{0xFF}, geo.CellSize)...)
}

// EmptyRange is that of the entries of empty geometries.
func (ix *Index) EmptyRange() fdb.KeyRange { return prefixRange(ix.emptyKey()) }

// decodeSpatialEntry is decodeIndexEntry for a SPATIAL index. The box of a point is the point.
func (t *Table) decodeSpatialEntry(ix *Index, kv fdb.KeyValue, columns bool) (fdb.Key, Row, error) {
	start := len(ix.prefix) + 1 + geo.CellSize
	if len(kv.Key) <= start {
		return nil, nil, errCorruptRow
	}
	pk := kv.Key[start:]
	if !columns {
		return appendKey(t.rowPrefix, pk...), nil, nil
	}
	row := make(Row, len(t.Columns))
	if c := t.Columns[ix.Columns[0]]; c.Shape == geo.PointType && c.SRID != nil {
		box, ok := geo.ReadBox(kv.Value)
		if !ok {
			return nil, nil, errCorruptRow
		}
		row[ix.Columns[0]] = BytesValue(geo.StoredPoint(*c.SRID, geo.Point{X: box.MinX, Y: box.MinY}))
	}
	return nil, row, t.decodeKey(row, pk, t.PrimaryKey, nil)
}

// HasAll tells whether the entries of a SPATIAL index have the whole value of its column.
func (t *Table) HasAll(ix *Index) bool {
	c := t.Columns[ix.Columns[0]]
	return c.Shape == geo.PointType && c.SRID != nil && c.NotNull
}

// cellLevels is what a server knows of the levels of an index. They are committed, and stay.
type cellLevels struct {
	atomic.Uint64
	learning atomic.Bool
}

func (d *DB) levelsOf(tab *Table, ix *Index) *cellLevels {
	id := indexID{tab.ID, ix.ID}
	if x, ok := d.levels.Load(id); ok {
		return x.(*cellLevels)
	}
	x, _ := d.levels.LoadOrStore(id, &cellLevels{})
	return x.(*cellLevels)
}

// putSpatial makes the entry of a row that was old that of row. Either can be nil.
func (b *Batch) putSpatial(tab *Table, ix *Index, old, row Row) {
	c := ix.Columns[0]
	if old != nil && row != nil && old[c].K == row[c].K && old[c].S == row[c].S && string(tab.RowKey(old)) == string(tab.RowKey(row)) {
		return
	}
	before, _, _ := tab.spatialEntry(ix, old)
	k, v, level := tab.spatialEntry(ix, row)
	if before != nil && string(before) != string(k) {
		b.put(before, nil)
	}
	if k == nil {
		return
	}
	b.put(k, v)
	known := b.tx.db.levelsOf(tab, ix)
	if known.Load()&(1<<level) == 0 {
		b.put(ix.levelKey(level), []byte{})
		b.unknown = append(b.unknown, func() { b.tx.db.learnLevels(tab, ix) })
	}
}

// learnLevels reads the levels of an index in the background, so that writers need not
// store them again.
func (d *DB) learnLevels(tab *Table, ix *Index) {
	known := d.levelsOf(tab, ix)
	if !known.learning.CompareAndSwap(false, true) {
		return
	}
	go func() {
		defer known.learning.Store(false)
		// Without this knowledge the writers do a little more, so an error does not matter.
		_ = d.update(func(t *Txn) error {
			t.Unlogged = true
			kvs, err := t.tr.Snapshot().GetRange(ix.levelRange(), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			known.Or(uint64(levelsIn(kvs)))
			return err
		})
	}()
}

func (ix *Index) levelRange() fdb.KeyRange {
	return prefixRange(appendKey(ix.prefix, levelSpace))
}

func levelsIn(kvs []fdb.KeyValue) (set geo.LevelSet) {
	for _, kv := range kvs {
		set = set.Add(kv.Key[len(kv.Key)-1])
	}
	return set
}

// SpatialLevels returns the levels that have entries in a SPATIAL index. all is false if
// some geometries are empty.
func (t *Txn) SpatialLevels(tab *Table, ix *Index, locking bool) (set geo.LevelSet, all bool, err error) {
	t.use(tab)
	view, err := t.view(tab, locking)
	if err != nil {
		return 0, false, err
	}
	r := ix.levelRange()
	if locking { // a new level brings rows that this has not seen
		t.relyOn(&span{begin: r.Begin.FDBKey(), end: r.End.FDBKey()})
	}
	t.countRequests(1)
	kvs, err := view.GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
	set = levelsIn(kvs)
	return set &^ (1 << noPlace), set&(1<<noPlace) == 0, err
}

// SpatialRanges returns, in order, the ranges of the entries whose boxes can have a point
// in common with box.
func (ix *Index) SpatialRanges(box geo.Box, set geo.LevelSet) (out []fdb.KeyRange) {
	if set == 0 {
		return nil
	}
	base := appendKey(ix.prefix, entrySpace)
	for _, r := range ix.Spatial.Space().Search(box, set, mostRanges) {
		out = append(out, fdb.KeyRange{Begin: appendKey(base, r.From...), End: append(appendKey(base, r.To...), 0xff)})
	}
	return out
}

// SpatialRange returns the range of all entries.
func (ix *Index) SpatialRange() fdb.KeyRange { return prefixRange(appendKey(ix.prefix, entrySpace)) }

// mostRanges is into about how many ranges a search is divided. With more of them it reads
// fewer entries in vain, but each range is a request.
const mostRanges = 16

// isLevelOf tells whether k says that some SPATIAL index of t has a level.
func isLevelOf(t *Table, k fdb.Key) bool {
	return slices.ContainsFunc(t.FullText, func(ix *Index) bool { return bytes.HasPrefix(k, ix.prefix) && ix.isLevel(k) })
}
