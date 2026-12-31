package srs

import (
	"fmt"
	"math"
	"strconv"
	"strings"
)

// Error is an error with the number, the SQLSTATE and the text that MySQL gives.
type Error struct {
	Number int
	State  string
	Text   string
}

func (e *Error) Error() string { return e.Text }

// Numbers of the errors of this package.
const (
	ErrParse                = 3517 // ER_SRS_PARSE_ERROR
	ErrMissingParameter     = 3518 // ER_SRS_PROJ_PARAMETER_MISSING
	ErrAxes                 = 3736 // ER_SRS_GEOGCS_INVALID_AXES
	ErrSemiMajorAxis        = 3737 // ER_SRS_INVALID_SEMI_MAJOR_AXIS
	ErrInverseFlattening    = 3738 // ER_SRS_INVALID_INVERSE_FLATTENING
	ErrAngularUnit          = 3739 // ER_SRS_INVALID_ANGULAR_UNIT
	ErrPrimeMeridian        = 3740 // ER_SRS_INVALID_PRIME_MERIDIAN
	ErrSourceNotSupported   = 3741 // ER_TRANSFORM_SOURCE_SRS_NOT_SUPPORTED
	ErrTargetNotSupported   = 3742 // ER_TRANSFORM_TARGET_SRS_NOT_SUPPORTED
	ErrSourceMissingToWGS84 = 3743 // ER_TRANSFORM_SOURCE_SRS_MISSING_TOWGS84
	ErrTargetMissingToWGS84 = 3744 // ER_TRANSFORM_TARGET_SRS_MISSING_TOWGS84
	ErrLatitude             = 4105 // ER_SRS_INVALID_LATITUDE_OF_ORIGIN
	ErrLongitude            = 4106 // ER_SRS_INVALID_LONGITUDE_OF_ORIGIN
	ErrUnusedParameter      = 4107 // ER_SRS_UNUSED_PROJ_PARAMETER_PRESENT
	ErrHeight               = 4124 // ER_SRS_INVALID_HEIGHT
	ErrScale                = 4125 // ER_SRS_INVALID_SCALING
	ErrZoneWidth            = 4126 // ER_SRS_INVALID_ZONE_WIDTH
	ErrPolarLatitude        = 4127 // ER_SRS_INVALID_LATITUDE_POLAR_STERE_VAR_A
)

func invalid(number int, format string, args ...any) error {
	state := "SR002"
	switch number {
	case ErrMissingParameter:
		state = "SR003"
	case ErrSourceNotSupported, ErrTargetNotSupported, ErrSourceMissingToWGS84, ErrTargetMissingToWGS84:
		state = "22S00"
	}
	return &Error{number, state, fmt.Sprintf(format, args...)}
}

// reader reads a definition. After the first mistake it stays at the end and bad is set.
type reader struct {
	text    string
	closing []byte // the brackets that are open
	bad     bool
}

func (r *reader) fail() { r.bad, r.text = true, "" }

func (r *reader) skip() {
	r.text = strings.TrimLeft(r.text, " \t\r\n\v\f")
}

// is reads a character if it is the next one.
func (r *reader) is(c byte) bool {
	r.skip()
	if r.text == "" || r.text[0] != c {
		return false
	}
	r.text = r.text[1:]
	return true
}

func (r *reader) comma() {
	if !r.is(',') {
		r.fail()
	}
}

// word returns the next word without reading it, in upper case.
func (r *reader) word() string {
	r.skip()
	n := 0
	for n < len(r.text) && (r.text[n]|0x20 >= 'a' && r.text[n]|0x20 <= 'z' || r.text[n] >= '0' && r.text[n] <= '9' || r.text[n] == '_') {
		n++
	}
	return strings.ToUpper(r.text[:n])
}

// open reads a keyword with its bracket.
func (r *reader) open(word string) {
	if r.word() != word {
		r.fail()
		return
	}
	r.text = r.text[len(word):]
	switch {
	case r.is('['):
		r.closing = append(r.closing, ']')
	case r.is('('):
		r.closing = append(r.closing, ')')
	default:
		r.fail()
	}
}

// next reads a comma if one of the words follows it.
func (r *reader) next(word string) bool {
	rest := r.text
	if r.is(',') && r.word() == word {
		return true
	}
	if !r.bad {
		r.text = rest
	}
	return false
}

func (r *reader) close() {
	if r.bad || !r.is(r.closing[len(r.closing)-1]) {
		r.fail()
		return
	}
	r.closing = r.closing[:len(r.closing)-1]
}

