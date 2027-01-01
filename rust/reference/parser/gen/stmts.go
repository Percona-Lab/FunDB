package main

import (
	"fmt"
	"go/ast"
	"go/token"
	"go/types"
	"strings"
)

func (t *trans) block(body []ast.Stmt) string {
	var b strings.Builder
	for i := 0; i < len(body); i++ {
		// v, err := f(); if err != nil { ... }
		if a, ok := body[i].(*ast.AssignStmt); ok && len(a.Lhs) == 2 && len(a.Rhs) == 1 && i+1 < len(body) {
			if f, ok := body[i+1].(*ast.IfStmt); ok && f.Init == nil && types.ExprString(f.Cond) == "err != nil" && types.ExprString(a.Lhs[1]) == "err" {
				n := "_"
				if id := a.Lhs[0].(*ast.Ident); id.Name != "_" {
					n = "mut " + t.name(id)
				}
				h := t.block(f.Body.List)
				if strings.TrimSpace(h) == "return Err(err);" {
					fmt.Fprintf(&b, "let %s = %s?;\n", n, t.val(a.Rhs[0]))
				} else {
					fmt.Fprintf(&b, "let %s = match %s {\nOk(v) => v,\nErr(err) => {\n%s}\n};\n", n, t.val(a.Rhs[0]), h)
				}
				i++
				continue
			}
		}
		// err := f(); if err != nil { return err }
		if a, ok := body[i].(*ast.AssignStmt); ok && len(a.Lhs) == 1 && len(a.Rhs) == 1 && i+1 < len(body) && types.ExprString(a.Lhs[0]) == "err" {
			if f, ok := body[i+1].(*ast.IfStmt); ok && f.Init == nil && types.ExprString(f.Cond) == "err != nil" && strings.TrimSpace(t.block(f.Body.List)) == "return Err(err);" {
				b.WriteString(t.val(a.Rhs[0]) + "?;\n")
				i++
				continue
			}
		}
		// A copy of the context with other flags.
		if a, ok := body[i].(*ast.AssignStmt); ok && len(a.Lhs) == 1 && types.ExprString(a.Rhs[0]) == "*ctx" {
			t.copies[types.ExprString(a.Lhs[0])] = true
			b.WriteString("let old_flags = ctx.flags;\n" + t.block(body[i+1:]))
			s := b.String()
			if strings.HasSuffix(s, "return Ok(());\n") {
				return strings.TrimSuffix(s, "return Ok(());\n") + "ctx.flags = old_flags;\nreturn Ok(());\n"
			}
			return s + "ctx.flags = old_flags;\n"
		}
		b.WriteString(t.stmt(body[i]))
	}
	return b.String()
}

func (t *trans) isErrCheck(s *ast.IfStmt) (ast.Expr, bool) {
	a, ok := s.Init.(*ast.AssignStmt)
	if !ok || len(a.Lhs) != 1 || types.ExprString(a.Lhs[0]) != "err" || types.ExprString(s.Cond) != "err != nil" {
		return nil, false
	}
	return a.Rhs[0], true
}

