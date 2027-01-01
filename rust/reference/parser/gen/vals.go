package main

import (
	"fmt"
	"go/ast"
	"go/types"
	"strings"
)

// seed finds the types of semantic values.
func (m *model) seed() {
	for k := range m.g.rules {
		for _, s := range m.g.cases[k] {
			ast.Inspect(s, func(n ast.Node) bool {
				switch n := n.(type) {
				case *ast.AssignStmt:
					for i, l := range n.Lhs {
						if yyval(l) == "item" && len(n.Lhs) == len(n.Rhs) {
							m.val(m.w.info.Types[n.Rhs[i]].Type)
						}
					}
				case *ast.TypeAssertExpr:
					if n.Type != nil {
						m.val(m.w.info.Types[n.Type].Type)
					}
				case *ast.CompositeLit:
					m.rs(m.w.info.Types[n].Type, false)
				}
				return true
			})
		}
	}
	for _, n := range []string{"ExprNode", "StmtNode", "ResultSetNode"} {
		m.rs(m.w.pkgs[base+"/ast"].types.Scope().Lookup(n).Type(), false)
	}
}

// val notes a type that a semantic value has, and gives the name of its variant.
func (m *model) val(t types.Type) string {
	t = types.Unalias(t)
	if isAny(t) || types.TypeString(t, nil) == "untyped nil" {
		return ""
	}
	name := m.vname(t)
	if b := basicOf(t); b != nil && b.Info()&types.IsUntyped != 0 {
		t = types.Default(t)
		name = m.vname(t)
	}
	if name != "Str" && name != "Lit" && name != "Expr" && name != "Stmt" {
		m.vals[name] = t
	}
	m.rs(t, false)
	return name
}

func (m *model) vname(t types.Type) string {
	if nameOf(t) == "BinaryLiteral" {
		return "Lit"
	}
	if n := named(t); n != nil && n.Obj().Pkg() != nil {
		return rustTypeName(n.Obj())
	}
	switch u := types.Unalias(t).(type) {
	case *types.Basic:
		switch u.Kind() {
		case types.String, types.UntypedString:
			return "Str"
		case types.Uint8:
			return "Byte"
		}
		n := types.Default(u).(*types.Basic).Name()
		return strings.ToUpper(n[:1]) + n[1:]
	case *types.Pointer:
		if isStruct(u.Elem()) {
			if n := m.vname(u.Elem()); n == "WindowSpec" || n == "PartitionInterval" || n == "RefreshStatsMode" {
				return n + "Ptr"
			}
			return m.vname(u.Elem())
		}
		return "Opt" + m.vname(u.Elem())
	case *types.Slice:
		if isAny(u.Elem()) {
			return "Any"
		}
		return m.vname(u.Elem()) + "List"
	case *types.Array:
		return "Any"
	case *types.Interface:
		return "Stmt"
	}
	return fmt.Sprintf("UNKNOWN%T", t)
}

