package sql

import (
	"errors"
	"math"
	"regexp"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// modes is a value of sql_mode.
type modes struct {
	text        string
	parser      pmysql.SQLMode
	strict      bool
	fullGroupBy bool
	noZeroDate  bool
	zeroID      bool // NO_AUTO_VALUE_ON_ZERO
	signed      bool // NO_UNSIGNED_SUBTRACTION
	divide      bool // ERROR_FOR_DIVISION_BY_ZERO
	noZeroIn    bool // NO_ZERO_IN_DATE
	invalid     bool // ALLOW_INVALID_DATES
	truncate    bool // TIME_TRUNCATE_FRACTIONAL
	oracle      bool // ORACLE, see oracle.go
	together    bool // SIMULTANEOUS_ASSIGNMENT
	emptyNull   bool // EMPTY_STRING_IS_NULL
}

// DefaultMode is MySQL's default sql_mode.
const DefaultMode = "ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION"

// modeNames are the supported modes in the order in which MySQL lists them.
// Those without a parser flag make no difference here or are looked at below.
var modeNames = []struct {
	name string
	flag pmysql.SQLMode
}{
	{"REAL_AS_FLOAT", pmysql.ModeRealAsFloat}, {"PIPES_AS_CONCAT", pmysql.ModePipesAsConcat}, {"ANSI_QUOTES", pmysql.ModeANSIQuotes}, {"IGNORE_SPACE", pmysql.ModeIgnoreSpace},
	{"ORACLE", pmysql.ModeOracle}, {"NO_KEY_OPTIONS", 0}, {"NO_TABLE_OPTIONS", 0}, {"NO_FIELD_OPTIONS", 0},
	{"ONLY_FULL_GROUP_BY", 0}, {"NO_UNSIGNED_SUBTRACTION", 0}, {"NO_DIR_IN_CREATE", 0}, {"ANSI", 0}, {"NO_AUTO_VALUE_ON_ZERO", 0},
	{"NO_BACKSLASH_ESCAPES", pmysql.ModeNoBackslashEscapes}, {"STRICT_TRANS_TABLES", 0}, {"STRICT_ALL_TABLES", 0},
	{"NO_ZERO_IN_DATE", 0}, {"NO_ZERO_DATE", 0}, {"ALLOW_INVALID_DATES", 0}, {"ERROR_FOR_DIVISION_BY_ZERO", 0}, {"TRADITIONAL", 0},
	{"NO_AUTO_CREATE_USER", 0}, {"HIGH_NOT_PRECEDENCE", pmysql.ModeHighNotPrecedence}, {"NO_ENGINE_SUBSTITUTION", 0}, {"TIME_TRUNCATE_FRACTIONAL", 0},
	{"TIME_ROUND_FRACTIONAL", 0}, // of MariaDB, like NO_AUTO_CREATE_USER
	{"EMPTY_STRING_IS_NULL", 0}, {"SIMULTANEOUS_ASSIGNMENT", 0},
}

const traditional = "TRADITIONAL,STRICT_TRANS_TABLES,STRICT_ALL_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION"

// oracleModes is what ORACLE stands for.
const oracleModes = "PIPES_AS_CONCAT,ANSI_QUOTES,IGNORE_SPACE,ORACLE,NO_KEY_OPTIONS,NO_TABLE_OPTIONS,NO_FIELD_OPTIONS,NO_AUTO_CREATE_USER,SIMULTANEOUS_ASSIGNMENT"

func parseModes(text string, maria bool) (*modes, error) {
	if strings.EqualFold(text, "DEFAULT") {
		if text = DefaultMode; maria {
			text = mariaMode
		}
	}
	text = strings.ToUpper(strings.ReplaceAll(text, " ", ""))
	set := map[string]bool{}
	for _, name := range strings.Split(text, ",") {
		switch name {
		case "":
		case "TRADITIONAL":
			for _, n := range strings.Split(traditional, ",") {
				set[n] = true
			}
			if maria {
				set["NO_AUTO_CREATE_USER"] = true
			}
		case "ANSI":
			for _, n := range strings.Split("REAL_AS_FLOAT,PIPES_AS_CONCAT,ANSI_QUOTES,IGNORE_SPACE,ONLY_FULL_GROUP_BY,ANSI", ",") {
				if n != "ONLY_FULL_GROUP_BY" || !maria {
					set[n] = true
				}
			}
		case "ORACLE":
			for _, n := range strings.Split(oracleModes, ",") {
				set[n] = true
			}
		case "PAD_CHAR_TO_FULL_LENGTH":
			return nil, unsupported("the SQL mode " + name)
		default:
			set[name] = true
		}
	}
	m := &modes{strict: set["STRICT_TRANS_TABLES"] || set["STRICT_ALL_TABLES"], fullGroupBy: set["ONLY_FULL_GROUP_BY"],
		noZeroDate: set["NO_ZERO_DATE"], zeroID: set["NO_AUTO_VALUE_ON_ZERO"], signed: set["NO_UNSIGNED_SUBTRACTION"], divide: set["ERROR_FOR_DIVISION_BY_ZERO"], noZeroIn: set["NO_ZERO_IN_DATE"], invalid: set["ALLOW_INVALID_DATES"], truncate: set["TIME_TRUNCATE_FRACTIONAL"] || maria && !set["TIME_ROUND_FRACTIONAL"],
		oracle: set["ORACLE"], together: set["SIMULTANEOUS_ASSIGNMENT"], emptyNull: set["EMPTY_STRING_IS_NULL"]}
	var names []string
	for _, n := range modeNames {
		if set[n.name] {
			names, m.parser = append(names, n.name), m.parser|n.flag
			delete(set, n.name)
		}
	}
	for name := range set {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, "sql_mode", name)
	}
	m.text = strings.Join(names, ",")
	return m, nil
}