func (t *trans) stmt(s ast.Stmt) string {
	switch s := s.(type) {
	case *ast.BlockStmt:
		return t.block(s.List)
	case *ast.EmptyStmt:
		return ""
	case *ast.ExprStmt:
		c, ok := s.X.(*ast.CallExpr)
		if !ok {
			return t.fail(s, "statement %s", types.ExprString(s.X))
		}
		if s, ok := t.typeOf(c).(*types.Named); ok && isError(s) && t.method {
			return "let _ = " + t.call(c) + ";\n"
		}
		if s := t.call(c); s != "" {
			return s + ";\n"
		}
		return ""
	case *ast.ReturnStmt:
		return t.returns(s)
	case *ast.DeclStmt:
		out := ""
		if types.ExprString(s.Decl.(*ast.GenDecl).Specs[0].(*ast.ValueSpec).Names[0]) == "err" && t.method {
			t.result[t.w.info.Defs[s.Decl.(*ast.GenDecl).Specs[0].(*ast.ValueSpec).Names[0]]] = true
			return "let mut err = Ok(());\n"
		}
		for _, sp := range s.Decl.(*ast.GenDecl).Specs {
			v, ok := sp.(*ast.ValueSpec)
			if !ok {
				return t.fail(s, "declaration")
			}
			for i, id := range v.Names {
				o := t.w.info.Defs[id]
				if len(v.Values) > i {
					out += "let mut " + t.name(id) + " = " + t.as(v.Values[i], o.Type(), t.m.nullable[o]) + ";\n"
				} else {
					out += fmt.Sprintf("let mut %s: %s = Default::default();\n", t.name(id), t.m.rs(o.Type(), t.m.nullable[o]))
				}
			}
		}
		return out
	case *ast.IncDecStmt:
		op := " += 1;\n"
		if s.Tok == token.DEC {
			op = " -= 1;\n"
		}
		return t.place(s.X, true) + op
	case *ast.AssignStmt:
		if len(s.Lhs) != len(s.Rhs) {
			if len(s.Lhs) == 2 && types.ExprString(s.Lhs[1]) == "_" {
				// x, _ := y.(*T)
				if a, ok := s.Rhs[0].(*ast.TypeAssertExpr); ok {
					if b, _, _, ok := t.slot(a.X); ok {
						to := t.typeOf(a.Type)
						o := t.w.info.Defs[s.Lhs[0].(*ast.Ident)]
						if canNil(to) {
							if !t.m.nullable[o] {
								t.m.nullable[o] = true
							}
							return fmt.Sprintf("let mut %s = p.get_opt::<%s>(%s)?;\n", t.name(s.Lhs[0].(*ast.Ident)), t.m.rs(to, false), b)
						}
						return fmt.Sprintf("let mut %s = p.get_opt::<%s>(%s)?.unwrap_or_default();\n", t.name(s.Lhs[0].(*ast.Ident)), t.m.rs(to, false), b)
					}
				}
			}
			if c, ok := s.Rhs[0].(*ast.CallExpr); ok && len(s.Lhs) == 2 {
				var ns []string
				for _, l := range s.Lhs {
					n := t.name(l.(*ast.Ident))
					if n != "_" {
						n = "mut " + n
					}
					ns = append(ns, n)
				}
				return "let (" + strings.Join(ns, ", ") + ") = " + t.call(c) + ";\n"
			}
			return t.fail(s, "assignment of %d from %d", len(s.Lhs), len(s.Rhs))
		}
		out := ""
		for i := range s.Lhs {
			out += t.assign(s, s.Lhs[i], s.Rhs[i])
		}
		return out
	case *ast.IfStmt:
		return t.ifs(s)
	case *ast.RangeStmt:
		return t.rang(s)
	case *ast.ForStmt:
		if s.Init != nil || s.Post != nil {
			return t.fail(s, "for")
		}
		if s.Cond == nil {
			return "loop {\n" + t.block(s.Body.List) + "}\n"
		}
		return "while " + t.cond(s.Cond) + " {\n" + t.block(s.Body.List) + "}\n"
	case *ast.SwitchStmt:
		return t.switches(s)
	case *ast.TypeSwitchStmt:
		return t.typeSwitch(s)
	case *ast.DeferStmt:
		if x := types.ExprString(s.Call); x == "ctx.RestoreCTEFunc()()" {
			t.ctes = true
			return ""
		}
		if f, ok := s.Call.Fun.(*ast.FuncLit); ok {
			if a, ok := f.Body.List[0].(*ast.AssignStmt); ok && types.ExprString(a.Lhs[0]) == "ctx.Flags" {
				t.flags = true
				return ""
			}
		}
		t.braces = true
		return ""
	case *ast.BranchStmt:
		if s.Tok == token.BREAK {
			for n := t.parent[s]; n != nil; n = t.parent[n] {
				switch n.(type) {
				case *ast.ForStmt, *ast.RangeStmt:
					return "break;\n"
				case *ast.SwitchStmt:
					t.sw++
					return "break 'sw;\n"
				}
			}
		}
		return s.Tok.String() + ";\n"
	}
	return t.fail(s, "statement %T", s)
}

