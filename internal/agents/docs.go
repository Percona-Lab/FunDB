package agents

import (
	"cmp"
	"context"
	"fmt"
	"math"
	"slices"
	"strings"
	"sync"

	"github.com/Percona-Lab/FunDB/docs"
)

type docsIn struct {
	Search  string `json:"search,omitempty" jsonschema:"words to look for"`
	Page    string `json:"page,omitempty" jsonschema:"read a page: operations, compatibility, replication, mariadb, agents, architecture or development. Without a section, its table of contents"`
	Section string `json:"section,omitempty" jsonschema:"the title of a section of the page"`
}

type section struct {
	Page  string `json:"page"`
	Title string `json:"section"`
	level int
	text  string
}

var sections = sync.OnceValue(func() (list []section) {
	files, _ := docs.Pages.ReadDir(".")
	for _, f := range files {
		b, _ := docs.Pages.ReadFile(f.Name())
		page := strings.TrimSuffix(f.Name(), ".md")
		if page == "README" {
			continue
		}
		cur, code := section{Page: page, Title: page}, false
		for line := range strings.Lines(string(b)) {
			if strings.HasPrefix(line, "```") {
				code = !code
			}
			if title := strings.TrimLeft(line, "#"); !code && len(title) < len(line) && strings.HasPrefix(title, " ") {
				if strings.TrimSpace(cur.text) != "" {
					list = append(list, cur)
				}
				cur = section{Page: page, Title: strings.TrimSpace(title), level: len(line) - len(title)}
				continue
			}
			cur.text += line
		}
		list = append(list, cur)
	}
	return list
})

const mostDocs = 20_000

func documentation(_ context.Context, in docsIn) (any, error) {
	switch {
	case in.Page != "":
		page := strings.TrimSuffix(strings.TrimPrefix(in.Page, "docs/"), ".md")
		var titles []string
		var b strings.Builder
		level := 0
		for _, s := range sections() {
			if s.Page != page {
				continue
			}
			titles = append(titles, strings.Repeat("  ", max(s.level-1, 0))+s.Title)
			if level > 0 && s.level <= level {
				break
			}
			if level > 0 || in.Section != "" && strings.EqualFold(s.Title, in.Section) {
				level = max(level, 0)
				if level == 0 {
					level = s.level
				}
				fmt.Fprintf(&b, "%s %s\n%s", strings.Repeat("#", max(s.level, 1)), s.Title, s.text)
			}
		}
		if titles == nil {
			return nil, fmt.Errorf("there is no page %q; there are operations, compatibility, replication, mariadb, releases, agents, architecture and development", in.Page)
		}
		if in.Section == "" {
			return map[string]any{"page": page, "sections": strings.Join(titles, "\n")}, nil
		}
		if b.Len() == 0 {
			return nil, fmt.Errorf("page %s has no section %q; call it without a section for the titles", page, in.Section)
		}
		return short(b.String(), mostDocs), nil
	case in.Search != "":
		type hit struct {
			section
			score float64
		}
		all := sections()
		hits := make([]hit, len(all))
		for _, t := range strings.Fields(strings.ToLower(in.Search)) {
			var counts []int
			in := 0
			for _, s := range all {
				n := min(strings.Count(strings.ToLower(s.text), t), 5)
				if strings.Contains(strings.ToLower(s.Title), t) {
					n += 10
				}
				if n > 0 {
					n += 10 // all of the words count more than one of them often
					in++
				}
				counts = append(counts, n)
			}
			for i, n := range counts { // rare words tell more
				hits[i].section = all[i]
				hits[i].score += float64(n) * math.Log(float64(len(all)+1)/float64(in+1))
			}
		}
		hits = slices.DeleteFunc(hits, func(h hit) bool { return h.score == 0 })
		slices.SortStableFunc(hits, func(a, b hit) int { return cmp.Compare(b.score, a.score) })
		var b strings.Builder
		for i, h := range hits {
			if i == 5 {
				break
			}
			fmt.Fprintf(&b, "=== page %s, section %s\n%s\n", h.Page, h.Title, short(h.text, 3000))
		}
		if b.Len() == 0 {
			return "nothing found", nil
		}
		return b.String(), nil
	}
	return "Pages: operations (installing, options, tenants, locks, monitoring, backup, troubleshooting), compatibility (modes: MySQL 9.7, MySQL 8.0, MariaDB), replication (from and to MySQL), " +
		"mariadb (additions such as RETURNING and sequences), releases (what changed in each version, what to do before an upgrade), agents (this server, skills), architecture (how it works), development. Give a page, a page and a section, or words to search.", nil
}
