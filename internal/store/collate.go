package store

import (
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
	collationCount
)

// The weights are Vitess's copy of MySQL's tables.
var collationData = [collationCount]struct {
	name string
	id   int // MySQL's number
	colldata.Collation
}{
	{"utf8mb4_0900_ai_ci", 255, nil}, {"utf8mb4_0900_as_cs", 278, nil}, {"utf8mb4_bin", 46, nil}, {"utf8mb4_0900_bin", 309, nil},
	{"utf8mb4_0900_as_ci", 305, nil},
}

func init() {
	for i := range collationData {
		c := &collationData[i]
		c.Collation = colldata.Lookup(collations.ID(c.id))
	}
}

func (c Collation) String() string { return collationData[c].name }

// ID returns MySQL's number for the collation.
func (c Collation) ID() int { return collationData[c].id }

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
	}
	return collationData[c].WeightString(b, []byte(s), 0)
}

// CompareText orders two texts by collation.
func CompareText(a, b string, c Collation) int {
	if a == b {
		return 0
	}
	switch c {
	case BinaryPad:
		return strings.Compare(strings.TrimRight(a, " "), strings.TrimRight(b, " "))
	case Binary:
		return strings.Compare(a, b)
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