func (t *trans) returns(s *ast.ReturnStmt) string {
	if t.rule >= 0 && !t.method {
		return "return Err(Abort);\n"
	}
	switch len(s.Results) {
	case 0:
		if t.ret == "error" {
			return "return Ok(());\n"
		}
		return "return;\n"
	case 1:
		e := s.Results[0]
		if t.ret == "error" {
			if t.isNil(e) {
				return "return Ok(());\n"
			}
			return "return " + t.errValue(e) + ";\n"
		}
		if t.ret == "static" {
			return "return " + t.strref(e) + ";\n"
		}
		return "return " + t.val(e) + ";\n"
	}
	return t.fail(s, "return of %d values", len(s.Results))
}

// errValue gives a Result for a returned error.
func (t *trans) errValue(e ast.Expr) string {
	if id, ok := e.(*ast.Ident); ok {
		o := t.obj(id)
		if t.result[o] {
			return t.name(id)
		}
		if o.Parent() == o.Pkg().Scope() {
			return "Err(" + t.errorOf(e) + ")"
		}
		return "Err(" + t.name(id) + ")"
	}
	c, ok := e.(*ast.CallExpr)
	if !ok {
		return t.fail(e, "error value %s", types.ExprString(e))
	}
	switch f := types.ExprString(c.Fun); f {
	case "errors.Trace", "errors.Annotate", "errors.Annotatef":
		return t.errValue(c.Args[0])
	case "errors.New":
		return "Err(Error::plain(" + t.strref(c.Args[0]) + "))"
	case "errors.Errorf", "fmt.Errorf":
		return "Err(Error::plain(&format_go(" + t.strref(c.Args[0]) + ", &[" + t.args(c.Args[1:]) + "])))"
	default:
		s := t.call(c)
		if strings.HasPrefix(s, "errs::") {
			return "Err(" + s + ")"
		}
		return s
	}
}