func (s *Session) setModes(text string) error {
	m, err := parseModes(text, s.maria())
	if err != nil {
		return err
	}
	s.modes = m
	s.parser.SetSQLMode(m.parser)
	if s.conn != nil { // clients need it to quote text
		s.conn.UnsetStatus(mysql.SERVER_STATUS_NO_BACKSLASH_ESCAPED)
		s.conn.SetStatus(s.InitialStatus() & mysql.SERVER_STATUS_NO_BACKSLASH_ESCAPED)
	}
	return nil
}

// InitialStatus is what a client is told about the session when it connects.
func (s *Session) InitialStatus() uint16 {
	status := uint16(mysql.SERVER_STATUS_AUTOCOMMIT)
	if s.modes.parser.HasNoBackslashEscapesMode() {
		status |= mysql.SERVER_STATUS_NO_BACKSLASH_ESCAPED
	}
	return status
}

// assign converts v for storage in column c by the rules of the SQL mode.
func (s *Session) assign(c *store.Column, v store.Value, row int) (store.Value, error) {
	return assignIn(s.execution(nil, nil), c, v, row, !s.modes.strict)
}

// assignIn converts v for column c. If adjust is set, it stores the nearest
// valid value instead of failing, and warns.
func assignIn(x *execution, c *store.Column, v store.Value, row int, adjust bool) (store.Value, error) {
	m := x.session.modes
	if v.K == store.Time && c.Type.IsTime() {
		v = today(v, x.clock(), 6)
	}
	if m.truncate && (c.Type.IsTime() || c.Type == store.TimeType) {
		v = cutFraction(v, c.Scale)
	}
	if c.Type.IsTime() && v.IsText() && (!m.noZeroIn || m.invalid) {
		if d, rest, ok := store.ParseLooseDatetime(v.String(), c.Scale, m.invalid); ok && strings.TrimSpace(rest) == "" && (d.IsRealDate() || d.IsZeroDate() || !m.noZeroIn || d.Fields()[1] > 0 && d.Fields()[2] > 0) {
			v = d
		}
	}
	last := x.session.lastTimestamp()
	if c.RowTime != "" { // up to the end of time in all modes
		last = math.MaxUint32
	}
	out, err := assign(c, v, row)
	if err != nil && c.Type.IsFloat() && v.IsText() {
		err = x.session.noFloat(c, v, row, err)
	}
	if err == nil && c.Type == store.TimestampType {
		if out = x.session.utc(out); !out.IsNull() && !out.IsZeroDate() && (out.Time().Unix() <= 0 || out.Time().Unix() > last) {
			err = incorrect("datetime", c, v, row)
		}
	}
	if err == nil && out.IsZeroDate() && x.session.modes.noZeroDate {
		err = incorrect(string(c.Type), c, v, row)
	}
	if err == nil || !adjust {
		return out, err
	}
	var my *mysql.MyError
	if errors.As(err, &my) {
		if my.Code == erNotVector || c.Type == store.GeometryType {
			return out, err
		}
		if my.Code == mysql.ER_DATA_TOO_LONG && c.Type != store.VectorType {
			my = mysql.NewDefaultError(mysql.WARN_DATA_TRUNCATED, c.Name, row)
		}
		if my.Code == erInvalidJSON || my.Code == erInvalidJSONCharset {
			return out, err
		}
		x.adjusted(c, v, row, my)
	}
	out = nearest(c, v)
	if c.Type == store.TimestampType {
		if out = x.session.utc(out); !out.IsNull() && !out.IsZeroDate() && (out.Time().Unix() <= 0 || out.Time().Unix() > last) {
			out = implicitDefault(c)
		}
	}
	return out, nil
}

