package store

import "vitess.io/vitess/go/mysql/collations/colldata"

// CollationID is MySQL's number for utf8mb4_0900_ai_ci, the only collation.
const CollationID = 255

// The weights are Vitess's copy of MySQL's tables.
var collation = colldata.Lookup(CollationID)

// AppendWeight appends bytes that sort as MySQL sorts text. Texts that MySQL
// considers equal have equal weights.
func AppendWeight(b []byte, s string) []byte {
	return collation.WeightString(b, []byte(s), 0)
}

// CompareText orders two texts by collation.
func CompareText(a, b string) int {
	if a == b {
		return 0
	}
	return collation.Collate([]byte(a), []byte(b), false)
}

// binaryCollation is utf8mb4_0900_bin.
var binaryCollation = colldata.Lookup(309)

// LikePattern compiles a LIKE pattern for text compared by collation, or byte by
// byte if binary is set.
func LikePattern(p string, escape rune, binary bool) func(string) bool {
	c := collation
	if binary {
		c = binaryCollation
	}
	w := c.Wildcard([]byte(p), '_', '%', escape)
	return func(s string) bool { return w.Match([]byte(s)) }
}
