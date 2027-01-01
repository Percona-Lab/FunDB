package release

import (
	"regexp"
	"slices"
	"strings"
	"testing"

	"github.com/Percona-Lab/FunDB/docs"
)

// The packages' versions are compared number by number, and Go, Cargo and others
// do not take leading zeros.
func TestVersion(t *testing.T) {
	if !regexp.MustCompile(`^[2-9][0-9]\.([1-9]|1[0-2])\.[1-9][0-9]*$`).MatchString(Version) {
		t.Errorf("%s is not YEAR.MONTH.NUMBER", Version)
	}
}

// People and agents find the same parts in the notes of each release.
func TestNotes(t *testing.T) {
	b, err := docs.Pages.ReadFile("releases.md")
	if err != nil {
		t.Fatal(err)
	}
	parts := []string{"Before you upgrade", "New", "Changed", "Fixed", "Security", "Known problems", "Made with"}
	title := regexp.MustCompile(`^(Next release|[0-9]+\.[0-9]+\.[0-9]+ \((not released yet|20[0-9]{2}-[0-9]{2}-[0-9]{2})\))$`)
	found := false
	for i, r := range strings.Split(string(b), "\n## ")[1:] {
		name, text, _ := strings.Cut(r, "\n")
		if !title.MatchString(name) {
			t.Errorf("title %q is not VERSION (DATE)", name)
		}
		if i > 0 && (name == "Next release" || strings.Contains(name, "not released")) {
			t.Errorf("%s is not the newest", name)
		}
		found = found || strings.HasPrefix(name, Version+" ")
		last := -1
		for n, p := range strings.Split("\n"+text, "\n### ")[1:] {
			p, _, _ = strings.Cut(p, "\n")
			at := slices.Index(parts, p)
			if at <= last {
				t.Errorf("%s: %q is unknown or in the wrong place", name, p)
			}
			if n == 0 && at != 0 {
				t.Errorf("%s does not begin with %q", name, parts[0])
			}
			last = at
		}
		if last < 0 {
			t.Errorf("%s has no parts", name)
		}
	}
	if !found {
		t.Errorf("no notes for %s", Version)
	}
}
