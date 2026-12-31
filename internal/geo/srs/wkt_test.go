package srs

import (
	"strconv"
	"strings"
	"testing"
)

// TestDefinitions compares Parse with the answers of MySQL to CREATE SPATIAL REFERENCE SYSTEM 1000500:
// a definition and the number, the state and the text of the error.
func TestDefinitions(t *testing.T) {
	n := 0
	for line := range lines(t, "testdata/definitions.txt.gz") {
		f := strings.Split(line, "\t")
		got := []string{""}
		if _, err := Parse(1000500, f[0]); err != nil {
			e := err.(*Error)
			got = []string{strconv.Itoa(e.Number), e.State, e.Text}
		}
		if a, b := strings.Join(got, " "), strings.Join(f[1:], " "); a != b {
			t.Errorf("%s\n got %s\nwant %s", f[0], a, b)
		}
		n++
	}
	t.Logf("%d definitions", n)
}
