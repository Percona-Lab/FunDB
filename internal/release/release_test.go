package release

import (
	"regexp"
	"testing"
)

// The packages' versions are compared number by number, and Go, Cargo and others
// do not take leading zeros.
func TestVersion(t *testing.T) {
	if !regexp.MustCompile(`^[2-9][0-9]\.([1-9]|1[0-2])\.[1-9][0-9]*$`).MatchString(Version) {
		t.Errorf("%s is not YEAR.MONTH.NUMBER", Version)
	}
}
