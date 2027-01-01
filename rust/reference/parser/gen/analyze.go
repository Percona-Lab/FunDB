package main

import (
	"go/ast"
	"go/token"
	"go/types"
	"log"
	"strconv"
	"strings"
)

func newModel(w *world, g *grammar) *model {
	m := &model{w: w, g: g, nullable: map[types.Object]bool{}, symNil: map[string]bool{}, symTyped: map[string]bool{}, wanted: map[*types.Func]bool{}, passed: map[string]*types.Signature{}, funcNil: map[*types.Func]bool{},
		structs: map[string]*types.Named{}, enums: map[string]*types.Named{}, ifaces: map[string]*types.Named{}, vals: map[string]types.Type{},
		variants: map[string]map[string]string{}, made: map[string]bool{"Join": true, "ValueExpr": true, "ParamMarkerExpr": true}}
	for _, f := range w.pkgs[base].files {
		ast.Inspect(f, func(n ast.Node) bool {
			if c, ok := n.(*ast.CompositeLit); ok {
				if t := w.info.Types[c].Type; t != nil {
					if e, ok := deref(t); ok {
						t = e
					}
					if n := named(t); n != nil {
						m.made[n.Obj().Name()] = true
					}
				}
			}
			return true
		})
	}
	a := &analysis{m: m, w: w}
	for a.changed = true; a.changed; {
		a.changed = false
		for k := range g.rules {
			a.rule = k
			a.walk(g.cases[k])
			r := g.rules[k]
			if !assigns(w, g.cases[k]) {
				if len(r.rhs) == 0 {
					a.set(m.symNil, r.lhs)
				} else {
					if m.symNil[r.rhs[0]] {
						a.set(m.symNil, r.lhs)
					}
					if m.symTyped[r.rhs[0]] {
						a.set(m.symTyped, r.lhs)
					}
				}
			}
		}
		for _, name := range w.pkgs[base].types.Scope().Names() {
			a.fn(w.pkgs[base].types.Scope().Lookup(name))
		}
		for _, name := range []string{"NewCrossJoin", "FullTextIndexPartsToIndexParts"} {
			a.fn(w.pkgs[base+"/ast"].types.Scope().Lookup(name))
		}
	}
	return m
}

type analysis struct {
	m       *model
	w       *world
	rule    int
	changed bool
}

func (a *analysis) fn(o types.Object) {
	f, ok := o.(*types.Func)
	if !ok || strings.HasSuffix(f.Name(), "Parse") || a.w.funcs[f] == nil {
		return
	}
	a.rule = -1
	d := a.w.funcs[f]
	a.walk(d.Body.List)
	ast.Inspect(d.Body, func(n ast.Node) bool {
		if r, ok := n.(*ast.ReturnStmt); ok && len(r.Results) > 0 && a.null(r.Results[0]) && !a.m.funcNil[f] {
			a.m.funcNil[f] = true
			a.changed = true
		}
		return true
	})
}

func (a *analysis) set(m map[string]bool, k string) {
	if !m[k] {
		m[k] = true
		a.changed = true
	}
}

func (a *analysis) mark(o types.Object) {
	if o != nil && canNil(o.Type()) && !a.m.nullable[o] {
		a.m.nullable[o] = true
		a.changed = true
	}
}

func (a *analysis) null(e ast.Expr) bool { return a.m.null(a.rule, e) }

func (a *analysis) walk(body []ast.Stmt) {
	w := a.w
	for _, s := range body {
		ast.Inspect(s, func(n ast.Node) bool {
			switch n := n.(type) {
			case *ast.ValueSpec:
				for i, id := range n.Names {
					if len(n.Values) == 0 || a.null(n.Values[i]) {
						a.mark(w.info.Defs[id])
					}
				}
			case *ast.AssignStmt:
				if len(n.Lhs) != len(n.Rhs) {
					return true
				}
				for i, l := range n.Lhs {
					if a.rule >= 0 {
						if f := yyval(l); f != "" {
							sym := a.m.g.rules[a.rule].lhs
							if tv := w.info.Types[n.Rhs[i]]; tv.IsNil() {
								a.set(a.m.symNil, sym)
							} else if src, sf, ok := a.m.slotOf(a.rule, n.Rhs[i]); ok && sf == f {
								if a.m.symNil[src] {
									a.set(a.m.symNil, sym)
								}
								if a.m.symTyped[src] {
									a.set(a.m.symTyped, sym)
								}
							} else if a.null(n.Rhs[i]) {
								if f == "item" && !isIface(tv.Type) {
									a.set(a.m.symTyped, sym)
								} else {
									a.set(a.m.symNil, sym)
								}
							}
							continue
						}
					}
					if a.null(n.Rhs[i]) {
						a.mark(a.m.target(l))
					}
				}
			case *ast.CompositeLit:
				t := w.info.Types[n].Type
				if e, ok := deref(t); ok {
					t = e
				}
				st, ok := t.Underlying().(*types.Struct)
				if !ok {
					return true
				}
				given := map[types.Object]bool{}
				for i, e := range n.Elts {
					var f types.Object
					v := e
					if kv, ok := e.(*ast.KeyValueExpr); ok {
						f = w.info.Uses[kv.Key.(*ast.Ident)]
						v = kv.Value
					} else {
						f = st.Field(i)
					}
					given[f] = true
					if a.null(v) {
						a.mark(f)
					}
				}
				for i := 0; i < st.NumFields(); i++ {
					if f := st.Field(i); !given[f] {
						a.zero(f)
					}
				}
			}
			return true
		})
	}
}