func (r *reader) quoted() string {
	if !r.is('"') {
		r.fail()
		return ""
	}
	s, rest, ok := strings.Cut(r.text, `"`)
	if !ok || s == "" {
		r.fail()
		return ""
	}
	r.text = rest
	return s
}

func (r *reader) number() float64 {
	r.skip()
	n, digits := 0, 0
	at := func(set string) bool { return n < len(r.text) && strings.IndexByte(set, r.text[n]) >= 0 }
	if at("+-") {
		n++
	}
	for at("0123456789") {
		n, digits = n+1, digits+1
	}
	if at(".") {
		n++
		for at("0123456789") {
			n, digits = n+1, digits+1
		}
	}
	if digits > 0 && at("eE") {
		n++
		if at("+-") {
			n++
		}
		if !at("0123456789") {
			r.fail()
			return 0
		}
		for at("0123456789") {
			n++
		}
	}
	v, err := strconv.ParseFloat(r.text[:n], 64)
	if digits == 0 || err != nil {
		r.fail()
		return 0
	}
	r.text = r.text[n:]
	return v
}

type authority struct{ name, code string }

// epsg returns the code if it is one of EPSG.
func (a authority) epsg() string {
	if strings.EqualFold(a.name, "EPSG") {
		return a.code
	}
	return ""
}

// authority reads an optional AUTHORITY clause.
func (r *reader) authority() (a authority) {
	if r.next("AUTHORITY") {
		r.open("AUTHORITY")
		a.name = r.quoted()
		r.comma()
		a.code = r.quoted()
		r.close()
	}
	return a
}

func (r *reader) unit() (name string, factor float64) {
	r.open("UNIT")
	name = r.quoted()
	r.comma()
	factor = r.number()
	r.authority()
	r.close()
	return name, factor
}

func (r *reader) axes() (a [2]Direction) {
	for i := range a {
		r.comma()
		r.open("AXIS")
		r.quoted()
		r.comma()
		switch w := r.word(); w {
		case "NORTH":
			a[i] = North
		case "SOUTH":
			a[i] = South
		case "EAST":
			a[i] = East
		case "WEST":
			a[i] = West
		case "OTHER":
			a[i] = Other
		default:
			r.fail()
			continue
		}
		r.text = r.text[len(a[i].String()):]
		r.close()
	}
	return a
}

func (r *reader) geographic(s *System) {
	r.open("GEOGCS")
	r.quoted()
	r.comma()
	r.open("DATUM")
	r.quoted()
	r.comma()
	r.open("SPHEROID")
	r.quoted()
	r.comma()
	s.A = r.number()
	r.comma()
	s.InvF = r.number()
	r.authority()
	r.close()
	if r.next("TOWGS84") {
		r.open("TOWGS84")
		for i := range s.ToWGS84 {
			if i > 0 {
				r.comma()
			}
			s.ToWGS84[i] = r.number()
		}
		r.close()
		s.HasToWGS84 = true
	}
	r.authority()
	r.close()
	r.comma()
	r.open("PRIMEM")
	r.quoted()
	r.comma()
	s.PrimeMeridian = r.number()
	r.authority()
	r.close()
	r.comma()
	_, s.AngularUnit = r.unit()
	s.Axes = r.axes()
	code, err := strconv.Atoi(r.authority().epsg())
	r.close()
	s.LatLong = s.Axes[0] == North || s.Axes[0] == South
	s.wgs84 = err == nil && code == 4326 && s.A == 6378137 && s.InvF == 298.257223563 && s.PrimeMeridian == 0 &&
		s.AngularUnit == degree && s.Axes == [2]Direction{North, East}
}

type given struct {
	name  string
	value float64
	auth  authority
}

// Parse reads the definition of a system in the form of CREATE SPATIAL REFERENCE SYSTEM and checks it
// as MySQL does. The SRID is for the messages. The name and the organization are left to the caller.
func Parse(id uint32, definition string) (*System, error) {
	s := &System{ID: id, Definition: definition}
	r := &reader{text: definition}
	var projection given
	var values []given
	projected := r.word() == "PROJCS"
	if projected {
		r.open("PROJCS")
		r.quoted()
		r.comma()
		r.geographic(s)
		r.comma()
		r.open("PROJECTION")
		projection.name = r.quoted()
		projection.auth = r.authority()
		r.close()
		for r.next("PARAMETER") {
			r.open("PARAMETER")
			var p given
			p.name = r.quoted()
			r.comma()
			p.value = r.number()
			p.auth = r.authority()
			r.close()
			values = append(values, p)
		}
		r.comma()
		s.LinearUnitName, s.LinearUnit = r.unit()
		if r.next("AXIS") {
			// axes reads the comma itself.
			r.text = "," + r.text
			s.ProjectedAxes = r.axes()
		}
		r.authority()
		r.close()
	} else {
		r.geographic(s)
		s.Geographic = true
	}
	r.skip()
	if r.bad || r.text != "" {
		return nil, invalid(ErrParse, "Can't parse the spatial reference system definition of SRID %d.", id)
	}
	if err := s.check(); err != nil {
		return nil, err
	}
	if projected {
		if err := s.setMethod(projection, values); err != nil {
			return nil, err
		}
	}
	return s, nil
}