func (t *trans) assign(s *ast.AssignStmt, l, r ast.Expr) string {
	if f := yyval(l); f != "" && t.rule >= 0 {
		var v string
		switch f {
		case "item":
			v = t.toVal(r)
		case "ident":
			switch {
			case t.constant(r) != "":
				v = "Val::Ident(" + t.constant(r) + ".as_bytes())"
			default:
				if b, sf, i, ok := t.slot(r); ok && sf == "ident" && t.last(i, r.(*ast.SelectorExpr).X) {
					v = "p.take(" + b + ")"
				} else {
					v = "Val::Str(" + t.val(r) + ")"
				}
			}
		case "expr", "statement":
			to := map[string]string{"expr": "ExprNode", "statement": "StmtNode"}[f]
			ty := t.w.pkgs[base+"/ast"].types.Scope().Lookup(to).Type()
			n := map[string]string{"expr": "Expr", "statement": "Stmt"}[f]
			if t.isNil(r) {
				v = "Val::None"
			} else if b, sf, i, ok := t.slot(r); ok && sf == f && t.last(i, r.(*ast.SelectorExpr).X) {
				v = "p.take(" + b + ")"
			} else if t.null(r) {
				v = t.as(r, ty, true) + ".map_or(Val::None, Val::" + n + ")"
			} else {
				v = "Val::" + n + "(" + t.as(r, ty, false) + ")"
			}
		default:
			return t.fail(s, "$$ part %s", f)
		}
		return "yy = " + v + ";\n"
	}
	if id, ok := l.(*ast.Ident); ok && id.Name == "_" {
		return "let _ = " + t.val(r) + ";\n"
	}
	// append to the same list
	if c, ok := r.(*ast.CallExpr); ok && types.ExprString(c.Fun) == "append" && types.ExprString(c.Args[0]) == types.ExprString(l) && !t.method {
		x := t.place(l, true)
		el := t.typeOf(c.Args[0]).Underlying().(*types.Slice).Elem()
		if c.Ellipsis != token.NoPos {
			return x + ".extend(" + t.val(c.Args[1]) + ");\n"
		}
		out := ""
		for _, a := range c.Args[1:] {
			out += x + ".push(" + t.elem(a, el) + ");\n"
		}
		return out
	}
	if f, ok := r.(*ast.FuncLit); ok {
		old := t.ret
		ret, tail := "", ""
		t.ret = ""
		if f.Type.Results != nil {
			t.ret, ret, tail = "error", " -> Result<(), Error>", "Ok(())\n"
		}
		b := t.block(f.Body.List)
		t.ret = old
		if t.flags {
			tail = "ctx.flags = orig_flags;\n" + tail
			t.flags = false
		}
		if tail != "" {
			b = strings.TrimSuffix(b, "return Ok(());\n") + tail
		}
		return "let mut " + t.name(l.(*ast.Ident)) + " = |ctx: &mut RestoreCtx|" + ret + " {\n" + b + "};\n"
	}
	if s.Tok == token.DEFINE {
		id, ok := l.(*ast.Ident)
		if !ok {
			return t.fail(s, "definition")
		}
		o := t.w.info.Defs[id]
		if o == nil {
			return t.place(l, true) + " = " + t.as(r, t.typeOf(l), t.null(l)) + ";\n"
		}
		if (t.method) && !t.m.isCopy(o.Type()) {
			return t.defineRef(id, o, r)
		}
		return "let mut " + t.name(id) + " = " + t.as(r, o.Type(), t.m.nullable[o]) + ";\n"
	}
	op := " = "
	if s.Tok != token.ASSIGN {
		op = " " + s.Tok.String() + " "
		return t.place(l, true) + op + t.num(r) + ";\n"
	}
	if ix, ok := l.(*ast.IndexExpr); ok {
		return "*" + t.place(l, true) + op + t.elem(r, t.typeOf(ix.X).Underlying().(*types.Slice).Elem()) + ";\n"
	}
	if id, ok := l.(*ast.Ident); ok && t.method && isString(t.typeOf(l)) && t.refs[t.obj(id)] {
		return t.place(l, true) + op + t.strref(r) + ";\n"
	}
	return t.place(l, true) + op + t.as(r, t.typeOf(l), t.null(l)) + ";\n"
}

func (t *trans) defineRef(id *ast.Ident, o types.Object, r ast.Expr) string {
	if c, ok := r.(*ast.CallExpr); ok {
		t.result[o] = isError(o.Type())
		return "let mut " + t.name(id) + " = " + t.call(c) + ";\n"
	}
	t.refs[o] = true
	if canNil(o.Type()) && t.null(r) {
		t.typ[o] = "optref"
		t.m.nullable[o] = true
		return "let " + t.name(id) + " = " + t.place(r, false) + ".as_ref();\n"
	}
	return "let mut " + t.name(id) + " = " + t.strrefOr(r) + ";\n"
}

func (t *trans) strrefOr(r ast.Expr) string {
	if isString(t.typeOf(r)) {
		return t.strref(r)
	}
	return "&" + t.place(r, false)
}

