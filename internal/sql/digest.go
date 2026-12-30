package sql

import (
	"slices"
	"strings"

	"github.com/pingcap/tidb/pkg/parser"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
)

// maxDigestText is where the text of a digest ends, as does what tells
// statements apart.
const maxDigestText = 4096

// capitals are the words that digests have in capital letters: those that cannot
// be names, and a few that rarely are.
var capitals = func() map[string]bool {
	m := map[string]bool{}
	for _, k := range parser.Keywords {
		if k.Reserved {
			m[k.Word] = true
		}
	}
	for _, w := range strings.Fields("ANY AVG BEGIN CALL CAST COALESCE COMMIT CONCAT COUNT DEALLOCATE DUPLICATE END EXECUTE IFNULL MAX MIN NAMES NOW " +
		"OFFSET ONLY PREPARE RETURNING ROLLBACK SAVEPOINT SESSION SHARE SOME START SUBSTRING SUM TABLES TRANSACTION TRUNCATE VIEW") {
		m[w] = true
	}
	return m
}()

// capitalCalls are those of them that are functions, so that no space follows.
var capitalCalls = func() map[string]bool {
	m := map[string]bool{}
	for _, w := range strings.Fields("AVG CAST COALESCE CONCAT CONVERT COUNT CURRENT_DATE CURRENT_TIMESTAMP DATABASE DENSE_RANK FIRST_VALUE IF IFNULL LAG LAST_VALUE LEAD LEFT " +
		"MAX MIN MOD NOW NTH_VALUE NTILE PERCENT_RANK RANK REPEAT REPLACE RIGHT ROW_NUMBER SUBSTRING SUM USER UTC_TIMESTAMP") {
		m[w] = true
	}
	return m
}()

// digestPart is a piece of a digest's text, which begins at at. Its kind is the
// character itself, or
//
//	w a name, k a word in capital letters, f the same of a function, i IN
//	? a literal, V several of them: ...
//	1 a literal in parentheses, 2 several in parentheses, 3 and 4 several of these
type digestPart struct {
	kind byte
	at   int
}

// digester makes texts of digests. Its memory serves again.
type digester struct {
	text   []byte
	pieces []digestPart
}

func (d *digester) top(n int) byte {
	if n >= len(d.pieces) {
		return 0
	}
	return d.pieces[len(d.pieces)-1-n].kind
}

// drop removes the last n pieces.
func (d *digester) drop(n int) {
	at := len(d.pieces) - n
	d.text, d.pieces = d.text[:d.pieces[at].at], d.pieces[:at]
}

func (d *digester) add(kind byte, word string) {
	d.pieces = append(d.pieces, digestPart{kind, len(d.text)})
	switch before := d.top(1); {
	case before == 0 || before == '(' || before == '.' || before == '@' || kind == ',' || kind == ')' || kind == '.' || kind == ';':
	case kind == '(' && (before == 'w' || before == 'f'):
	default:
		d.text = append(d.text, ' ')
	}
	d.text = append(d.text, word...)
}

func (d *digester) literal() {
	if t := d.top(0); t == '-' || t == '+' { // a sign, unless there is something before it
		switch d.top(1) {
		case 0, '(', ',', '=', '<', '>', '+', '-', '*', '/', '%', 'k', 'i':
			d.drop(1)
		}
	}
	if d.top(0) == ',' {
		alone := false // not part of an expression
		switch d.top(2) {
		case 0, '(', ',', 'k':
			alone = d.top(1) == '?'
		}
		if alone || d.top(1) == 'V' {
			d.drop(2)
			d.add('V', "...")
			return
		}
	}
	d.add('?', "?")
}

// closing adds a parenthesis. A row of literals like the one before it is only
// told once.
func (d *digester) closing() {
	kind, word := byte('1'), "(?)"
	if t := d.top(0); d.top(1) != '(' || t != '?' && t != 'V' {
		d.add(')', ")")
		return
	} else if t == 'V' || d.top(2) == 'i' {
		kind, word = '2', "(...)"
	}
	d.drop(2)
	if b := d.top(1); d.top(0) == ',' && (b == kind || b == kind+2) {
		d.drop(2)
		kind += 2
		word += ", ..."
	}
	d.add(kind, word)
}

