// Package srs knows the spatial reference systems of the EPSG dataset, reads definitions in the WKT 1
// form that MySQL uses and transforms coordinates between systems.
//
// Coordinates are as MySQL stores them. In a geographic system x is the longitude and y the latitude,
// in the angular unit of the system, counted from its prime meridian and in the direction of its axes;
// the order of the axes matters only for text and WKB. In a projected system x and y are the easting
// and the northing (or westing and southing, where the projection method says so) in its linear unit.
//
// The built-in systems are in systems.txt.gz, which gen/srsgen.py makes from the EPSG dataset, see NOTICE.
// They are unpacked and parsed when they are needed first.
package srs

import (
	"bufio"
	"bytes"
	"compress/gzip"
	_ "embed"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
)

// Direction is the direction of an axis.
type Direction uint8

const (
	NoDirection Direction = iota // the definition has no axes
	North
	South
	East
	West
	Other
)

func (d Direction) String() string {
	return [...]string{"", "NORTH", "SOUTH", "EAST", "WEST", "OTHER"}[d]
}

// System is a spatial reference system. It does not change once it is in use.
type System struct {
	ID             uint32
	Name           string
	Organization   string // empty: NULL
	OrganizationID uint32
	Definition     string
	Description    string // empty: NULL for the built-in ones

	// Geographic is false for projected systems and for SRID 0.
	Geographic bool

	// The geographic system, which is the base system of a projected one.
	A             float64      // semi-major axis in metres
	InvF          float64      // inverse flattening, 0 for a sphere
	AngularUnit   float64      // radians per unit
	PrimeMeridian float64      // longitude from Greenwich in units
	Axes          [2]Direction // in the order of the definition
	LatLong       bool         // the first axis is the latitude
	HasToWGS84    bool
	ToWGS84       [7]float64 // metres, arc seconds (position vector), parts per million

	// The projected system.
	LinearUnit     float64 // metres per unit
	LinearUnitName string
	Method         int       // EPSG code of the projection method, 0 if it is not known
	Params         []float64 // in the order of the table in methods.go, in the units of the system
	ProjectedAxes  [2]Direction

	wgs84      bool // the geographic system is EPSG 4326
	projection atomic.Pointer[projection]
}

// Projected tells whether the system is a projected one (and not SRID 0).
func (s *System) Projected() bool { return !s.Geographic && s.A != 0 }

// Equivalent tells whether both systems mean the same coordinates. The definition of a system that
// columns use may be replaced only by an equivalent one: names may change, numbers and axes may not.
func (s *System) Equivalent(o *System) bool {
	if s.Geographic != o.Geographic || s.A != o.A || s.InvF != o.InvF || s.AngularUnit != o.AngularUnit ||
		s.PrimeMeridian != o.PrimeMeridian || s.Axes != o.Axes || s.HasToWGS84 != o.HasToWGS84 || s.ToWGS84 != o.ToWGS84 ||
		s.wgs84 != o.wgs84 || s.LinearUnit != o.LinearUnit || s.Method != o.Method || s.ProjectedAxes != o.ProjectedAxes ||
		len(s.Params) != len(o.Params) {
		return false
	}
	for i, v := range s.Params {
		if v != o.Params[i] {
			return false
		}
	}
	return true
}

// Entry is a built-in system as information_schema.ST_SPATIAL_REFERENCE_SYSTEMS shows it.
type Entry struct {
	ID             uint32
	Name           string
	Organization   string // empty: NULL
	OrganizationID uint32
	Definition     string
	Description    string // empty: NULL
}

//go:embed systems.txt.gz
var packed []byte

// catalog is the unpacked list of the built-in systems, sorted by SRID. SRID 0 is not in it.
type catalog struct {
	ids   []uint32
	lines []string
	found []atomic.Pointer[System]
}

var (
	builtin     atomic.Pointer[catalog]
	builtinLock sync.Mutex
	zero        = &System{}
)

func load() *catalog {
	if c := builtin.Load(); c != nil {
		return c
	}
	builtinLock.Lock()
	defer builtinLock.Unlock()
	if c := builtin.Load(); c != nil {
		return c
	}
	z, err := gzip.NewReader(bytes.NewReader(packed))
	if err != nil {
		panic(err)
	}
	var text strings.Builder
	text.Grow(750 << 10)
	if _, err := bufio.NewReader(z).WriteTo(&text); err != nil {
		panic(err)
	}
	lines := strings.Split(strings.TrimSuffix(text.String(), "\n"), "\n")
	c := &catalog{ids: make([]uint32, len(lines)), lines: lines, found: make([]atomic.Pointer[System], len(lines))}
	for i, line := range lines {
		id, _, _ := strings.Cut(line[2:], "\t")
		n, _ := strconv.ParseUint(id, 10, 32)
		c.ids[i] = uint32(n)
	}
	builtin.Store(c)
	return c
}

func (c *catalog) index(id uint32) (int, bool) {
	i := sort.Search(len(c.ids), func(i int) bool { return c.ids[i] >= id })
	return i, i < len(c.ids) && c.ids[i] == id
}