func (t *trans) ifs(s *ast.IfStmt) string {
	els := ""
	if s.Else != nil {
		switch e := s.Else.(type) {
		case *ast.IfStmt:
			x := t.ifs(e)
			if strings.HasPrefix(x, "if ") {
				els = " else " + strings.TrimSuffix(x, "\n")
			} else {
				els = " else {\n" + x + "}"
			}
		case *ast.BlockStmt:
			els = " else {\n" + t.block(e.List) + "}"
		}
	}
	if s.Init != nil {
		if f, ok := t.isErrCheck(s); ok {
			h := t.block(s.Body.List)
			if strings.TrimSpace(h) == "return Err(err);" && els == "" {
				return t.val(f) + "?;\n"
			}
			return "if let Err(err) = " + t.val(f) + " {\n" + h + "}" + els + "\n"
		}
		a, ok := s.Init.(*ast.AssignStmt)
		if ok && len(a.Lhs) == 1 && len(a.Rhs) == 1 {
			return "{\n" + t.stmt(a) + "if " + t.cond(s.Cond) + " {\n" + t.block(s.Body.List) + "}" + els + "\n}\n"
		}
		if ok && len(a.Lhs) == 2 && len(a.Rhs) == 1 {
			x, isT := a.Rhs[0].(*ast.TypeAssertExpr)
			okName := types.ExprString(a.Lhs[1])
			cond, rest := s.Cond, ""
			_ = rest
			if isT {
				name := a.Lhs[0].(*ast.Ident)
				to := t.m.rs(t.typeOf(x.Type), false)
				more := ""
				if b, ok := cond.(*ast.BinaryExpr); ok && b.Op == token.LAND && types.ExprString(b.X) == okName {
					cond = b.X
					if name.Name != "_" {
						t.refs[t.w.info.Defs[name]] = true
					}
					more = " && " + t.cond(b.Y)
				}
				if types.ExprString(cond) != okName {
					return t.fail(s, "if %s", types.ExprString(s.Cond))
				}
				if b, _, _, ok := t.slot(x.X); ok {
					let := ""
					if name.Name != "_" {
						if more != "" {
							return t.fail(s, "if with more")
						}
						let = "let mut " + t.name(name) + " = " + t.valAssert(x, s.Body) + ";\n"
					}
					return "if p.is::<" + to + ">(" + b + ")" + more + " {\n" + let + t.block(s.Body.List) + "}" + els + "\n"
				}
				if isAny(t.typeOf(x.X)) {
					n := "_"
					if name.Name != "_" {
						n = t.name(name)
						t.refs[t.w.info.Defs[name]] = true
					}
					return "if let Some(" + n + ") = " + turbo(to) + "::peek(" + amp(t.place(x.X, false)) + ")" + more + " {\n" + t.block(s.Body.List) + "}" + els + "\n"
				}
				recv := t.place(x.X, false)
				if t.null(x.X) {
					recv += ".as_ref().and_then(|x| x.pick::<" + to + ">())"
				} else {
					recv += ".pick::<" + to + ">()"
				}
				if name.Name == "_" {
					return "if " + recv + ".is_some()" + more + " {\n" + t.block(s.Body.List) + "}" + els + "\n"
				}
				t.refs[t.w.info.Defs[name]] = true
				return "if let Some(" + t.name(name) + ") = " + recv + more + " {\n" + t.block(s.Body.List) + "}" + els + "\n"
			}
		}
		return t.fail(s, "if with %s", "statement")
	}
	c := t.cond(s.Cond)
	if strings.Contains(c, "has_restore_for_non_prep_plan_cache") {
		// Nothing sets this flag here.
		c = "false"
	}
	switch {
	case c == "true":
		return "{\n" + t.block(s.Body.List) + "}\n"
	case c == "false":
		if els == "" {
			return ""
		}
		return strings.TrimPrefix(els, " else ") + "\n"
	}
	return "if " + c + " {\n" + t.block(s.Body.List) + "}" + els + "\n"
}

// valAssert is the value of an assertion in an if. Uses in else do not count.
func (t *trans) valAssert(x *ast.TypeAssertExpr, body ast.Node) string {
	i, _ := t.m.slotIndex(t.rule, x.X.(*ast.SelectorExpr).X)
	to := t.m.rs(t.typeOf(x.Type), false)
	if t.last(i, body) && !t.m.isCopy(t.typeOf(x.Type)) {
		return "p.get::<" + to + ">(" + at(i) + ")?"
	}
	return t.val(x)
}

// changed tells whether a field of a variable is set.
func (t *trans) changed(body ast.Node, o types.Object) bool {
	out := false
	ast.Inspect(body, func(n ast.Node) bool {
		if a, ok := n.(*ast.AssignStmt); ok {
			for _, l := range a.Lhs {
				if s, ok := l.(*ast.SelectorExpr); ok {
					if id, ok := s.X.(*ast.Ident); ok && t.obj(id) == o {
						out = true
					}
				}
			}
		}
		return true
	})
	return out
}