func (s *System) check() error {
	switch {
	case !(s.A > 0):
		return invalid(ErrSemiMajorAxis, "The length of the semi-major axis must be a positive number.")
	case s.InvF != 0 && !(s.InvF > 1):
		return invalid(ErrInverseFlattening, "The inverse flattening must be larger than 1.0, or 0.0 if the ellipsoid is a sphere.")
	case !(s.AngularUnit > 0):
		return invalid(ErrAngularUnit, "The angular unit conversion factor must be a positive number.")
	case !s.within(s.PrimeMeridian, math.Pi):
		return invalid(ErrPrimeMeridian, "The prime meridian must be within (-180, 180] degrees, specified in the SRS angular unit.")
	}
	vertical := func(d Direction) bool { return d == North || d == South }
	horizontal := func(d Direction) bool { return d == East || d == West }
	if a, b := s.Axes[0], s.Axes[1]; !(vertical(a) && horizontal(b) || horizontal(a) && vertical(b)) {
		return invalid(ErrAxes, "The spatial reference system definition for SRID %d specifies invalid geographic axes '%s' and '%s'. One axis must be NORTH or SOUTH and the other must be EAST or WEST.", s.ID, a, b)
	}
	return nil
}

// within tells whether an angle in the unit of the system is in [-limit, limit] radians.
func (s *System) within(v, limit float64) bool { return math.Abs(v*s.AngularUnit) <= limit*(1+1e-15) }

func (s *System) setMethod(projection given, values []given) error {
	code, _ := strconv.Atoi(projection.auth.epsg())
	m := methods[code]
	if m == nil {
		return nil // MySQL accepts any method, but does not transform with it.
	}
	err := s.setParameters(code, m, values)
	if code == 1078 || code == 9827 {
		return nil // MySQL does not know these methods and does not check their parameters.
	}
	return err
}

func (s *System) setParameters(code int, m *method, values []given) error {
	params := make([]float64, len(m.params))
	seen := make([]bool, len(m.params))
	for _, v := range values {
		used := false
		for i, p := range m.params {
			// A later value replaces an earlier one.
			if e := v.auth.epsg(); e == strconv.Itoa(p) || e == "" && strings.EqualFold(v.name, parameters[p].alias) {
				params[i], seen[i], used = v.value, true, true
			}
		}
		if !used {
			return invalid(ErrUnusedParameter, `The spatial reference system definition for SRID %d contains unused projection parameter "%s".`, s.ID, v.name)
		}
	}
	for i, p := range m.params {
		if !seen[i] {
			return invalid(ErrMissingParameter, "The spatial reference system definition for SRID %d does not specify the mandatory %s (EPSG %d) projection parameter.", s.ID, parameters[p].alias, p)
		}
		v := params[i]
		switch parameters[p].kind {
		case latitude:
			if !s.within(v, math.Pi/2) {
				return invalid(ErrLatitude, "Latitude of origin must be within [-90, 90] degrees, specified in the SRS angular unit.")
			}
			if code == 9810 && !s.within(math.Pi/2/s.AngularUnit-math.Abs(v), 1e-12) {
				return invalid(ErrPolarLatitude, "Latitude of origin must be +-90 degrees, specified in the SRS angular unit, in Polar Stereographic (variant A) projection method (EPSG:9810).")
			}
		case longitude:
			if !s.within(v, math.Pi) {
				return invalid(ErrLongitude, "Longitude of origin must be within (-180, 180] degrees, specified in the SRS angular unit.")
			}
		case scale:
			if v < 0 {
				return invalid(ErrScale, "Scaling parameter must be non negative.")
			}
		case height:
			if v < 0 {
				return invalid(ErrHeight, "Height parameter must be non negative.")
			}
		case zoneWidth:
			if degrees := math.Round(v*s.AngularUnit*180/math.Pi*1e9) / 1e9; degrees < 1 || degrees > 60 || degrees != math.Trunc(degrees) {
				return invalid(ErrZoneWidth, "Zone width parameter must be an integer between 1-60.")
			}
		}
	}
	s.Method, s.Params = code, params
	return nil
}
