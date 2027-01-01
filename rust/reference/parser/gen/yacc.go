package main

import (
	"go/ast"
	"go/constant"
	"go/types"
	"log"
	"os"
	"strings"
)

// grammar is a goyacc grammar with its tables.
type grammar struct {
	prefix string
	rules  []rule
	// fields has the part of the semantic value that a symbol uses.
	fields map[string]string
	// names are the names of symbols by their number in the tables.
	names  []string
	xlat   map[int]int
	table  [][]int
	tabOfs int
	errSym int
	eof    int
	cases  map[int][]ast.Stmt
}

type rule struct {
	lhs    string
	rhs    []string
	action bool
}

// readRules reads the rules of a .y file.
func readRules(name string) ([]rule, map[string]string) {
	b, err := os.ReadFile(name)
	check(err)
	s := string(b)
	fields := map[string]string{}
	i := strings.Index(s, "\n%}")
	j := strings.Index(s, "\n%%\n")
	head, body := s[i+3:j], s[j+4:]
	// The union has braces.
	u := strings.Index(head, "%union")
	head = head[u+strings.Index(head[u:], "}")+1:]
	field := ""
	alias := map[string]string{}
	toks := lexY(head)
	for k := 0; k < len(toks); k++ {
		t := toks[k]
		switch {
		case t == "%token" || t == "%type" || t == "%left" || t == "%right" || t == "%nonassoc" || t == "%precedence" || t == "%start":
			field = ""
			if t == "%start" || strings.HasPrefix(t, "%prec") {
				field = "-"
			}
			if t != "%token" && t != "%type" {
				field = "-"
			}
		case t[0] == '<':
			field = t[1 : len(t)-1]
		case t[0] == '"':
			alias[t] = toks[k-1]
		default:
			if field != "-" && field != "" {
				fields[t] = field
			}
		}
	}
	rules := []rule{{lhs: "$accept", rhs: []string{"Start"}}}
	toks = lexY(body)
	lhs := ""
	cur := rule{}
	flush := func() {
		if lhs != "" {
			cur.lhs = lhs
			rules = append(rules, cur)
			cur = rule{}
		}
	}
	for k := 0; k < len(toks); k++ {
		t := toks[k]
		switch {
		case t == "%%":
			k = len(toks)
		case k+1 < len(toks) && toks[k+1] == ":":
			flush()
			lhs = t
			k++
		case t == "|":
			flush()
		case t == ";":
		case t == "%prec":
			k++
		case t[0] == '{':
			if cur.action {
				log.Fatal("two actions in ", lhs)
			}
			cur.action = true
		default:
			if cur.action {
				log.Fatal("symbol after action in ", lhs, t)
			}
			if a := alias[t]; a != "" {
				t = a
			}
			cur.rhs = append(cur.rhs, t)
		}
	}
	flush()
	return rules, fields
}

// lexY splits yacc text in parts. An action is one part.
func lexY(s string) (out []string) {
	for i := 0; i < len(s); {
		c := s[i]
		switch {
		case c == ' ' || c == '\t' || c == '\n' || c == '\r':
			i++
		case strings.HasPrefix(s[i:], "/*"):
			i += strings.Index(s[i:], "*/") + 2
		case strings.HasPrefix(s[i:], "//"):
			i += strings.Index(s[i:], "\n")
		case c == '"':
			j := i + 1
			for s[j] != '"' {
				if s[j] == '\\' {
					j++
				}
				j++
			}
			out = append(out, s[i:j+1])
			i = j + 1
		case c == '\'':
			j := i + 1
			for s[j] != '\'' {
				if s[j] == '\\' {
					j++
				}
				j++
			}
			out = append(out, s[i:j+1])
			i = j + 1
		case c == '<':
			j := i + strings.Index(s[i:], ">")
			out = append(out, s[i:j+1])
			i = j + 1
		case c == '{':
			depth, j := 0, i
			for ; ; j++ {
				switch s[j] {
				case '{':
					depth++
				case '}':
					depth--
				case '"', '`', '\'':
					q := s[j]
					for j++; s[j] != q; j++ {
						if s[j] == '\\' && q != '`' {
							j++
						}
					}
				case '/':
					if s[j+1] == '/' {
						j += strings.Index(s[j:], "\n")
					} else if s[j+1] == '*' {
						j += strings.Index(s[j:], "*/") + 1
					}
				}
				if depth == 0 {
					break
				}
			}
			out = append(out, s[i:j+1])
			i = j + 1
		case c == '%' || c == '_' || c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c == '$':
			j := i + 1
			if s[j] == '%' {
				j++
			}
			for j < len(s) && (s[j] == '_' || s[j] >= 'a' && s[j] <= 'z' || s[j] >= 'A' && s[j] <= 'Z' || s[j] >= '0' && s[j] <= '9') {
				j++
			}
			out = append(out, s[i:j])
			i = j
		default:
			out = append(out, string(c))
			i++
		}
	}
	return out
}