// normalize returns the text of a statement with ? for each literal, ... for
// several in a row, and without comments and needless space, so that statements that
// differ only in values have the same. It is valid until the next call.
func (d *digester) normalize(s string, mode pmysql.SQLMode) []byte {
	d.text, d.pieces = d.text[:0], d.pieces[:0]
	var upper [32]byte
	for i := 0; i < len(s) && len(d.text) < maxDigestText; {
		c := s[i]
		after := byte(0)
		if i+1 < len(s) {
			after = s[i+1]
		}
		digit := func(c byte) bool { return c >= '0' && c <= '9' }
		member := d.top(0) == '.' || d.top(0) == '@' // of a table, or a variable
		switch {
		case c == ' ' || c >= '\t' && c <= '\r':
			i++
		case c == '#' || c == '-' && after == '-' && (i+2 == len(s) || s[i+2] <= ' '):
			if n := strings.IndexByte(s[i:], '\n'); n >= 0 {
				i += n
			} else {
				i = len(s)
			}
		case c == '/' && after == '*' && i+2 < len(s) && s[i+2] == '!':
			for i += 3; i < len(s) && digit(s[i]); i++ {
			}
		case c == '/' && after == '*':
			if n := strings.Index(s[i+2:], "*/"); n >= 0 {
				i += n + 4
			} else {
				i = len(s)
			}
		case c == '*' && after == '/':
			i += 2
		case c == '\'' || c == '"' || c == '`':
			l := lexer{text: s, at: i, mode: mode}
			l.quoted(c)
			name := s[i:l.at]
			i = l.at
			if c == '\'' || c == '"' && !mode.HasANSIQuotesMode() {
				d.literal()
				continue
			}
			if in := name[1:max(len(name)-1, 1)]; in != "" && !digit(in[0]) && !strings.ContainsFunc(in, func(r rune) bool { return r < 0x80 && !isWord(byte(r)) }) {
				name = in
			}
			d.add('w', name)
		case digit(c) && !member || c == '.' && digit(after) && d.top(0) != 'w':
			for from := i; i < len(s) && (isWord(s[i]) || s[i] == '.' || (s[i] == '-' || s[i] == '+') && s[i-1]|0x20 == 'e' && s[from:min(from+2, len(s))] != "0x"); {
				i++
			}
			d.literal()
		case c == '?':
			i++
			d.literal()
		case isWord(c):
			from := i
			for i < len(s) && isWord(s[i]) {
				i++
			}
			word := s[from:i]
			if i < len(s) && s[i] == '\'' && (len(word) == 1 && strings.Contains("xXbBnN", word) || word[0] == '_') {
				continue // it belongs to the literal that follows
			}
			if member || len(word) > len(upper) {
				d.add('w', word)
				continue
			}
			u := upper[:len(word)]
			for j := range u {
				if u[j] = word[j]; u[j] >= 'a' && u[j] <= 'z' {
					u[j] -= 'a' - 'A'
				}
			}
			switch t := d.top(0); {
			case string(u) == "TRUE", string(u) == "FALSE", string(u) == "NULL" && (t == ',' || t == '(' || t == '='):
				d.literal()
			case string(u) == "IN":
				d.add('i', "IN")
			case !capitals[string(u)]:
				d.add('w', word)
			case capitalCalls[string(u)]:
				d.add('f', string(u))
			default:
				d.add('k', string(u))
			}
		case c == ')':
			i++
			d.closing()
		case strings.IndexByte("<>=!|&:", c) >= 0:
			from := i
			for i < len(s) && strings.IndexByte("<>=!|&:", s[i]) >= 0 {
				i++
			}
			d.add(s[i-1], s[from:i])
		case c == ';' && strings.Trim(s[i:], "; \t\r\n") == "":
			i = len(s)
		default:
			i++
			d.add(c, s[i-1:i])
		}
	}
	return slices.Clip(d.text[:min(len(d.text), maxDigestText)])
}