// Find returns the built-in system with an SRID. SRID 0 is a system without name and definition.
func Find(id uint32) (*System, bool) {
	if id == 0 {
		return zero, true
	}
	c := load()
	i, ok := c.index(id)
	if !ok {
		return nil, false
	}
	if s := c.found[i].Load(); s != nil {
		return s, true
	}
	e := c.entry(i)
	s, err := Parse(id, e.Definition)
	if err != nil {
		panic("srs: built-in system " + strconv.Itoa(int(id)) + ": " + err.Error())
	}
	s.Name, s.Organization, s.OrganizationID, s.Description = e.Name, e.Organization, e.OrganizationID, e.Description
	if !c.found[i].CompareAndSwap(nil, s) {
		s = c.found[i].Load()
	}
	return s, true
}

// Exists tells whether there is a built-in system with an SRID.
func Exists(id uint32) bool {
	if id == 0 {
		return true
	}
	_, ok := load().index(id)
	return ok
}

// Count returns the number of built-in systems with SRID 0.
func Count() int { return len(load().ids) + 1 }

// All calls f for the built-in systems in the order of their SRIDs until it returns false. The entry
// is valid only during the call; its strings may be kept.
func All(f func(*Entry) bool) {
	if !f(&Entry{}) {
		return
	}
	c := load()
	for i := range c.lines {
		if e := c.entry(i); !f(&e) {
			return
		}
	}
}

// entry makes the entry of a line, which has the fields separated by tabs:
//
//	G id name description datum id spheroid id a 1/f towgs84 meridian id longitude unit axes
//	P id name description base method parameters unit axes
func (c *catalog) entry(i int) Entry {
	f := strings.Split(c.lines[i], "\t")
	e := Entry{ID: c.ids[i], Name: f[2], Organization: "EPSG", OrganizationID: c.ids[i], Description: f[3]}
	var b strings.Builder
	if f[0] == "G" {
		b.Grow(500)
		writeGeographic(&b, f)
	} else {
		b.Grow(1200)
		b.WriteString(`PROJCS["` + e.Name + `",`)
		base, _ := strconv.Atoi(f[4])
		j, _ := c.index(uint32(base))
		writeGeographic(&b, strings.Split(c.lines[j], "\t"))
		code, _ := strconv.Atoi(f[5])
		m := methods[code]
		b.WriteString(`,PROJECTION["` + m.name + `",AUTHORITY["EPSG","` + f[5] + `"]]`)
		values := strings.Fields(f[6])
		for k, p := range m.params {
			value := ""
			if k < len(values) {
				value = values[k]
			} else {
				value = krovakModification[k-len(values)]
			}
			b.WriteString(`,PARAMETER["` + parameters[p].name + `",` + value + `,AUTHORITY["EPSG","` + strconv.Itoa(p) + `"]]`)
		}
		unit, _ := strconv.Atoi(f[7])
		for _, u := range units {
			if u.Code == unit {
				b.WriteString(`,UNIT["` + u.Name + `",` + number(u.Metres) + `,AUTHORITY["EPSG","` + f[7] + `"]]`)
			}
		}
		writeAxes(&b, f[8])
		b.WriteString(`,AUTHORITY["EPSG","` + f[1] + `"]]`)
	}
	e.Definition = b.String()
	return e
}

func writeGeographic(b *strings.Builder, f []string) {
	b.WriteString(`GEOGCS["` + f[2] + `",DATUM["` + f[4] + `",SPHEROID["` + f[6] + `",` + f[8] + `,` + f[9] + `,AUTHORITY["EPSG","` + f[7] + `"]]`)
	if f[10] != "" {
		b.WriteString(`,TOWGS84[` + strings.ReplaceAll(f[10], " ", ",") + `]`)
	}
	b.WriteString(`,AUTHORITY["EPSG","` + f[5] + `"]],PRIMEM["` + f[11] + `",` + f[13] + `,AUTHORITY["EPSG","` + f[12] + `"]]`)
	if f[14] == "9105" {
		b.WriteString(`,UNIT["grad",0.01570796326794895,AUTHORITY["EPSG","9105"]]`)
	} else {
		b.WriteString(`,UNIT["degree",0.017453292519943278,AUTHORITY["EPSG","9122"]]`)
	}
	writeAxes(b, f[15])
	b.WriteString(`,AUTHORITY["EPSG","` + f[1] + `"]]`)
}

func writeAxes(b *strings.Builder, axes string) {
	f := strings.Split(axes, ",")
	b.WriteString(`,AXIS["` + f[0] + `",` + f[1] + `],AXIS["` + f[2] + `",` + f[3] + `]`)
}

func number(v float64) string { return strconv.FormatFloat(v, 'f', -1, 64) }

// Unit is a unit of length.
type Unit struct {
	Code   int // EPSG code
	Name   string
	Metres float64
}

// Units returns the units of length for information_schema.ST_UNITS_OF_MEASURE and the functions that
// take a unit. All units there are linear.
func Units() []Unit { return units }

// FindUnit looks up a unit of length by its name without regard to upper and lower case.
func FindUnit(name string) (Unit, bool) {
	for _, u := range units {
		if strings.EqualFold(u.Name, name) {
			return u, true
		}
	}
	return Unit{}, false
}
