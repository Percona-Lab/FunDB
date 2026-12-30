package store

import (
	"cmp"
	"slices"
	"strings"

	"vitess.io/vitess/go/mysql/collations"
	"vitess.io/vitess/go/mysql/collations/colldata"
)

// Collation tells how text is compared. The numbers are stored.
type Collation uint8

const (
	IgnoreCase     Collation = iota // utf8mb4_0900_ai_ci, the default: ignores accents and case
	CaseSensitive                   // utf8mb4_0900_as_cs
	BinaryPad                       // utf8mb4_bin: by character code, spaces at the end do not count
	Binary                          // utf8mb4_0900_bin
	IgnoreCaseOnly                  // utf8mb4_0900_as_ci
	IgnoreCasePad                   // utf8mb4_uca1400_ai_ci, MariaDB's default: like the first one, but spaces at the end do not count
	collationCount
)

// The weights are Vitess's copy of MySQL's tables.
var collationData = [collationCount]struct {
	name string
	id   int // in MySQL or MariaDB
	like int // the number of the one with the weights
	colldata.Collation
}{
	{"utf8mb4_0900_ai_ci", 255, 255, nil}, {"utf8mb4_0900_as_cs", 278, 278, nil}, {"utf8mb4_bin", 46, 46, nil}, {"utf8mb4_0900_bin", 309, 309, nil},
	{"utf8mb4_0900_as_ci", 305, 305, nil}, {"utf8mb4_uca1400_ai_ci", 2304, 255, nil},
}

func init() {
	for i := range collationData {
		c := &collationData[i]
		c.Collation = colldata.Lookup(collations.ID(c.like))
	}
	for i := range asciiWeights {
		if w := collationData[IgnoreCase].WeightString(nil, []byte{byte(i)}, 0); len(w) == 2 {
			asciiWeights[i] = uint16(w[0])<<8 | uint16(w[1])
		} else if len(w) != 0 {
			panic("an ASCII character with more than one weight")
		}
	}
}

func (c Collation) String() string { return collationData[c].name }

// ID returns MySQL's number for the collation.
func (c Collation) ID() int { return collationData[c].id }

// InMySQL returns the name of the collation that is most like c in MySQL.
func (c Collation) InMySQL() string {
	if c == IgnoreCasePad {
		c = IgnoreCase
	}
	return c.String()
}

// ByCode reports whether text is compared by character code.
func (c Collation) ByCode() bool { return c == Binary || c == BinaryPad }

// Collations lists all collations.
func Collations() (out []Collation) {
	for c := range collationCount {
		out = append(out, c)
	}
	return out
}

// CollationNamed finds a collation by MySQL's name for it.
func CollationNamed(name string) (Collation, bool) {
	for c := range collationCount {
		if strings.EqualFold(name, collationData[c].name) {
			return c, true
		}
	}
	return 0, false
}

// AppendWeight appends bytes that sort as MySQL sorts text. Texts that MySQL
// considers equal have equal weights.
func AppendWeight(b []byte, s string, c Collation) []byte {
	switch c {
	case BinaryPad:
		return append(b, strings.TrimRight(s, " ")...)
	case Binary:
		return append(b, s...)
	case IgnoreCasePad:
		s, c = strings.TrimRight(s, " "), IgnoreCase
	}
	if c == IgnoreCase && isASCII(s) {
		b = slices.Grow(b, 2*len(s)+2)
		for i := range len(s) {
			if w := asciiWeights[s[i]]; w != 0 {
				b = append(b, byte(w>>8), byte(w))
			}
		}
		return b
	}
	return collationData[c].WeightString(b, []byte(s), 0)
}

// asciiWeights has the weights of the ASCII characters in utf8mb4_0900_ai_ci,
// which do not depend on the characters next to them. 0 is for those that do
// not count.
var asciiWeights [128]uint16

func isASCII(s string) bool {
	for i := range len(s) {
		if s[i] >= 0x80 {
			return false
		}
	}
	return true
}

func compareASCII(a, b string) int {
	for i, j := 0, 0; ; i, j = i+1, j+1 {
		for i < len(a) && asciiWeights[a[i]] == 0 {
			i++
		}
		for j < len(b) && asciiWeights[b[j]] == 0 {
			j++
		}
		if i >= len(a) || j >= len(b) {
			return cmp.Compare(max(len(a)-i, 0), max(len(b)-j, 0))
		}
		if x, y := asciiWeights[a[i]], asciiWeights[b[j]]; x != y {
			return cmp.Compare(x, y)
		}
	}
}

// CompareText orders two texts by collation.
func CompareText(a, b string, c Collation) int {
	if a == b {
		return 0
	}
	if c == IgnoreCasePad {
		a, b, c = strings.TrimRight(a, " "), strings.TrimRight(b, " "), IgnoreCase
	}
	switch c {
	case BinaryPad:
		return strings.Compare(strings.TrimRight(a, " "), strings.TrimRight(b, " "))
	case Binary:
		return strings.Compare(a, b)
	case IgnoreCase:
		if isASCII(a) && isASCII(b) {
			return compareASCII(a, b)
		}
	}
	return collationData[c].Collate([]byte(a), []byte(b), false)
}

// LikePattern compiles a LIKE pattern.
func LikePattern(p string, escape rune, c Collation) func(string) bool {
	if c == BinaryPad {
		c = Binary // LIKE compares character by character
	}
	if escape == '%' || escape == '_' { // which then are no wildcards
		var b strings.Builder
		text := []rune(p)
		for i := 0; i < len(text); i++ {
			if text[i] == escape && i+1 < len(text) {
				i++
				b.WriteRune('\\')
			} else if text[i] == escape || text[i] == '\\' {
				b.WriteRune('\\')
			}
			b.WriteRune(text[i])
		}
		p, escape = b.String(), '\\'
	}
	w := collationData[c].Wildcard([]byte(p), '_', '%', escape)
	return func(s string) bool { return w.Match([]byte(s)) }
}

// Collation returns how v, a String, is compared.
func (v Value) Collation() Collation { return Collation(v.Scale) }

// Collated returns v, a String, with another collation.
func (v Value) Collated(c Collation) Value {
	v.Scale = uint8(c)
	return v
}
