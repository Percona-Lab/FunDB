// Package release knows the version of FunDB's programs.
package release

import (
	"fmt"
	"regexp"
	"runtime/debug"
)

// Version is the year, the month, and the number of the release within that
// month: 27.1.5 is the fifth of January 2027. It is that of the last release, or
// of the one being made; see "Releases" in docs/development.md.
const Version = "27.1.1"

// Describe returns a line for -version, with the commit if the program was
// built from a clone of the repository.
func Describe(program string) string {
	var commit, changed string
	if b, ok := debug.ReadBuildInfo(); ok {
		for _, s := range b.Settings {
			if s.Key == "vcs.revision" {
				commit = s.Value
			} else if s.Key == "vcs.modified" && s.Value == "true" {
				changed = ", changed"
			}
		}
	}
	if !regexp.MustCompile(`^[0-9a-f]{12,}$`).MatchString(commit) {
		return program + " " + Version
	}
	return fmt.Sprintf("%s %s (commit %s%s)", program, Version, commit[:12], changed)
}