func (w *world) intOf(e ast.Expr) int {
	if u, ok := e.(*ast.UnaryExpr); ok {
		return -w.intOf(u.X)
	}
	tv := w.info.Types[e]
	n, ok := constant.Int64Val(constant.ToInt(tv.Value))
	if !ok {
		log.Fatal("not a number at ", w.at(e))
	}
	return int(n)
}

// readGrammar reads the rules from the .y file, and tables and actions from the Go file.
func (w *world) readGrammar(yfile, prefix string) *grammar {
	g := &grammar{prefix: prefix, xlat: map[int]int{}, cases: map[int][]ast.Stmt{}}
	g.rules, g.fields = readRules(w.dir + "/" + yfile)
	scope := w.pkgs[base].types.Scope()
	con := func(name string) int {
		n, _ := constant.Int64Val(scope.Lookup(prefix + name).(*types.Const).Val())
		return int(n)
	}
	g.tabOfs, g.eof = con("TabOfs"), con("EOFCode")
	lits := map[string]*ast.CompositeLit{}
	for _, f := range w.pkgs[base].files {
		for _, d := range f.Decls {
			switch d := d.(type) {
			case *ast.GenDecl:
				for _, s := range d.Specs {
					if v, ok := s.(*ast.ValueSpec); ok && len(v.Values) == 1 {
						if c, ok := v.Values[0].(*ast.CompositeLit); ok {
							lits[v.Names[0].Name] = c
						}
					}
				}
			case *ast.FuncDecl:
				if d.Name.Name == prefix+"Parse" {
					ast.Inspect(d, func(n ast.Node) bool {
						switch n := n.(type) {
						case *ast.ValueSpec:
							if n.Names[0].Name == "yyError" || n.Names[0].Name == prefix+"Error" {
								g.errSym = w.intOf(n.Values[0])
							}
						case *ast.SwitchStmt:
							if id, ok := n.Tag.(*ast.Ident); ok && id.Name == "r" {
								for _, c := range n.Body.List {
									c := c.(*ast.CaseClause)
									g.cases[w.intOf(c.List[0])] = c.Body
								}
								return false
							}
						}
						return true
					})
				}
			}
		}
	}
	for _, e := range lits[prefix+"XLAT"].Elts {
		kv := e.(*ast.KeyValueExpr)
		g.xlat[w.intOf(kv.Key)] = w.intOf(kv.Value)
	}
	for _, e := range lits[prefix+"SymNames"].Elts {
		g.names = append(g.names, constant.StringVal(w.info.Types[e].Value))
	}
	for _, e := range lits[prefix+"ParseTab"].Elts {
		var row []int
		k := 0
		for _, c := range e.(*ast.CompositeLit).Elts {
			if kv, ok := c.(*ast.KeyValueExpr); ok {
				k = w.intOf(kv.Key)
				c = kv.Value
			}
			for len(row) <= k {
				row = append(row, 0)
			}
			row[k] = w.intOf(c)
			k++
		}
		g.table = append(g.table, row)
	}
	reds := lits[prefix+"Reductions"].Elts
	if len(reds) != len(g.rules) {
		log.Printf("%s: %d reductions, %d rules", yfile, len(reds), len(g.rules))
	}
	for k, e := range reds {
		c := e.(*ast.CompositeLit)
		x, n := w.intOf(c.Elts[0]), w.intOf(c.Elts[1])
		r := g.rules[k]
		if g.names[x] != r.lhs && k > 0 || n != len(r.rhs) {
			log.Fatalf("rule %d: %s %d, in the file %s %v", k, g.names[x], n, r.lhs, r.rhs)
		}
	}
	return g
}
