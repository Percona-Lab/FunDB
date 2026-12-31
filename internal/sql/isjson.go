package sql

import (
	"strings"

	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// isJSONMark begins the text that the parser sees an expression compared with, where
// MariaDB has IS [NOT] JSON [VALUE | SCALAR | ARRAY | OBJECT] [WITH UNIQUE [KEYS]].
const isJSONMark = "\x08"

// isJSONCuts makes that predicate a comparison, which binds as strongly.
func (t tokens) isJSONCuts() (cuts []cut) {
	for i := range t.list {
		if !t.at(i, "IS") {
			continue
		}
		op, end := "= ", i+1
		if t.at(end, "NOT") {
			op = "<> "
			end++
		}
		if !t.at(end, "JSON") {
			continue
		}
		kind := ""
		if end++; end < len(t.list) && t.list[end].isOne("VALUE", "SCALAR", "ARRAY", "OBJECT") {
			if kind = " " + strings.ToUpper(t.list[end].text); kind == " VALUE" {
				kind = ""
			}
			end++
		}
		if t.at(end, "WITH", "UNIQUE") || t.at(end, "WITHOUT", "UNIQUE") {
			if t.at(end, "WITH") {
				kind += " WITH UNIQUE KEYS"
			}
			if end += 2; t.at(end, "KEYS") {
				end++
			}
		}
		cuts = append(cuts, cut{t.start(i), t.after(end - 1), op + "('" + isJSONMark + kind + "')"}) // an alias in quotes may follow
	}
	return cuts
}

// showIsJSON writes the predicate as it was, for the text at i.
func showIsJSON(toks []token, i int) cut {
	op, end := i-1, i
	if op > 0 && toks[op].kind == 'w' { // _utf8mb4
		op--
	}
	if op > 0 && toks[op].text == "(" {
		op--
		end++
	}
	word := "IS JSON"
	if op >= 0 && !strings.HasPrefix(toks[op].text, "=") {
		word = "IS NOT JSON"
	}
	for op > 0 && toks[op].kind == 'c' && toks[op-1].kind == 'c' && toks[op-1].at+1 == toks[op].at && strings.Contains("<!", toks[op-1].text) {
		op--
		word = "IS NOT JSON"
	}
	_, kind, _ := strings.Cut(strings.Trim(toks[i].text, "'"), isJSONMark)
	end = min(end, len(toks)-1)
	return cut{toks[max(op, 0)].at, toks[end].at + len(toks[end].text), word + kind}
}

func isJSONKind(x ast.ExprNode) (string, bool) {
	if p, inParentheses := x.(*ast.ParenthesesExpr); inParentheses {
		x = p.Expr
	}
	v, isValue := x.(ast.ValueExpr)
	if !isValue {
		return "", false
	}
	text, isText := v.GetValue().(string)
	if !isText {
		return "", false
	}
	return strings.CutPrefix(text, isJSONMark)
}

func (s *scope) isJSON(x *ast.BinaryOperationExpr, kind string) (*expr, error) {
	args, err := s.compileAll([]ast.ExprNode{x.L})
	if err != nil {
		return nil, err
	}
	kind, unique := strings.CutSuffix(kind, " WITH UNIQUE KEYS")
	return predicate(args, false, func(a []store.Value) (store.Value, error) {
		text := a[0].String()
		is := faultOf(text) == nil
		if is && (kind != "" || unique) {
			n, _ := parseNode(text)
			switch kind {
			case " SCALAR":
				is = n.scalar()
			case " ARRAY":
				is = n.kind == '['
			case " OBJECT":
				is = n.kind == '{'
			}
			is = is && (!unique || n.unique())
		}
		return boolean(is == (x.Op == opcode.EQ)), nil
	}), nil
}