// emitVals makes the type of semantic values and its conversions.
func (m *model) emitVals() string {
	var b strings.Builder
	b.WriteString(header + "use crate::base::*;\nuse crate::parse::FromVal;\nuse crate::*;\n\n/// A semantic value of the parser.\n#[derive(Debug, Clone, Default)]\n#[allow(dead_code)]\npub enum Val<'a> {\n    #[default]\n    None,\n    /// A part of the statement.\n    Ident(&'a [u8]),\n    Str(Str),\n    /// A literal.\n    Lit(Value),\n    Any(Vec<Val<'a>>),\n    Expr(Expr),\n    Stmt(Stmt),\n    /// A complete statement, for the list of results.\n    Done(Stmt),\n")
	rust := func(name string) string {
		s := m.rs(m.vals[name], false)
		return strings.ReplaceAll(s, "Vec<Val>", "Vec<Val<'a>>")
	}
	names := sorted(m.vals)
	for _, n := range names {
		if n == "Any" {
			continue
		}
		if big(m.vals[n]) {
			fmt.Fprintf(&b, "    %s(P<%s>),\n", n, rust(n))
			continue
		}
		fmt.Fprintf(&b, "    %s(%s),\n", n, rust(n))
	}
	b.WriteString("}\n\n")
	done := map[string]bool{}
	impl := func(ty, one, into string) {
		if done[ty] {
			return
		}
		done[ty] = true
		fmt.Fprintf(&b, "impl<'a> FromVal<'a> for %s {\n    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {\n        match v {\n%s            _ => None,\n        }\n    }\n    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {\n        match v {\n%s            _ => None,\n        }\n    }\n    fn take(v: Val<'a>) -> Option<Self> {\n        match v {\n%s            _ => None,\n        }\n    }\n}\n\n", ty, one, one, into)
	}
	// Nodes can be in a value as themselves or in an enum of nodes.
	expr, stmt := m.ifaces["ExprNode"], m.ifaces["StmtNode"]
	for _, n := range names {
		if n == "Any" {
			continue
		}
		t := m.vals[n]
		ty := rust(n)
		if big(t) {
			v := fmt.Sprintf("            Val::%s(x) => Some(x),\n", n)
			impl(ty, v, strings.Replace(v, "Some(x)", "Some(x.into_inner())", 1))
			continue
		}
		one := fmt.Sprintf("            Val::%s(x) => Some(x),\n", n)
		for _, o := range names {
			if o != n && o != "Any" && rust(o) == ty {
				one += fmt.Sprintf("            Val::%s(x) => Some(x),\n", o)
			}
		}
		if ty == "ValueExpr" {
			one += "            Val::Expr(Expr::Value(x)) => Some(x),\n"
		}
		if ty == "ParamMarkerExpr" {
			one += "            Val::Expr(Expr::ParamMarker(x)) => Some(x),\n"
		}
		into := one
		if i := m.ifaces[nameGoName(t)]; i != nil {
			for _, src := range names {
				st := m.vals[src]
				if e, ok := deref(st); ok && isStruct(e) {
					for _, x := range m.implementers(i) {
						if x.Obj() == named(e).Obj() {
							into += fmt.Sprintf("            Val::%s(x) => Some(x.into()),\n", src)
						}
					}
				}
			}
			for _, o := range []string{"Expr", "Stmt", "ResultSet"} {
				if o == rustTypeName(i.Obj()) || !m.meets(i, o) {
					continue
				}
				if m.covers(i, o) {
					into += fmt.Sprintf("            Val::%s(x) => Some(x.into()),\n", o)
				} else {
					into += fmt.Sprintf("            Val::%s(x) => x.try_into().ok(),\n", o)
				}
			}
			impl(ty, one, into)
			continue
		}
		if e, ok := deref(t); ok && isStruct(e) {
			o := named(e)
			if m.isExpr(o) && m.made[o.Obj().Name()] {
				one += fmt.Sprintf("            Val::Expr(Expr::%s(x)) => Some(x),\n", variant(o))
			}
			if m.isStmt(o) && m.made[o.Obj().Name()] {
				one += fmt.Sprintf("            Val::Stmt(Stmt::%s(x)) => Some(x),\n", variant(o))
			}
			for _, x := range m.implementers(m.ifaces["ResultSetNode"]) {
				if x.Obj() == o.Obj() {
					one += fmt.Sprintf("            Val::ResultSet(ResultSet::%s(x)) => Some(x),\n", variant(o))
				}
			}
			into = one
		}
		impl(ty, one, into)
	}
	arms := func(i *types.Named, rn string) string {
		into := fmt.Sprintf("            Val::%s(x) => Some(x),\n", rn)
		for _, src := range names {
			st := m.vals[src]
			if n := nameGo(st); n == "ValueExpr" || n == "ParamMarkerExpr" {
				if rn == "Expr" {
					into += fmt.Sprintf("            Val::%s(x) => Some(x.into()),\n", src)
				}
				continue
			}
			if e, ok := deref(st); ok && isStruct(e) {
				for _, x := range m.implementers(i) {
					if x.Obj() == named(e).Obj() {
						into += fmt.Sprintf("            Val::%s(x) => Some(x.into()),\n", src)
					}
				}
			}
		}
		return into
	}
	impl("Expr", "            Val::Expr(x) => Some(x),\n", arms(expr, "Expr"))
	impl("Stmt", "            Val::Stmt(x) => Some(x),\n", arms(stmt, "Stmt"))
	impl("Vec<Val<'a>>", "            Val::Any(x) => Some(x),\n", "            Val::Any(x) => Some(x),\n")
	impl("Value", "            Val::Lit(x) => Some(x),\n", "            Val::Lit(x) => Some(x),\n")
	return b.String()
}

func nameGoName(t types.Type) string {
	if n := named(t); n != nil {
		return n.Obj().Name()
	}
	return ""
}