func (t *trans) rang(s *ast.RangeStmt) string {
	if s.Value == nil && s.Key == nil {
		return t.fail(s, "range without variables")
	}
	ty := t.typeOf(s.X)
	if isInt(ty) {
		return fmt.Sprintf("for %s in 0..%s {\n%s}\n", t.name(s.Key.(*ast.Ident)), t.num(s.X), t.block(s.Body.List))
	}
	sl, ok := ty.Underlying().(*types.Slice)
	if !ok {
		return t.fail(s, "range over %s", ty)
	}
	v := "_"
	over := ""
	byRef := ""
	if s.Value != nil {
		id := s.Value.(*ast.Ident)
		v = t.name(id)
		o := t.w.info.Defs[id]
		if x, ok := deref(sl.Elem()); ok && isStruct(x) {
			t.typ[o] = "struct"
		}
		if x, ok := t.owned(s.X); ok && !t.m.isCopy(sl.Elem()) {
			over = x
			if !t.method {
				v = "mut " + v
			}
		} else {
			t.refs[o] = true
			if t.m.isCopy(sl.Elem()) {
				byRef = "&"
			}
		}
	}
	if over == "" {
		over = t.place(s.X, false)
		if !strings.HasPrefix(over, "p.peek") {
			over = "&" + over
		}
	}
	if s.Value != nil && t.changed(s.Body, t.w.info.Defs[s.Value.(*ast.Ident)]) && !strings.HasPrefix(v, "mut ") {
		over = "&mut " + strings.TrimPrefix(over, "&")
	}
	body := t.block(s.Body.List)
	if s.Key != nil && types.ExprString(s.Key) != "_" {
		if strings.HasPrefix(over, "&") || strings.HasPrefix(over, "p.peek") {
			over = strings.TrimPrefix(over, "&") + ".iter()"
		} else {
			over += ".into_iter()"
		}
		return fmt.Sprintf("for (%s, %s%s) in %s.enumerate() {\nlet %s = %s as i64;\n%s}\n", t.name(s.Key.(*ast.Ident)), byRef, v, over, t.name(s.Key.(*ast.Ident)), t.name(s.Key.(*ast.Ident)), body)
	}
	return fmt.Sprintf("for %s%s in %s {\n%s}\n", byRef, v, over, body)
}

func (t *trans) switches(s *ast.SwitchStmt) string {
	n := t.sw
	out := t.switch1(s)
	if t.sw > n {
		t.sw = n
		return "'sw: " + out
	}
	return out
}

func (t *trans) switch1(s *ast.SwitchStmt) string {
	if s.Init != nil {
		return t.fail(s, "switch with statement")
	}
	var b strings.Builder
	def := ""
	first := true
	str := s.Tag != nil && isString(t.typeOf(s.Tag)) && !t.m.isEnum(t.typeOf(s.Tag))
	tag := ""
	if s.Tag != nil {
		if str {
			tag = t.strref(s.Tag)
		} else {
			tag = t.val(s.Tag)
		}
		if _, ok := unparen(s.Tag).(*ast.Ident); !ok {
			b.WriteString("{\nlet tag = " + tag + ";\n")
			tag = "tag"
		} else {
			b.WriteString("{\n")
		}
	} else {
		b.WriteString("{\n")
	}
	for _, c := range s.Body.List {
		c := c.(*ast.CaseClause)
		if c.List == nil {
			def = t.block(c.Body)
			continue
		}
		if len(c.Body) > 0 {
			if x, ok := c.Body[len(c.Body)-1].(*ast.BranchStmt); ok && x.Tok == token.FALLTHROUGH {
				return t.fail(s, "fallthrough")
			}
		}
		var conds []string
		for _, e := range c.List {
			switch {
			case s.Tag == nil:
				conds = append(conds, t.cond(e))
			case str:
				conds = append(conds, "same("+tag+", "+t.strref(e)+")")
			default:
				conds = append(conds, tag+" == "+strings.TrimSuffix(t.val(e), "u8"))
			}
		}
		if !first {
			b.WriteString(" else ")
		}
		first = false
		b.WriteString("if " + strings.Join(conds, " || ") + " {\n" + t.block(c.Body) + "}")
	}
	if def != "" {
		if first {
			b.WriteString(def)
		} else {
			b.WriteString(" else {\n" + def + "}")
		}
	}
	b.WriteString("\n}\n")
	return b.String()
}

