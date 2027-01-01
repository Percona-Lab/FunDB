package sql

import (
	"encoding/hex"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// An index can hold columns that do not count for its order, as in PostgreSQL:
//
//	KEY name (columns) INCLUDE (columns)
//	KEY name (columns) INCLUDE NONE
//
// A query that needs no others does not read rows. The texts of the key are held without being
// named, see store/holds.go, unless there is NONE or fundb_index_texts is OFF. The same goes for
// CREATE INDEX. SHOW CREATE TABLE has it in a comment /*F! ... */.

// indexTexts is the setting that lets new indexes hold the texts of their keys.
const indexTexts = "fundb_index_texts"

// includeMark begins the text that stands for INCLUDE in an option that the parser knows.
const includeMark = "\x07"

// includeCuts puts that option in the place of INCLUDE.
func (t tokens) includeCuts() (cuts []cut) {
	for i := 1; i+1 < len(t.list); i++ {
		if !t.at(i-1, ")", "INCLUDE") {
			continue
		}
		end, names := i+1, []string(nil)
		switch {
		case t.at(end, "NONE"):
		case t.at(end, "("):
			end = min(t.closing(i+1), len(t.list))
			for at := i + 2; at < end; at += 2 {
				if t.list[at].kind != 'w' && t.list[at].kind != 'q' || !t.at(at+1, ",") && !t.at(at+1, ")") {
					names = nil
					break
				}
				names = append(names, hex.EncodeToString([]byte(t.list[at].name())))
			}
			if names == nil || end == len(t.list) {
				continue // the parser says what is wrong
			}
		default:
			continue
		}
		from, to := t.withComment(t.list[i].at, t.after(end))
		cuts = append(cuts, cut{from, to, " SECONDARY_ENGINE_ATTRIBUTE '" + includeMark + strings.Join(names, " ") + "' "})
	}
	return cuts
}

// include takes what includeCuts has left in an option.
func (k *keyDef) include(option string) {
	if text, found := strings.CutPrefix(option, includeMark); found {
		for _, n := range strings.Fields(text) {
			name, _ := hex.DecodeString(n)
			k.includes = append(k.includes, string(name))
		}
		k.bare = k.includes == nil
	}
}

// maxIncluded limits the size of the columns that an index includes, in bytes.
const maxIncluded = 65535

// included finds the columns that INCLUDE names.
func (d *design) included(k keyDef) (cols []*store.Column, err error) {
	if (k.includes != nil || k.bare) && k.fullText {
		return nil, mysql.NewError(mysql.ER_WRONG_USAGE, "Incorrect usage of INCLUDE and FULLTEXT, SPATIAL or VECTOR index")
	}
	for _, name := range k.includes {
		c := d.find(name)
		switch {
		case c == nil || c.Implicit:
			return nil, mysql.NewDefaultError(mysql.ER_KEY_COLUMN_DOES_NOT_EXITS, name)
		case slices.Contains(cols, c):
			return nil, mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, name)
		}
		cols = append(cols, c)
	}
	return cols, nil
}

// checkIncluded tells whether an index can include these columns.
func checkIncluded(cols []*store.Column) error {
	size := 0
	for _, c := range cols {
		switch {
		case c.Generated != "":
			return unsupported("INCLUDE for the generated column '" + c.Name + "'")
		case c.Type == store.Text, c.Type == store.JSONType, c.Type == store.GeometryType, c.Type == store.VectorType:
			return mysql.NewError(mysql.ER_WRONG_USAGE, "Incorrect usage of INCLUDE and column '"+c.Name+"', whose values can be long")
		}
		if size += 16; c.Type.IsText() {
			size += c.Length * charSize(c)
		}
	}
	if size > maxIncluded {
		return mysql.NewDefaultError(mysql.ER_TOO_LONG_KEY, maxIncluded)
	}
	return nil
}

// includeText is what SHOW CREATE TABLE has for an index.
func includeText(t *store.Table, ix *store.Index) string {
	var names []string
	for _, c := range ix.Include {
		names = append(names, quoteName(t.Columns[c].Name))
	}
	switch {
	case names != nil:
		return " " + ownComment + " INCLUDE (" + strings.Join(names, ",") + ") */"
	case t.LacksTexts(ix):
		return " " + ownComment + " INCLUDE NONE */"
	}
	return ""
}