// zero marks what a zero value leaves nil.
func (a *analysis) zero(f *types.Var) {
	a.mark(f)
	if st, ok := f.Type().Underlying().(*types.Struct); ok && !handTypes[nameOf(f.Type())] && !bases[f.Name()] && nameOf(f.Type()) != "CiStr" && nameOf(f.Type()) != "FieldType" {
		for i := 0; i < st.NumFields(); i++ {
			a.zero(st.Field(i))
		}
	}
}

// yyval is the part of $$ that an expression means.
func yyval(e ast.Expr) string {
	if s, ok := e.(*ast.SelectorExpr); ok {
		if x, ok := s.X.(*ast.SelectorExpr); ok && x.Sel.Name == "yyVAL" {
			return s.Sel.Name
		}
	}
	return ""
}

func (m *model) target(e ast.Expr) types.Object {
	switch e := e.(type) {
	case *ast.Ident:
		if o := m.w.info.Defs[e]; o != nil {
			return o
		}
		return m.w.info.Uses[e]
	case *ast.SelectorExpr:
		return m.w.info.Uses[e.Sel]
	}
	return nil
}

// slotIndex is the place of yyS[yypt-k] on the right side.
func (m *model) slotIndex(rule int, e ast.Expr) (int, bool) {
	ix, ok := e.(*ast.IndexExpr)
	if !ok {
		return 0, false
	}
	if id, ok := ix.X.(*ast.Ident); !ok || id.Name != "yyS" {
		return 0, false
	}
	n := len(m.g.rules[rule].rhs)
	if b, ok := ix.Index.(*ast.BinaryExpr); ok {
		k, err := strconv.Atoi(b.Y.(*ast.BasicLit).Value)
		check(err)
		return n - 1 - k, true
	}
	return n - 1, true
}

// slotOf is the symbol and the part that yyS[yypt-k].part means.
func (m *model) slotOf(rule int, e ast.Expr) (string, string, bool) {
	s, ok := e.(*ast.SelectorExpr)
	if !ok || rule < 0 {
		return "", "", false
	}
	i, ok := m.slotIndex(rule, s.X)
	if !ok {
		return "", "", false
	}
	return m.g.rules[rule].rhs[i], s.Sel.Name, true
}

// null tells whether an expression can be nil.
func (m *model) null(rule int, e ast.Expr) bool {
	tv := m.w.info.Types[e]
	if tv.IsNil() {
		return true
	}
	if tv.Type == nil || !canNil(tv.Type) {
		return false
	}
	if sym, _, ok := m.slotOf(rule, e); ok {
		return m.symNil[sym]
	}
	switch e := e.(type) {
	case *ast.ParenExpr:
		return m.null(rule, e.X)
	case *ast.Ident:
		o := m.w.info.Uses[e]
		if o == nil {
			o = m.w.info.Defs[e]
		}
		return m.nullable[o]
	case *ast.SelectorExpr:
		return m.nullable[m.w.info.Uses[e.Sel]]
	case *ast.TypeAssertExpr:
		if sym, _, ok := m.slotOf(rule, e.X); ok && !isIface(tv.Type) {
			return m.symTyped[sym]
		}
		return false
	case *ast.CallExpr:
		if m.w.info.Types[e.Fun].IsType() {
			return m.null(rule, e.Args[0])
		}
		var id *ast.Ident
		switch f := e.Fun.(type) {
		case *ast.Ident:
			id = f
		case *ast.SelectorExpr:
			id = f.Sel
		}
		if f, ok := m.w.info.Uses[id].(*types.Func); ok {
			return m.funcNil[f]
		}
		return false
	case *ast.UnaryExpr:
		return e.Op != token.AND
	case *ast.CompositeLit, *ast.IndexExpr:
		return false
	case *ast.StarExpr:
		return false
	}
	log.Printf("null: %T at %s", e, m.w.at(e))
	return true
}

// assigns tells whether statements give $$ a value on each way.
func assigns(w *world, body []ast.Stmt) bool {
	for _, s := range body {
		switch s := s.(type) {
		case *ast.BlockStmt:
			if assigns(w, s.List) {
				return true
			}
		case *ast.AssignStmt:
			for _, l := range s.Lhs {
				if yyval(l) != "" {
					return true
				}
			}
		case *ast.ReturnStmt:
			return true
		case *ast.IfStmt:
			if s.Else == nil {
				continue
			}
			if assigns(w, s.Body.List) && assigns(w, []ast.Stmt{s.Else}) {
				return true
			}
		case *ast.SwitchStmt, *ast.TypeSwitchStmt:
			var b *ast.BlockStmt
			if x, ok := s.(*ast.SwitchStmt); ok {
				b = x.Body
			} else {
				b = s.(*ast.TypeSwitchStmt).Body
			}
			all, def := true, false
			for _, c := range b.List {
				c := c.(*ast.CaseClause)
				def = def || c.List == nil
				all = all && assigns(w, c.Body)
			}
			if all && def {
				return true
			}
		}
	}
	return false
}
