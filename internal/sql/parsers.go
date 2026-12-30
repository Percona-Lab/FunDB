package sql

import (
	"slices"
	"sync"

	"github.com/pingcap/tidb/pkg/parser"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/mysql"
)

// parsers has parsers that nobody uses. One takes 17 KiB, too much for each of
// many idle sessions.
var parsers = sync.Pool{New: func() any { return parser.New() }}

// modeParser parses with an SQL mode.
type modeParser struct{ mode mysql.SQLMode }

func (m *modeParser) SetSQLMode(mode mysql.SQLMode) { m.mode = mode }

// ParseSQL parses statements. The library panics in some places; the parser is
// not used again then.
func (m *modeParser) ParseSQL(text string) ([]ast.StmtNode, []error, error) {
	p := parsers.Get().(*parser.Parser)
	p.SetSQLMode(m.mode)
	nodes, warnings, err := p.ParseSQL(text)
	nodes = slices.Clone(nodes) // the parser uses the slice again
	if len(text) < 64<<10 {     // it keeps the text, and room for its parts
		parsers.Put(p)
	}
	return nodes, warnings, err
}

// ParseOneStmt parses one statement.
func (m *modeParser) ParseOneStmt(text string) (ast.StmtNode, error) {
	nodes, _, err := m.ParseSQL(text)
	if err != nil {
		return nil, err
	}
	if len(nodes) != 1 {
		return nil, parser.ErrSyntax
	}
	return nodes[0], nil
}
