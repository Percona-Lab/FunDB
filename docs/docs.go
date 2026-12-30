// Package docs has the documentation for programs that show it.
package docs

import "embed"

// Pages are the files *.md.
//
//go:embed *.md
var Pages embed.FS