func (t *trans) typeSwitch(s *ast.TypeSwitchStmt) string {
	var x ast.Expr
	bound := ""
	switch a := s.Assign.(type) {
	case *ast.AssignStmt:
		x = a.Rhs[0].(*ast.TypeAssertExpr).X
		bound = t.name(a.Lhs[0].(*ast.Ident))
	case *ast.ExprStmt:
		x = a.X.(*ast.TypeAssertExpr).X
	}
	any_ := isAny(t.typeOf(x))
	var sub string
	owned := false
	if bound != "" && !t.method {
		if _, _, i, ok := t.slot(x); ok {
			if t.last(i, x.(*ast.SelectorExpr).X) {
				sub, owned = t.val(x), true
			}
		} else if o, ok := t.owned(x); ok {
			sub, owned = o, true
		}
	}
	if sub == "" {
		sub = amp(t.place(x, false))
	}
	if !any_ && t.null(x) && owned && !strings.HasPrefix(sub, "nn!") {
		sub = "nn!(" + sub + ")"
	} else if !any_ && t.null(x) && !owned {
		sub = "nn!(" + strings.TrimPrefix(sub, "&") + ".as_ref())"
	}
	out := "match " + sub + " {\n"
	hasDef := false
	for _, c := range s.Body.List {
		c := c.(*ast.CaseClause)
		o := t.w.info.Implicits[c]
		if o != nil && !owned {
			t.refs[o] = true
		}
		if o != nil && t.m.nullable[o] {
			delete(t.m.nullable, o)
		}
		used := o != nil && len(t.uses[o]) > 0
		var pats []string
		for _, e := range c.List {
			if t.isNil(e) {
				if any_ {
					pats = append(pats, "Val::None")
				} else {
					t.fail(e, "case nil")
				}
				continue
			}
			ty := t.typeOf(e)
			v := "_"
			if used {
				v = bound
				if owned {
					v = "mut " + v
				}
			}
			if any_ {
				pats = append(pats, "Val::"+t.m.val(ty)+"("+v+")")
				if e, ok := deref(ty); ok && isStruct(e) {
					if n := named(e); t.m.isExpr(n) && t.m.made[n.Obj().Name()] {
						pats = append(pats, "Val::Expr(Expr::"+variant(n)+"("+v+"))")
					} else if t.m.isStmt(n) && t.m.made[n.Obj().Name()] {
						pats = append(pats, "Val::Stmt(Stmt::"+variant(n)+"("+v+"))")
					}
				}
				continue
			}
			et := t.m.rs(t.typeOf(x), false)
			if isIface(ty) {
				if nameOf(ty) == "ValueExpr" {
					pats = append(pats, et+"::Value("+v+")")
					continue
				}
				t.fail(e, "case of interface %s", ty)
				continue
			}
			n := named(indirect(ty))
			if !t.m.made[n.Obj().Name()] {
				continue
			}
			in := false
			if nameOf(t.typeOf(x)) == "" {
				in = true
			} else {
				for _, im := range t.m.implementers(t.typeOf(x)) {
					in = in || im.Obj() == n.Obj()
				}
			}
			if in {
				pats = append(pats, et+"::"+variant(n)+"("+v+")")
			}
		}
		body := t.block(c.Body)
		if c.List == nil {
			hasDef = true
			out += "_ => {\n" + body + "}\n"
			continue
		}
		if len(pats) == 0 {
			continue
		}
		if used && len(pats) > 1 {
			for _, p := range pats {
				out += p + " => {\n" + body + "}\n"
			}
			continue
		}
		out += strings.Join(pats, " | ") + " => {\n" + body + "}\n"
	}
	if !hasDef {
		out += "_ => {}\n"
	}
	return out + "}\n"
}