func (m *model) set(i *types.Named) map[string]bool {
	out := map[string]bool{}
	for _, x := range m.implementers(i) {
		out[x.Obj().Name()] = true
	}
	return out
}

func (m *model) byRust(o string) *types.Named {
	for _, i := range m.ifaces {
		if rustTypeName(i.Obj()) == o {
			return i
		}
	}
	return nil
}

func (m *model) meets(i *types.Named, o string) bool {
	a, b := m.set(i), m.set(m.byRust(o))
	for x := range a {
		if b[x] {
			return true
		}
	}
	return false
}

func (m *model) covers(i *types.Named, o string) bool {
	a, b := m.set(i), m.set(m.byRust(o))
	for x := range b {
		if !a[x] {
			return false
		}
	}
	return true
}

// emitDispatch makes what the enums of nodes pass on to the nodes.
func (m *model) emitDispatch() string {
	var b strings.Builder
	for _, name := range sorted(m.ifaces) {
		i := m.ifaces[name]
		rn := rustTypeName(i.Obj())
		im := m.implementers(i)
		if len(im) == 0 {
			continue
		}
		own := "pub fn restore"
		if o, _, _ := types.LookupFieldOrMethod(i, true, i.Obj().Pkg(), "Restore"); o == nil {
			own = "pub fn restore_inner"
		}
		fmt.Fprintf(&b, "impl %s {\n    /// Writes the node as SQL.\n    "+own+"(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {\n        match self {\n", rn)
		for _, x := range im {
			f := "restore"
			if o, _, _ := types.LookupFieldOrMethod(types.NewPointer(x), true, x.Obj().Pkg(), "Restore"); o == nil {
				f = "restore_inner"
			}
			fmt.Fprintf(&b, "            Self::%s(x) => deep(|| x.%s(ctx)),\n", variant(x), f)
		}
		b.WriteString("        }\n    }\n}\n\n")
		for _, key := range sorted(m.passed) {
			nm, ok := strings.CutPrefix(key, i.Obj().Name()+".")
			if !ok || nm == "restore" {
				continue
			}
			sig := m.passed[key]
			ps, as := "", ""
			for k := 0; k < sig.Params().Len(); k++ {
				ps += fmt.Sprintf(", a%d: %s", k, m.rs(sig.Params().At(k).Type(), false))
				as += fmt.Sprintf("a%d, ", k)
			}
			ret := ""
			if sig.Results().Len() == 1 {
				ret = " -> " + m.rs(sig.Results().At(0).Type(), false)
				if isError(sig.Results().At(0).Type()) {
					ret = " -> Result<(), Error>"
				}
			}
			fmt.Fprintf(&b, "impl %s {\n    pub(crate) fn %s(&self%s)%s {\n        match self {\n", rn, methodName(nm), ps, ret)
			for _, x := range im {
				fmt.Fprintf(&b, "            Self::%s(x) => x.%s(%s),\n", variant(x), methodName(nm), as)
			}
			b.WriteString("        }\n    }\n}\n\n")
		}
		for _, x := range im {
			bx, v := m.boxed(x), variant(x)
			fmt.Fprintf(&b, "impl Pick<%s> for %s {\n    fn get(&self) -> Option<&%s> {\n        if let Self::%s(x) = self { Some(x) } else { None }\n    }\n    fn get_mut(&mut self) -> Option<&mut %s> {\n        if let Self::%s(x) = self { Some(x) } else { None }\n    }\n    fn into(self) -> Option<%s> {\n        if let Self::%s(x) = self { Some(x) } else { None }\n    }\n}\n\n", bx, rn, bx, v, bx, v, bx, v)
		}
		fmt.Fprintf(&b, "impl %s {\n    /// The node, when it is of type T.\n    pub fn pick<T>(&self) -> Option<&T>\n    where\n        Self: Pick<T>,\n    {\n        self.get()\n    }\n\n    pub fn pick_mut<T>(&mut self) -> Option<&mut T>\n    where\n        Self: Pick<T>,\n    {\n        self.get_mut()\n    }\n\n    pub fn pick_into<T>(self) -> Option<T>\n    where\n        Self: Pick<T>,\n    {\n        Pick::into(self)\n    }\n}\n\n", rn)
	}
	return b.String()
}

// big values are in boxes, so that the stack of values has small elements.
func big(t types.Type) bool { return isStruct(t) && !handTypes[nameGoName(t)] }