var fraction = regexp.MustCompile("^([^.]*[0-9])[.]([0-9]+)[ ]*$")

// cutFraction removes the digits of a time after the first scale ones, which
// would be rounded otherwise.
func cutFraction(v store.Value, scale int) store.Value {
	m := fraction.FindStringSubmatch(v.String())
	if m == nil || len(m[2]) <= scale {
		return v
	}
	text := m[1]
	if scale > 0 {
		text += "." + m[2][:scale]
	}
	switch v.K {
	case store.Time:
		v, _, _ = store.ParseTime(text, scale)
	case store.Datetime:
		v, _ = store.ParseExactDatetime(text, scale)
	case store.Decimal, store.Float:
		if d, ok := store.ParseDecimal(text); ok {
			v = d
		}
	case store.String, store.Bytes:
		v.S = text
	}
	return v
}

// adjusted warns about a value that was replaced with the nearest one for c.
func (x *execution) adjusted(c *store.Column, v store.Value, row int, my *mysql.MyError) {
	level, code := "Warning", my.Code
	text := strings.TrimSpace(v.String())
	switch {
	case v.IsNull():
	case c.Type == store.TimeType && (largeMinutes.MatchString(text) || v.IsInteger() || v.K == store.Decimal):
		code = mysql.ER_WARN_DATA_OUT_OF_RANGE
	case x.session.modes.strict: // IGNORE only makes the error a warning
	case c.Type == store.TimestampType || c.Type.IsTime():
		if code = mysql.WARN_DATA_TRUNCATED; v.IsText() {
			if d, rest, ok := store.ParseLooseDatetime(v.S, c.Scale, true); ok && strings.TrimSpace(rest) == "" && !d.IsZeroDate() {
				code = mysql.ER_WARN_DATA_OUT_OF_RANGE
			}
		}
	case c.Type == store.TimeType:
		code = mysql.WARN_DATA_TRUNCATED
	case c.Type == store.DecimalType && code == mysql.ER_TRUNCATED_WRONG_VALUE_FOR_FIELD && startsNumber(text):
		level, code = "Note", mysql.WARN_DATA_TRUNCATED
	}
	if code != my.Code {
		my = mysql.NewDefaultError(code, c.Name, row)
	}
	x.warn(level, my.Code, my.Message)
}

var largeMinutes = regexp.MustCompile(`^-?[0-9]+(:[0-9]+){1,2}$`)

func startsNumber(s string) bool {
	s = strings.TrimLeft(s, "+-. \t")
	return s != "" && s[0] >= '0' && s[0] <= '9'
}

