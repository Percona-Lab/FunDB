package sql

import (
	"math"
	mathbits "math/bits"
	"slices"
	"strings"
	"sync"

	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/geo"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file is about finding rows with SPATIAL indexes. A condition such as
// ST_Contains(polygon, column) or ST_Distance(column, point) < 100 can be true only for
// geometries whose bounding box has a point in common with some other box. The index gives
// the rows for which that is so, and the condition itself is checked for each of them. The
// other box can be that of a column of another table, which makes this a way to join.

// area says that a geometry column is near another geometry if a condition is true.
type area struct {
	src, col int
	other    *expr
	relation geo.Relation // of the column to the other one
	// span and most are set for a limit on the distance.
	span *span
	most *expr
	// maria tells that all systems are planes.
	maria   bool
	catalog *store.Catalog
}

// span is the distance between two geometries.
type span struct {
	args   []*expr
	sphere bool // of ST_Distance_Sphere
	maria  bool
	system *store.Catalog
}

// spatialRanges is about how many ranges of an index a search reads.
const spatialRanges = 8

// flipped has the relation of b to a for that of a to b.
var flipped = map[geo.Relation]geo.Relation{geo.Contains: geo.Within, geo.Within: geo.Contains, geo.Covers: geo.CoveredBy, geo.CoveredBy: geo.Covers}

// findAreas notes what a spatial function tells about the places of its arguments.
func (e *expr) findAreas(name string, maria bool, catalog *store.Catalog, args []*expr) {
	switch name {
	case "st_distance", "st_distance_sphere":
		e.span = &span{args: args, sphere: name == "st_distance_sphere", maria: maria, system: catalog}
		return
	case "mbrequal":
		name = "mbrequals"
	}
	word, isRelation := strings.CutPrefix(name, "st_")
	if !isRelation {
		word, isRelation = strings.CutPrefix(name, "mbr")
	}
	r, known := relationNames[word]
	if !isRelation || !known || r == geo.Disjoint || len(args) != 2 {
		return
	}
	back, differs := flipped[r]
	if !differs {
		back = r
	}
	e.areas = areasOf(args, area{relation: r, maria: maria, catalog: catalog}, back)
}

// areasOf returns an area for each of the first two of args that is a column and does not
// depend on the other one. back is the relation of the second one to the first one.
func areasOf(args []*expr, a area, back geo.Relation) (list []*area) {
	for i, x := range args[:2] {
		o := args[1-i]
		if x.src < 0 || !x.isGeometry() || o.deps&(1<<x.src|perRow) != 0 {
			continue
		}
		one := a
		if one.src, one.col, one.other = x.src, x.col, o; i == 1 {
			one.relation = back
		}
		list = append(list, &one)
	}
	return list
}

// areasIn returns what l op r tells about places: with a limit on a distance, or if it
// asks for a relation to be true.
func areasIn(op opcode.Op, l, r *expr) []*area {
	if op == opcode.EQ {
		if r.areas == nil {
			l, r = r, l
		}
		if r.areas != nil && l.known != nil && l.isInteger() && l.known.N == 1 {
			return r.areas
		}
		return nil
	}
	if op == opcode.GT || op == opcode.GE {
		l, r = r, l
	} else if op != opcode.LT && op != opcode.LE {
		return nil
	}
	if l.span == nil || r.deps&perRow != 0 {
		return nil
	}
	list := areasOf(l.span.args, area{relation: geo.Intersects, span: l.span, most: r, maria: l.span.maria, catalog: l.span.system}, geo.Intersects)
	return slices.DeleteFunc(list, func(a *area) bool { return a.deps()&(1<<a.src) != 0 })
}

// deps are the sources that have to be read before.
func (a *area) deps() uint64 {
	d := a.other.deps
	if a.span != nil {
		d |= a.most.deps
		for _, x := range a.span.args[2:] {
			d |= x.deps
		}
	}
	return d
}

// fixed tells whether the area is the same for the whole statement.
func (a *area) fixed() bool { return a.deps() == 0 }

// spots are boxes, one of which the box of a geometry has to touch.
type spots struct {
	boxes []geo.Box
	space *geo.Space
	// everywhere tells that nothing is known, empty that only empty geometries count.
	everywhere, empty bool
	relation          geo.Relation
	exact             bool // the relation holds for the boxes too
}

func (p *spots) near(b geo.Box) bool {
	if p.everywhere || p.empty {
		return true
	}
	for _, o := range p.boxes {
		if !p.space.Overlap(b, o) {
			continue
		}
		if !p.exact {
			return true
		}
		switch p.relation {
		case geo.Within, geo.CoveredBy:
			return p.space.Covers(o, b)
		case geo.Contains, geo.Covers:
			return p.space.Covers(b, o)
		case geo.Equals:
			return o == b
		}
		return true
	}
	return false
}

// spaceOf says where the coordinates of a column are for an index on it.
func (a *area) spaceOf(c *store.Column) *geo.Space {
	if !a.maria && !c.Exact && c.SRID != nil {
		if y, known := systemOf(a.catalog, *c.SRID); known {
			return y.space
		}
	}
	return geo.Plane
}

func sameSpace(a, b *geo.Space) bool {
	return a.Geographic == b.Geographic && a.A == b.A && a.F == b.F && a.Unit == b.Unit
}

// places finds out where the geometries of column c can be.
func (a *area) places(e *env, c *store.Column) (*spots, error) {
	space := a.spaceOf(c)
	p := &spots{space: space, relation: a.relation, exact: a.span == nil && !space.Geographic}
	v, err := a.other.eval(e)
	if err != nil || v.IsNull() {
		return p, err
	}
	unknown := &spots{everywhere: true}
	srid, g, err := geo.Parse(v.S)
	if err != nil {
		return unknown, nil // the condition itself knows what to do
	}
	sys := noSystem
	if !a.maria {
		var known bool
		if sys, known = systemOf(a.catalog, srid); !known || c.SRID != nil && !c.Exact && *c.SRID != srid || !sameSpace(sys.space, space) {
			return unknown, nil
		}
	}
	box, ok := space.BoxOf(&g)
	if !ok {
		p.empty = a.relation == geo.Equals && a.span == nil
		return p, nil
	}
	if space.Geographic { // whose boxes are calculated
		m := 1e-11 / space.Unit
		box = geo.Box{MinX: box.MinX - m, MinY: box.MinY - m, MaxX: box.MaxX + m, MaxY: box.MaxY + m}
	}
	if a.span == nil {
		p.boxes = []geo.Box{box}
		return p, nil
	}
	if v, err = a.most.eval(e); err != nil || v.IsNull() {
		return p, err
	}
	d := numberValue(v)
	if math.IsNaN(d) || d < 0 {
		return p, nil
	}
	radius := float64(geo.SphereRadius)
	if sys.Geographic {
		if radius = space.Radius(); !a.span.sphere { // where the earth is most curved
			radius = space.A * (1 - space.F) * (1 - space.F)
		}
	}
	if len(a.span.args) > 2 {
		x, err := a.span.args[2].eval(e)
		if err != nil || x.IsNull() {
			return p, err
		}
		if a.span.sphere {
			if radius = numberValue(x); !(radius > 0) {
				return unknown, nil
			}
		} else {
			k, err := (&geoCall{args: []store.Value{x}}).unit(0, sys, srid)
			if err != nil {
				return unknown, nil
			}
			d /= k
		}
	}
	if math.IsInf(d, 0) {
		return unknown, nil
	}
	if !a.span.sphere && !space.Geographic {
		d += (d + max(math.Abs(box.MinX), math.Abs(box.MaxX), math.Abs(box.MinY), math.Abs(box.MaxY))) * 1e-12
		p.boxes = []geo.Box{{MinX: box.MinX - d, MinY: box.MinY - d, MaxX: box.MaxX + d, MaxY: box.MaxY + d}}
		return p, nil
	}
	box = space.Spread(box, d+1e-6, radius)
	p.boxes = []geo.Box{box}
	if !space.Geographic { // these coordinates are degrees, so the world goes on at 180
		if box.MinX < -180 {
			p.boxes = append(p.boxes, geo.Box{MinX: box.MinX + 360, MinY: box.MinY, MaxX: box.MaxX + 360, MaxY: box.MaxY})
		}
		if box.MaxX > 180 {
			p.boxes = append(p.boxes, geo.Box{MinX: box.MinX - 360, MinY: box.MinY, MaxX: box.MaxX - 360, MaxY: box.MaxY})
		}
	}
	return p, nil
}

func numberValue(v store.Value) float64 { return toNumber(v).Float() }

// looked is where a search has to look.
type looked struct {
	once   sync.Once
	places *spots
	near   func(geo.Box) bool
	ranges []fdb.KeyRange
	all    bool // no geometry is empty
	err    error
}

// look finds out what of the index of p to read.
func (e *env) look(p *path, t *store.Table, locking bool) (*looked, error) {
	x, a := e.execution, p.area
	if x == nil || x.trial || x.tx == nil {
		return nil, errUnknown
	}
	l := &looked{}
	if a.fixed() {
		x.mu.Lock()
		if known := x.looks[a]; known != nil {
			l = known
		} else {
			if x.looks == nil {
				x.looks = map[*area]*looked{}
			}
			x.looks[a] = l
		}
		x.mu.Unlock()
	}
	l.once.Do(func() {
		if l.places, l.err = a.places(e, t.Columns[a.col]); l.err != nil {
			return
		}
		l.near = l.places.near
		if l.places.everywhere {
			l.ranges, l.near = []fdb.KeyRange{p.index.SpatialRange()}, nil
			return
		}
		if l.places.empty {
			l.ranges, l.near = []fdb.KeyRange{p.index.EmptyRange()}, nil
		}
		if len(l.places.boxes) == 0 {
			return
		}
		set, all, err := x.levelsOf(t, p.index, locking)
		if l.all, l.err = all, err; err != nil {
			return
		}
		for _, b := range l.places.boxes {
			l.ranges = append(l.ranges, p.index.SpatialRanges(b, set)...)
		}
		if len(l.places.boxes) > 1 {
			l.ranges = joinedRanges(l.ranges)
		}
	})
	return l, l.err
}

// levels is what an execution knows of the entries of an index.
type levels struct {
	set geo.LevelSet
	all bool
}

func (x *execution) levelsOf(t *store.Table, ix *store.Index, locking bool) (geo.LevelSet, bool, error) {
	x.mu.Lock()
	known, ok := x.levels[ix]
	x.mu.Unlock()
	if ok {
		return known.set, known.all, nil
	}
	set, all, err := x.tx.SpatialLevels(t, ix, locking)
	if err != nil || locking {
		return set, all, err
	}
	x.mu.Lock()
	defer x.mu.Unlock()
	if x.levels == nil {
		x.levels = map[*store.Index]levels{}
	}
	x.levels[ix] = levels{set, all}
	return set, all, nil
}

// readPiece reads some ranges of a path.
func (src *source) readPiece(r *running, p *path, ranges []fdb.KeyRange) (*reader, error) {
	rd := src.reader(r, p, ranges, nil, false, false)
	if p.area != nil {
		l, err := r.env.look(p, src.table, false)
		if err != nil {
			return nil, err
		}
		rd.opts.Near = l.near
	}
	return rd, nil
}

// areaOnly tells whether the entries of a SPATIAL index have all columns that are used.
func (src *source) areaOnly(ix *store.Index) bool {
	t := src.table
	for c, used := range src.used {
		if used && (t.Columns[c].Type.IsText() || t.Columns[c].Generated != "" || !slices.Contains(t.PrimaryKey, c) && !(c == ix.Columns[0] && t.HasAll(ix))) {
			return false
		}
	}
	return src.used != nil
}

// indexesFor returns the SPATIAL indexes that can help with an area.
func (src *source) indexesFor(a *area) (list []*store.Index) {
	if src.table == nil {
		return nil
	}
	for _, ix := range src.table.FullText {
		if ix.Spatial != nil && ix.Columns[0] == a.col && ix.State == store.IndexPublic && !ix.Invisible && sameSpace(ix.Spatial.Space(), a.spaceOf(src.table.Columns[a.col])) {
			if refused, _ := src.hinted(ix); !refused {
				list = append(list, ix)
			}
		}
	}
	return list
}

// areaPaths adds the ways to read source n with SPATIAL indexes to list.
func (e *estimator) areaPaths(list []*path, n int, conds []*cond, bound uint64) []*path {
	forced := false
	before := len(list)
	for _, c := range conds {
		if c.expr == nil {
			continue
		}
		for _, a := range c.areas {
			if a.src != n || sourcesOnly(a.deps())&^bound != 0 {
				continue
			}
			for _, ix := range e.sources[n].indexesFor(a) {
				list = append(list, &path{index: ix, area: a, deps: sourcesOnly(a.deps()), used: map[*cond]bool{}})
				_, by := e.sources[n].hinted(ix)
				forced = forced || by
			}
		}
	}
	if forced {
		return list[before:]
	}
	return list
}

// conditionsOf makes conditions of areas that are true whenever the statement returns a row.
func conditionsOf(list []*area) (out []*cond) {
	for _, a := range list {
		out = append(out, &cond{expr: &expr{typ: truthType, src: -1, deps: a.deps() | 1<<a.src, areas: []*area{a}, eval: func(*env) (store.Value, error) { return boolean(true), nil }}, derived: true, hint: true})
	}
	return out
}

// innerAreas translates what is known about the places of source n, which is the result of
// d, to conditions on the sources of d.
func (d *block) innerAreas(n int, list []*area) []*cond {
	var out []*area
	for _, a := range list {
		if a.src != n || !a.fixed() || a.col >= len(d.out) {
			continue
		}
		o := d.out[a.col].expr
		if o.src < 0 || d.sources[o.src].left || d.grouped && !slices.ContainsFunc(d.group, func(g *expr) bool { return g.src == o.src && g.col == o.col }) {
			continue
		}
		in := *a
		in.src, in.col = o.src, o.col
		out = append(out, &in)
	}
	return conditionsOf(out)
}

// Estimates.

// fewPairs is how many rows of another table are looked at to estimate a join.
const fewPairs = 48

// shareOf returns the part of the rows of a table that an area has.
func (e *estimator) shareOf(a *area) float64 {
	if share, known := e.near[a]; known {
		return share
	}
	if e.near == nil {
		e.near = map[*area]float64{}
	}
	e.near[a] = e.shareNear(a)
	return e.near[a]
}

func (e *estimator) shareNear(a *area) float64 {
	const guess = 0.01
	s := e.statsOf(a.src)
	t := e.sources[a.src].table
	deps := a.deps()
	if s == nil || t == nil || len(s.Sample) == 0 || deps&(outerRef|perRow) != 0 || e.planner == nil || e.planner.session == nil {
		return guess
	}
	space := a.spaceOf(t.Columns[a.col])
	var boxes []geo.Box
	for _, row := range s.Sample {
		if len(row) <= a.col {
			return guess
		}
		if row[a.col].K == store.Bytes {
			if b, ok := space.StoredBox(row[a.col].S); ok {
				boxes = append(boxes, b)
			}
		}
	}
	if len(boxes) == 0 {
		return guess
	}
	session := e.planner.session
	before := session.diag
	defer func() { session.diag = before }()
	x := session.execution(nil, e.planner.args)
	x.trial = true
	env := &env{execution: x, rows: make([]store.Row, len(e.sources))}
	found, tried := 0, 0
	try := func() bool {
		p, err := a.places(env, t.Columns[a.col])
		if err != nil {
			return false
		}
		tried += len(boxes)
		for _, b := range boxes {
			if p.near(b) {
				found++
			}
		}
		return true
	}
	if deps == 0 {
		if !try() {
			return guess
		}
	} else {
		from := mathbits.TrailingZeros64(deps)
		if deps != 1<<from || e.sources[from].table == nil || e.statsOf(from) == nil || len(e.stats[from].Sample) == 0 {
			return guess
		}
		sample := e.stats[from].Sample
		step := max(len(sample)/fewPairs, 1)
		for i := 0; i < len(sample); i += step {
			if len(sample[i]) < len(e.sources[from].cols) {
				return guess
			}
			if env.rows[from] = sample[i]; !try() {
				return guess
			}
		}
	}
	share := float64(found) / float64(max(tried, 1))
	if found == 0 {
		share = 0.5 / float64(max(tried, 1))
	}
	return share * float64(len(boxes)) / float64(len(s.Sample))
}

// estimateAreas finds out how many rows fulfil the conditions that a SPATIAL index can help
// with, if a look at the sampled rows does not tell.
func (e *estimator) estimateAreas() {
	for _, list := range append([][]*cond{e.conds}, onOf(e.sources)...) {
		for _, c := range list {
			if c.expr == nil || len(c.areas) == 0 || c.share > 0 {
				continue
			}
			share := 1.0
			for _, a := range c.areas {
				if len(e.sources[a.src].indexesFor(a)) > 0 {
					share = min(share, e.shareOf(a))
				}
			}
			if share < 1 {
				c.share = share
			}
		}
	}
}

// joinedRanges sorts ranges and joins those that overlap.
func joinedRanges(list []fdb.KeyRange) (out []fdb.KeyRange) {
	slices.SortFunc(list, func(a, b fdb.KeyRange) int { return keyOrder(a.Begin, b.Begin) })
	for _, r := range list {
		if n := len(out); n > 0 && keyOrder(r.Begin, out[n-1].End) <= 0 {
			if keyOrder(r.End, out[n-1].End) > 0 {
				out[n-1].End = r.End
			}
			continue
		}
		out = append(out, r)
	}
	return out
}

func keyOrder(a, b fdb.KeyConvertible) int {
	return strings.Compare(string(a.FDBKey()), string(b.FDBKey()))
}

// ORDER BY ST_Distance(column, geometry) LIMIT n looks around the geometry, farther each
// time, until there are enough rows. As with VECTOR indexes, the plan of the block is one
// without this, and what is found goes through ORDER BY and LIMIT.

// closest is what such a search needs to know.
type closest struct {
	area   area // without a limit
	index  *store.Index
	order  *expr
	share  float64 // of the rows that fulfil the conditions
	forced bool
}

// findClosest finds out whether a search may help.
func (b *block) findClosest() *closest {
	if len(b.sources) != 1 || b.sources[0].table == nil || len(b.sources[0].table.FullText) == 0 || b.grouped || b.windows != nil || b.distinct || b.calc || b.limit == nil ||
		len(b.orderBy) == 0 || b.orderBy[0].desc || b.orderBy[0].span == nil || b.locking || len(b.late) > 0 {
		return nil
	}
	src, k := b.sources[0], b.orderBy[0].expr
	for _, a := range areasOf(k.span.args, area{relation: geo.Intersects, span: k.span, most: constant(store.IntValue(0)), maria: k.span.maria, catalog: k.span.system}, geo.Intersects) {
		if sourcesOnly(a.deps()) != 0 || !src.table.Columns[a.col].NotNull {
			continue
		}
		for _, ix := range src.indexesFor(a) {
			c := &closest{area: *a, index: ix, order: k, share: 1}
			_, c.forced = src.hinted(ix)
			if len(src.where) > 0 && b.planned != nil {
				if all := b.planned.rows(0); all > 0 {
					c.share = min(1, max(b.planned.size(0)/all, 1e-9))
				}
			}
			return c
		}
	}
	return nil
}

// pays compares the search with the plan of the block, as for vectors.
func (c *closest) pays(b *block, want int) (most int, ok bool) {
	s := b.planner.statistics(b.sources[0].table)
	if c.forced && s == nil {
		return math.MaxInt, true
	} else if c.forced {
		return int(min(4*max(s.Rows, 1000)+float64(want), 1<<30)), true
	} else if s == nil {
		return 0, false
	}
	width := costPoint + costEntry + costRow + costByte*s.RowBytes
	plan := b.wall(max(b.cost, 1), scanSpeedup)
	if p := b.sources[0].path; p.index == nil && p.eqCols == 0 && len(p.limits) == 0 && p.any == nil { // a plan without a choice has no cost
		plan = b.wall(max(b.cost, s.Rows*(costRow+costByte*s.RowBytes)), scanSpeedup)
	}
	read := 3 * float64(want) / c.share
	cost := 2*(costTrip+spatialRanges*costRange) + b.wall(read*width, lookupSpeedup)
	return int(min(plan*lookupSpeedup/width+float64(want), 1<<30)), cost < plan
}

// begin guesses within which distance the rows are, from the sampled ones.
func (c *closest) begin(r *running, want float64) (float64, error) {
	s := r.planner.statistics(r.sources[0].table)
	if s == nil || len(s.Sample) == 0 {
		return 1, nil
	}
	e := &env{execution: r.env.execution, rows: make([]store.Row, 1), outer: r.env.outer}
	var list []float64
	for _, row := range s.Sample {
		if len(row) <= c.area.col {
			return 1, nil
		}
		e.rows[0] = row
		v, err := c.order.eval(e)
		if err != nil {
			return 0, err
		}
		if !v.IsNull() && v.Float() > 0 {
			list = append(list, v.Float())
		}
	}
	if len(list) == 0 {
		return 1, nil
	}
	slices.Sort(list)
	at := 1.5 * want / c.share / max(s.Rows, 1) * float64(len(s.Sample))
	if at >= 1 {
		return list[min(int(at), len(list)-1)], nil
	}
	return list[0] * math.Sqrt(at), nil
}

// sameDistance tells whether a is a limit on the distance that c is about.
func (c *closest) sameDistance(a *area) bool {
	o := &c.area
	if a.span == nil || a.col != o.col || a.span.sphere != o.span.sphere || len(a.span.args) > 2 || len(o.span.args) > 2 || !a.fixed() {
		return false
	}
	return a.other == o.other || a.other.known != nil && o.other.known != nil && a.other.known.S == o.other.known.S
}

// closestExpected returns how many rows the search should give, or false if there will be none.
func (b *block) closestExpected() (int, bool) {
	want, known := b.wanted()
	if b.closest == nil || !known {
		return 0, false
	}
	_, pays := b.closest.pays(b, want)
	return want, pays
}

// closestRows searches. ok is false if the block has to read the table instead.
func (r *running) closestRows(want uint64) (rows []store.Row, ok bool, err error) {
	c := r.closest
	if c == nil || r.locking || r.env.trial || want == 0 || want > 1<<20 {
		return nil, false, nil
	}
	most, pays := c.pays(r.block, int(want))
	if !pays {
		return nil, false, nil
	}
	radius, err := c.begin(r, float64(want))
	if err != nil {
		return nil, false, err
	}
	src := r.sources[0]
	e := &env{execution: r.env.execution, rows: make([]store.Row, 1), outer: r.env.outer}
	// limits are what the conditions say about the same distance.
	limit := math.Inf(1)
	conds := src.where
	var limits []*area
	for _, x := range conds {
		limits = append(limits, x.areas...)
	}
	if r.having != nil {
		limits = append(limits, r.having.areas...)
	}
	for _, a := range limits {
		if !c.sameDistance(a) {
			continue
		}
		v, err := a.most.eval(e)
		if err != nil {
			return nil, false, err
		}
		if v.IsNull() {
			return nil, true, nil
		}
		limit = min(limit, numberValue(v))
	}
	before, leap := -1, 1.0
	for read := 0; read <= most; {
		last, start := radius >= limit, read
		a := c.area
		a.most = constant(store.FloatValue(min(radius, limit)))
		p := &path{index: c.index, area: &a, used: map[*cond]bool{}}
		p.finish(src, 0, false)
		l, err := e.look(p, src.table, false)
		if err != nil || l.places.everywhere || !l.all && len(l.places.boxes) > 0 {
			return nil, false, err
		}
		rd := src.reader(r, p, l.ranges, nil, false, false)
		rd.opts.Near = l.near
		rows = nil
		size := 0
		for read <= most {
			row, err := rd.next()
			if err != nil {
				return nil, false, err
			}
			if row == nil {
				break
			}
			if read++; read%256 == 0 {
				if err := r.check(); err != nil {
					return nil, false, err
				}
			}
			e.rows[0] = row
			if ok, err := allHold(conds, e); !ok || err != nil {
				if err != nil {
					return nil, false, err
				}
				continue
			}
			if d, err := c.order.eval(e); err != nil {
				return nil, false, err
			} else if d.IsNull() || !last && d.Float() > radius {
				continue
			}
			if r.having != nil {
				if v, err := r.having.eval(e); err != nil {
					return nil, false, err
				} else if v.IsNull() || !truth(v) {
					continue
				}
			}
			n := rowBytes(row)
			if err := r.env.grow(n); err != nil {
				return nil, false, err
			}
			size += n
			rows = append(rows, row)
		}
		if read > most {
			break
		}
		if last || uint64(len(rows)) >= want {
			return rows, true, nil
		}
		r.env.release(size)
		grow := 4.0
		if n := len(rows); n > 0 {
			grow = min(max(1.3*math.Sqrt(float64(want)/float64(n)), 1.5), 8)
		}
		got := read - start
		if s := r.planner.statistics(src.table); s != nil && float64(got) > 0.9*s.Rows && got > 100 {
			break // reading the table is cheaper than reading it again by the index
		}
		// Nothing more in a larger area: the rest is far away, or there is none.
		if got == before {
			leap *= 8
			leap *= leap
			grow = leap
		} else {
			before, leap = got, 1
		}
		if radius *= grow; math.IsInf(radius, 0) {
			break
		}
		read += 30 // so that it ends if there is nothing to find
	}
	return nil, false, nil
}

// nearestOrClosest searches with a VECTOR or a SPATIAL index if that helps with ORDER BY.
func (r *running) nearestOrClosest(want uint64) (rows []store.Row, ok bool, err error) {
	if r.closest != nil {
		return r.closestRows(want)
	}
	return r.nearestRows(want)
}
