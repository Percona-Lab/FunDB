package main

import (
	"fmt"
	"go/ast"
	"go/types"
	"log"
	"strings"
)

// emitNodes makes the walk over the tree from the AcceptInPlace methods.
func (m *model) emitNodes() string {
	var refs, muts, each, kids, kidsMut strings.Builder
	isNode := map[string]bool{}
	node := func(name string) {
		isNode[name] = true
		fmt.Fprintf(&refs, "    %s(&'a %s),\n", name, name)
		fmt.Fprintf(&muts, "    %s(&'a mut %s),\n", name, name)
		fmt.Fprintf(&each, "impl Each for %s {\n    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {\n        f(NodeRef::%s(self));\n    }\n    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {\n        f(NodeMut::%s(self));\n    }\n}\n\n", name, name, name)
	}
	for _, name := range sorted(m.structs) {
		n := m.structs[name]
		rn := rustTypeName(n.Obj())
		var body []ast.Stmt
		var self types.Object
		helper := false
		for f, d := range m.w.funcs {
			sig := f.Type().(*types.Signature)
			if sig.Recv() == nil || named(indirect(sig.Recv().Type())) != n {
				continue
			}
			if f.Name() == "AcceptInPlace" || f.Name() == "acceptInPlace" {
				helper = f.Name() == "acceptInPlace"
				body = d.Body.List
				if r := d.Recv.List[0].Names; len(r) > 0 {
					self = m.w.info.Defs[r[0]]
				}
			}
		}
		if body == nil {
			continue
		}
		var a, c strings.Builder
		m.children(&a, body, self, false)
		m.children(&c, body, self, true)
		if helper {
			fmt.Fprintf(&each, "impl Each for %s {\n    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {\n        let x = self;\n%s    }\n    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {\n        let x = self;\n%s    }\n}\n\n", rn, a.String(), c.String())
			continue
		}
		node(rn)
		if a.Len() == 0 {
			continue
		}
		fmt.Fprintf(&kids, "            Self::%s(x) => {\n%s            }\n", rn, a.String())
		fmt.Fprintf(&kidsMut, "            Self::%s(x) => {\n%s            }\n", rn, c.String())
	}
	node("ValueExpr")
	node("ParamMarkerExpr")
	for _, name := range sorted(m.ifaces) {
		i := m.ifaces[name]
		im := m.implementers(i)
		if len(im) == 0 {
			continue
		}
		rn := rustTypeName(i.Obj())
		var from, sub strings.Builder
		if _, ok := isNode[rustTypeName(im[0].Obj())]; !ok {
			var a, c strings.Builder
			for _, x := range im {
				fmt.Fprintf(&a, "            Self::%s(x) => x.each(f),\n", variant(x))
				fmt.Fprintf(&c, "            Self::%s(x) => x.each_mut(f),\n", variant(x))
			}
			fmt.Fprintf(&each, "impl Each for %s {\n    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {\n        match self {\n%s        }\n    }\n    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {\n        match self {\n%s        }\n    }\n}\n\n", rn, a.String(), c.String())
			continue
		}
		fmt.Fprintf(&muts, "    %s(&'a mut %s),\n", rn, rn)
		for _, x := range im {
			fmt.Fprintf(&from, "            %s::%s(x) => Self::%s(x),\n", rn, variant(x), rustTypeName(x.Obj()))
			fmt.Fprintf(&sub, "                %s::%s(x) => x.each_mut(f),\n", rn, variant(x))
		}
		fmt.Fprintf(&each, "impl<'a> From<&'a %s> for NodeRef<'a> {\n    fn from(x: &'a %s) -> Self {\n        match x {\n%s        }\n    }\n}\n\n", rn, rn, strings.ReplaceAll(from.String(), rn+"::"+"", rn+"::"))
		fmt.Fprintf(&each, "impl Each for %s {\n    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {\n        f(NodeRef::from(self));\n    }\n    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {\n        f(NodeMut::%s(self));\n    }\n}\n\n", rn, rn)
		fmt.Fprintf(&kidsMut, "            Self::%s(x) => match x {\n%s            },\n", rn, sub.String())
	}
	return header + `#![allow(unused_variables)]

use crate::base::{P, deep};
use crate::*;

/// A node of a syntax tree.
#[derive(Debug, Clone, Copy)]
pub enum NodeRef<'a> {
` + refs.String() + `}

/// A node that can be changed. The enums are nodes too, so that a node can be replaced by one of another type;
/// their only child is the node in them.
#[derive(Debug)]
pub enum NodeMut<'a> {
` + muts.String() + `}

trait Each {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>));
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>));
}

impl<T: Each> Each for P<T> {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        (**self).each(f);
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        (**self).each_mut(f);
    }
}

impl<T: Each> Each for Option<T> {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        if let Some(x) = self {
            x.each(f);
        }
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        if let Some(x) = self {
            x.each_mut(f);
        }
    }
}

impl<T: Each> Each for Vec<T> {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        self.iter().for_each(|x| x.each(f));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        self.iter_mut().for_each(|x| x.each_mut(f));
    }
}

` + each.String() + `impl<'a> NodeRef<'a> {
    /// Gives the nodes right below this one, in the order of TiDB's visitors.
    pub fn children(self, f: &mut dyn FnMut(NodeRef<'a>)) {
        match self {
` + kids.String() + `            _ => {}
        }
    }
}

impl<'a> NodeMut<'a> {
    /// Gives the nodes right below this one, in the order of TiDB's visitors.
    pub fn children(self, f: &mut dyn FnMut(NodeMut<'a>)) {
        match self {
` + kidsMut.String() + `            _ => {}
        }
    }
}

/// Tells whether a tree has more than most nodes inside each other.
pub(crate) fn deeper_than(n: NodeRef<'_>, most: usize) -> bool {
    if most == 0 {
        return true;
    }
    let mut deeper = false;
    n.children(&mut |x| deeper = deeper || deep(|| deeper_than(x, most - 1)));
    deeper
}
`
}

