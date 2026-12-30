package agents

import (
	"errors"
	"regexp"
	"slices"
	"strings"
)

// words returns the words of a statement in capital letters, without comments,
// strings and quoted names. A string counts as ' and other signs as themselves.
func words(text string) (list []string) {
	for i := 0; i < len(text); {
		c := text[i]
		rest := text[i:]
		switch {
		case c <= ' ':
			i++
		case c == '#', strings.HasPrefix(rest, "--"):
			n := strings.IndexByte(rest, '\n')
			if n < 0 {
				return list
			}
			i += n
		case strings.HasPrefix(rest, "/*!"), strings.HasPrefix(rest, "/*M!"):
			list = append(list, "/*!") // it runs, but is not worth understanding
			i += 3
		case strings.HasPrefix(rest, "/*"):
			n := strings.Index(rest[2:], "*/")
			if n < 0 {
				return list
			}
			i += n + 4
		case c == '\'' || c == '"' || c == '`':
			for i++; i < len(text) && text[i] != c; i++ {
				if text[i] == '\\' && c != '`' {
					i++
				}
			}
			i++
			list = append(list, string(c))
		default:
			from := i
			for i < len(text) && (text[i] == '_' || text[i] == '$' || text[i] >= 0x80 || text[i] >= '0' && text[i] <= '9' || text[i]|0x20 >= 'a' && text[i]|0x20 <= 'z') {
				i++
			}
			if i == from {
				i++
			}
			list = append(list, strings.ToUpper(text[from:i]))
		}
	}
	return list
}

// verb returns the first word of a statement, without parentheses.
func verb(w []string) string {
	for _, x := range w {
		if x != "(" {
			return x
		}
	}
	return ""
}

// readsOnly fails for statements that are not for reading. It is there to give
// good advice: that nothing is changed is up to FunDB.
func readsOnly(text string) error {
	w := words(text)
	switch v := verb(w); v {
	case "SELECT", "WITH", "SHOW", "EXPLAIN", "DESCRIBE", "DESC", "TABLE", "VALUES":
	case "":
		return errors.New("there is no statement")
	default:
		return errors.New(v + " is not for reading. The tool query runs SELECT, WITH, SHOW, EXPLAIN, DESCRIBE, TABLE and VALUES; changes need the tool execute, if there is one")
	}
	// This one is more than advice: FunDB lets transactions that only read export too. Texts
	// with these words are refused as well, as that is better than to miss a comment that is run.
	if toFile.MatchString(text) {
		return errors.New("SELECT ... INTO OUTFILE and INTO DUMPFILE write files, which the tool query does not")
	}
	return nil
}

var toFile = regexp.MustCompile(`(?i)\b(OUT|DUMP)FILE\b`)

var ddl = strings.Fields("CREATE ALTER DROP TRUNCATE RENAME GRANT REVOKE ANALYZE OPTIMIZE LOCK UNLOCK FLUSH")

// changesAll reports whether a statement changes all rows of a table.
func changesAll(w []string) bool {
	v := verb(w)
	return (v == "UPDATE" || v == "DELETE") && !slices.Contains(w, "WHERE") && !slices.Contains(w, "LIMIT")
}