// nearest is what MySQL stores in place of a value that does not fit c.
func nearest(c *store.Column, v store.Value) store.Value {
	switch {
	case v.IsNull():
		return implicitDefault(c)
	case c.Type.IsTime():
		if d, ok := store.ParseDatetime(v.String(), c.Scale); ok {
			if fit, err := assignTime(c, d, 0); err == nil {
				return fit
			}
		}
		return implicitDefault(c)
	case c.Type == store.TimeType:
		if t, _, ok := store.ParseTime(v.String(), c.Scale); ok {
			return t
		}
		return implicitDefault(c)
	case c.Type.IsAddress() && !c.NotNull:
		return store.Value{}
	case c.Type == store.JSONType, c.Type == store.VectorType, c.Type == store.GeometryType, c.Type.IsAddress():
		return implicitDefault(c)
	case c.Type == store.EnumType:
		return c.Member(0)
	case c.Type == store.YearType:
		if startsNumber(v.String()) {
			if y, err := assignYear(c, numberIn(v), 0); err == nil {
				return y
			}
		}
		return store.UintValue(0)
	case c.Type == store.SetType:
		if v.IsText() {
			in := uint64(0)
			for _, part := range strings.Split(v.S, ",") {
				if m, err := assignMember(c, store.StringValue(part), 0); err == nil && part != "" {
					in |= m.N
				}
			}
			return c.Member(in)
		}
		return c.Member(bits(v) & (math.MaxUint64 >> (64 - len(c.Members))))
	case c.Type == store.BitType && v.IsText():
		return store.UintValue(maxInteger(c))
	case c.Type.IsText():
		s := v.String()
		if c.Binary {
			return store.BytesValue(s[:min(len(s), c.Length)])
		}
		if valid := strings.ToValidUTF8(s, "\x00"); valid != s { // cut at the first invalid byte
			s, _, _ = strings.Cut(valid, "\x00")
		}
		if c.Type == store.Text {
			for len(s) > c.Length || !validEnd(s) {
				s = s[:min(len(s)-1, c.Length)]
			}
		} else if r := []rune(s); len(r) > c.Length {
			s = string(r[:c.Length])
		}
		if c.Type == store.Char {
			s = strings.TrimRight(s, " ")
		}
		return store.StringValue(s).Collated(c.Collation)
	}
	if c.Type.IsFloat() {
		f := toNumber(v).Float()
		if c.Unsigned {
			f = max(f, 0)
		}
		limit := math.MaxFloat64
		if c.Type == store.FloatType {
			limit = math.MaxFloat32
		}
		if c.Length > 0 {
			limit = math.Pow10(c.Length-c.Scale) - math.Pow10(-c.Scale)
			f = math.RoundToEven(f*math.Pow10(c.Scale)) / math.Pow10(c.Scale)
		}
		return c.FloatValue(min(max(f, -limit), limit))
	}
	n, isExact := exactNumber(v)
	if !isExact && v.K != store.Float {
		n, isExact = exactNumber(numberIn(v))
	}
	if c.Type == store.DecimalType {
		if isExact {
			if n = n.Rescale(c.Scale); c.Unsigned && n.Unscaled().Sign() < 0 {
				return store.Value{K: store.Decimal, Scale: uint8(c.Scale)}
			} else if n.Digits() <= c.Length {
				return n
			}
		}
		text := strings.Repeat("9", c.Length-c.Scale) + "." + strings.Repeat("9", c.Scale)
		if v.Float() < 0 {
			text = "-" + text
		}
		d, _ := store.ParseDecimal(strings.TrimSuffix(text, "."))
		return d.Rescale(c.Scale)
	}
	if isExact {
		if fit, err := assign(c, n, 0); err == nil {
			return fit
		}
	}
	limit := maxInteger(c)
	switch {
	case v.Float() >= 0 && c.Unsigned:
		return store.UintValue(limit)
	case v.Float() >= 0:
		return store.IntValue(int64(limit))
	case c.Unsigned:
		return store.UintValue(0)
	}
	return store.IntValue(-int64(limit) - 1)
}

// numberIn returns the number at the start of a text, exactly if it is short
// enough, and 0 if there is none.
func numberIn(v store.Value) store.Value {
	s := strings.TrimLeft(v.String(), " \t\r\n")
	end := 0
	for end < len(s) && (s[end] >= '0' && s[end] <= '9' || s[end] == '.' || end == 0 && (s[end] == '-' || s[end] == '+')) {
		end++
	}
	for ; end > 0; end-- {
		if d, ok := store.ParseDecimal(s[:end]); ok {
			return d
		}
	}
	return store.IntValue(0)
}

func validEnd(s string) bool {
	return s == "" || slices.ContainsFunc([]int{1, 2, 3, 4}, func(n int) bool {
		return n <= len(s) && strings.ToValidUTF8(s[len(s)-n:], "") == s[len(s)-n:]
	})
}

// modesOf returns the modes for a number, as MySQL numbers them.
func modesOf(n uint64) string {
	names := []string{"REAL_AS_FLOAT", "PIPES_AS_CONCAT", "ANSI_QUOTES", "IGNORE_SPACE", "", "ONLY_FULL_GROUP_BY", "NO_UNSIGNED_SUBTRACTION",
		"NO_DIR_IN_CREATE", "", "", "", "", "", "", "", "", "", "", "ANSI", "NO_AUTO_VALUE_ON_ZERO", "NO_BACKSLASH_ESCAPES", "STRICT_TRANS_TABLES",
		"STRICT_ALL_TABLES", "NO_ZERO_IN_DATE", "NO_ZERO_DATE", "ALLOW_INVALID_DATES", "ERROR_FOR_DIVISION_BY_ZERO", "TRADITIONAL", "",
		"HIGH_NOT_PRECEDENCE", "NO_ENGINE_SUBSTITUTION", "PAD_CHAR_TO_FULL_LENGTH", "TIME_TRUNCATE_FRACTIONAL"}
	var out []string
	for i, name := range names {
		if n&(1<<i) != 0 && name != "" {
			out = append(out, name)
		}
	}
	return strings.Join(out, ",")
}

// lastTimestamp is the latest that a column of type TIMESTAMP can hold.
func (s *Session) lastTimestamp() int64 {
	if s.maria() {
		return math.MaxUint32
	}
	return math.MaxInt32
}