// children writes calls of each for what a method visits. Conditions are left out: what is not there has no nodes.
func (m *model) children(b *strings.Builder, body []ast.Stmt, self types.Object, mut bool) {
	call, iter, amp := "each", "iter", "&"
	if mut {
		call, iter, amp = "each_mut", "iter_mut", "&mut "
	}
	// path gives the fields from the node to what is visited. What may be missing is taken apart before.
	var path func(e ast.Expr) (string, int)
	path = func(e ast.Expr) (string, int) {
		switch x := e.(type) {
		case *ast.ParenExpr:
			return path(x.X)
		case *ast.UnaryExpr:
			return path(x.X)
		case *ast.Ident:
			if m.w.info.Uses[x] == self {
				return "x", 0
			}
		case *ast.IndexExpr:
			p, n := path(x.X)
			fmt.Fprintf(b, "for x in %s%s {\n", amp, p)
			return "x", n + 1
		case *ast.SelectorExpr:
			p, n := path(x.X)
			if f, ok := m.w.info.Uses[x.Sel].(*types.Var); ok {
				if inner, ok := x.X.(*ast.SelectorExpr); ok {
					if g, ok := m.w.info.Uses[inner.Sel].(*types.Var); ok && m.nullable[g] {
						fmt.Fprintf(b, "for x in %s.%s() {\n", p, iter)
						if mut {
							b.WriteString("let x = &mut **x;\n")
						}
						return "x." + m.fieldName(f), n + 1
					}
				}
				return p + "." + m.fieldName(f), n
			}
		}
		log.Println("nodes: no path for", types.ExprString(e))
		return "x", 0
	}
	// Parts of one field that may be missing are visited together.
	open := ""
	end := func() {
		if open != "" {
			b.WriteString("}\n")
			open = ""
		}
	}
	defer end()
	emit := func(e ast.Expr) {
		out := b
		b = &strings.Builder{}
		p, n := path(e)
		pre := b.String()
		b = out
		line := fmt.Sprintf("%s.%s(f);\n", p, call)
		if n == 1 && pre == open {
			b.WriteString(line)
			return
		}
		end()
		b.WriteString(pre + line)
		if n == 1 {
			open = pre
			return
		}
		b.WriteString(strings.Repeat("}\n", n))
	}
	var simple func(body []ast.Stmt)
	simple = func(body []ast.Stmt) {
		for _, s := range body {
			switch s := s.(type) {
			case *ast.IfStmt:
				c := s.Cond
				if x, ok := c.(*ast.BinaryExpr); ok && x.Op.String() == "&&" {
					c = x.Y
				}
				if u, ok := c.(*ast.UnaryExpr); ok {
					if x, ok := u.X.(*ast.CallExpr); ok {
						if f, ok := x.Fun.(*ast.SelectorExpr); ok && strings.EqualFold(f.Sel.Name, "AcceptInPlace") {
							emit(f.X)
							continue
						}
					}
				}
				if s.Else != nil {
					end()
					x := types.ExprString(s.Cond)
					if strings.HasPrefix(x, "len(") {
						f := s.Cond.(*ast.BinaryExpr).X.(*ast.CallExpr).Args[0]
						p, _ := path(f)
						fmt.Fprintf(b, "if %s.is_empty() {\n", p)
						m.children(b, s.Else.(*ast.BlockStmt).List, self, mut)
						b.WriteString("} else {\n")
						m.children(b, s.Body.List, self, mut)
						b.WriteString("}\n")
					} else {
						m.children(b, s.Body.List, self, mut)
						m.children(b, s.Else.(*ast.BlockStmt).List, self, mut)
					}
					continue
				}
				simple(s.Body.List)
			case *ast.RangeStmt:
				if s.Value == nil {
					simple(s.Body.List)
				} else {
					emit(s.X)
				}
			}
		}
	}
	simple(body)
}
