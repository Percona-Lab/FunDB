package main

import (
	"fmt"
	"go/ast"
	"go/token"
	"go/types"
	"strings"
)

// plainFuncs are functions written by hand in Rust that take strings as bytes and give owned values.
var plainFuncs = map[string]string{
	"strings.ToLower": "to_lower", "strings.ToUpper": "to_upper", "strings.HasPrefix": "has_prefix", "strings.TrimPrefix": "trim_prefix",
	"strings.TrimRight": "trim_right", "strings.EqualFold": "equal_fold", "strings.TrimSpace": "trim_space", "strings.ReplaceAll": "replace_all",
	"isInTokenMap": "is_in_token_map", "isInCorrectIdentifierName": "is_incorrect_identifier_name",
	"duration.ParseDuration": "parse_duration", "time.ParseDuration": "parse_go_duration",
	"charset.GetCharsetInfo": "charset::supported_name", "charset.GetCollationByName": "charset::collation_by_name",
	"charset.GetDefaultCollation": "charset::default_collation", "charset.GetDefaultCollationLegacy": "charset::default_collation_legacy", "strings.Contains": "contains", "RedactURL": "redact_url", "isEmbeddingAPIKeySysVar": "is_embedding_api_key_sys_var",
	"ast.GetFullTextParserTypeBySQLName": "full_text_parser_type", "getMaskingPolicyRestrictOp": "masking_policy_restrict_op",
}

// args gives arguments for format_go.
func (t *trans) args(es []ast.Expr) string {
	var out []string
	for _, e := range es {
		ty := t.typeOf(e)
		switch {
		case types.ExprString(e) == "err":
			out = append(out, "Arg::S(err.message())")
		case isString(ty) || t.w.info.Types[e].Value != nil && isString(ty):
			out = append(out, "Arg::S(bytes("+t.strref(e)+"))")
		case t.m.isEnum(ty):
			out = append(out, "Arg::I("+t.val(e)+" as i64)")
		case isInt(ty):
			if b := basicOf(ty); b.Info()&types.IsUnsigned != 0 {
				out = append(out, "Arg::U(("+t.val(e)+") as u64)")
			} else {
				out = append(out, "Arg::I(("+t.val(e)+") as i64)")
			}
		case isBool(ty):
			out = append(out, "Arg::S(if "+t.val(e)+" { b\"true\" } else { b\"false\" })")
		case strings.HasSuffix(types.ExprString(e), ".GetValue()"):
			out = append(out, "Arg::S(display_value("+t.base(e.(*ast.CallExpr).Fun.(*ast.SelectorExpr).X, false)+".value()).as_bytes())")
		case isIface(ty) && !isAny(ty):
			out = append(out, "Arg::S(b\"node\")")
		default:
			if b := basicOf(ty); b != nil && b.Kind() == types.Float64 {
				out = append(out, "Arg::V("+t.val(e)+")")
				continue
			}
			t.fail(e, "argument %s of type %s", types.ExprString(e), ty)
		}
	}
	return strings.Join(out, ", ")
}

func (t *trans) strs(es []ast.Expr) string {
	var out []string
	for _, e := range es {
		out = append(out, t.strref(e))
	}
	return strings.Join(out, ", ")
}

func (t *trans) call(c *ast.CallExpr) string {
	name := types.ExprString(c.Fun)
	// Conversions.
	if t.w.info.Types[c.Fun].IsType() {
		return t.convert(c)
	}
	if f := plainFuncs[name]; f != "" {
		if name == "strings.TrimSpace" {
			if _, ok := c.Args[0].(*ast.SliceExpr); ok {
				return t.val(c.Args[0]) + ".trim()"
			}
		}
		return f + "(" + t.strs(c.Args) + ")"
	}
	if id, ok := c.Fun.(*ast.Ident); ok {
		switch id.Name {
		case "len":
			return "(" + t.place(c.Args[0], false) + ".len() as i64)"
		case "append":
			el := t.typeOf(c.Args[0]).Underlying().(*types.Slice).Elem()
			x := t.val(c.Args[0])
			if c.Ellipsis != token.NoPos {
				return "extended(" + x + ", " + t.val(c.Args[1]) + ")"
			}
			for _, a := range c.Args[1:] {
				x = "pushed(" + x + ", " + t.elem(a, el) + ")"
			}
			return x
		case "make":
			return "Vec::new()"
		case "isRevokeAllGrant":
			return "is_revoke_all_grant(" + t.place(c.Args[0], false) + ")"
		case "convertToRole", "convertToPriv":
			return snake(id.Name) + "(" + t.val(c.Args[0]) + ")"
		case "getUint64FromNUM":
			return "get_uint64_from_num(" + amp(t.place(c.Args[0], false)) + ")"
		case "getInt64FromNUM":
			return "get_int64_from_num(" + amp(t.place(c.Args[0], false)) + ")"
		}
		switch id.Name {
		case "restoreExprWithBinaryOpParent":
			op := map[string]string{"restoreOpBetween": "BETWEEN", "restoreOpCollate": "COLLATE", "restoreOpMemberOf": "MEMBER_OF"}[types.ExprString(c.Args[2])]
			if op == "" {
				op = t.val(c.Args[2]) + " as u8"
			}
			side := map[string]string{"binaryOpLeftSide": "Left", "binaryOpRightSide": "Right"}[types.ExprString(c.Args[3])]
			return "restore_under(ctx, " + t.ref(c.Args[1]) + ", " + op + ", Side::" + side + ")"
		case "restoreExprWithUnaryOpParent":
			return "restore_expr_with_unary_op_parent(ctx, " + t.ref(c.Args[1]) + ")"
		case "restoreBinaryOpWithSpacesAround":
			return "restore_op(ctx, " + t.val(c.Args[1]) + ")"
		case "canRestoreWithoutParentheses":
			return "can_restore_without_parentheses(ctx, " + t.ref(c.Args[1]) + ")"
		case "restoreReturningFields", "restoreTables":
			if len(c.Args) == 2 {
				return snake(id.Name) + "(ctx, " + t.ref(c.Args[1]) + ")"
			}
		case "restoreMaskingPolicyRestrictOn":
			return "restore_masking_policy_restrict_on(ctx, " + t.val(c.Args[1]) + ", " + t.val(c.Args[2]) + ")"
		case "restoreWithResetParentContext":
			old := t.ret
			t.ret = "error"
			b := t.block(c.Args[1].(*ast.FuncLit).Body.List)
			t.ret = old
			return "restore_with_reset_parent_context(ctx, |ctx| {\n" + strings.TrimSuffix(b, "return Ok(());\n") + "Ok(())\n})"
		case "restorePlacementStmtInSpecialComment":
			return "restore_stmt_in_special_comment(ctx, \"placement\", |ctx| self.restore(ctx))"
		case "restoreStmtInSpecialComment":
			return "restore_stmt_in_special_comment(ctx, " + t.strref(c.Args[2]) + ", |ctx| self.restore(ctx))"
		case "tableOptionsWithRestoreTTLFlag":
			return "table_options_with_restore_ttl_flag(ctx.flags, " + t.ref(c.Args[1]) + ")"
		case "PriorityValueToName":
			return "priority_value_to_name(" + t.val(c.Args[0]) + ")"
		}
		if o := t.obj(id); o != nil && len(c.Args) == 0 {
			if _, ok := o.Type().(*types.Signature); ok && o.Parent() != o.Pkg().Scope() {
				return t.name(id) + "(ctx)"
			}
		}
		return t.fail(c, "function %s", name)
	}
	sel, ok := c.Fun.(*ast.SelectorExpr)
	if !ok {
		return t.fail(c, "call %s", name)
	}
	recv := types.ExprString(sel.X)
	m := sel.Sel.Name
	switch {
	case recv == "yylex" && m == "AppendError":
		e := "let e = " + t.errorOf(c.Args[0]) + ";\np.append_error(e)"
		return e
	case recv == "yylex" && m == "AppendWarn":
		return "let e = " + t.errorOf(c.Args[0]) + ";\np.append_warn(e)"
	case recv == "yylex" && m == "Errorf":
		return t.errorOf(c)
	case recv == "parser":
		switch m {
		case "startOffset", "endOffset":
			u := c.Args[0].(*ast.UnaryExpr).X
			i, ok := t.m.slotIndex(t.rule, u)
			if !ok {
				return t.fail(c, "offset")
			}
			return "p." + snake(m) + "(" + at(i) + ")"
		case "setNodeText":
			return t.setText(c)
		case "setLastSelectFieldText":
			return "let end = " + t.num(c.Args[1]) + ";\np.set_last_select_field_text(&mut " + t.place(c.Args[0], true) + ", end)?"
		case "lastErrorAsWarn":
			return "p.last_error_as_warn()"
		}
	case strings.HasPrefix(name, "parser.lexer.") && strings.HasSuffix(name, "Mode"):
		return "p.sql_mode()." + snake(m) + "()"
	case strings.HasPrefix(recv, "Err") || strings.HasPrefix(recv, "ast.Err"):
		return t.errorOf(c)
	}
	switch name {
	case "ast.NewCIStr":
		a := c.Args[0]
		if t.w.info.Types[a].Value != nil {
			return "CiStr::from_static(" + t.constant(a) + ")"
		}
		if b, f, i, ok := t.slot(a); ok && f == "ident" && t.last(i, a.(*ast.SelectorExpr).X) {
			return "p.ci(" + b + ")?"
		}
		return "CiStr::new(" + t.val(a) + ")"
	case "ast.NewValueExpr":
		v := ""
		if isAny(t.typeOf(c.Args[0])) || t.isNil(c.Args[0]) {
			v = t.toVal(c.Args[0])
		} else {
			v = t.toVal(c.Args[0])
		}
		cs, co := types.ExprString(c.Args[1]), types.ExprString(c.Args[2])
		if cs == "parser.charset" && co == "parser.collation" {
			return "{\nlet v = " + v + ";\np.value_expr(v)?\n}"
		}
		return "{\nlet v = " + v + ";\nvalue_expr_with(v, " + t.strOrParser(c.Args[1]) + ", " + t.strOrParser(c.Args[2]) + ")?\n}"
	case "ast.NewParamMarkerExpr":
		return "ParamMarkerExpr::new(" + t.num(c.Args[0]) + ")"
	case "types.NewFieldType":
		return "P::new(FieldType::new(" + t.num(c.Args[0]) + "))"
	case "strings.Join":
		return "join(" + t.place(c.Args[0], false) + ", " + t.strref(c.Args[1]) + ")"
	case "mysql.GetDefaultFieldLengthAndDecimalForCast":
		return "default_length_for_cast(" + t.num(c.Args[0]) + ")"
	case "strconv.Itoa", "strconv.FormatUint", "strconv.FormatInt":
		return "itoa(" + t.num(c.Args[0]) + ")"
	case "fmt.Sprintf":
		return "format_go(" + t.strref(c.Args[0]) + ", &[" + t.args(c.Args[1:]) + "])"
	case "errors.New", "errors.Errorf", "fmt.Errorf", "errors.Trace":
		return t.errValue(c)
	}
	s := t.w.info.Selections[sel]
	if s == nil {
		return t.fail(c, "call %s", name)
	}
	return t.methodCall(c, sel, s)
}

// ref gives a reference to a value.
func (t *trans) ref(e ast.Expr) string {
	s := t.base(e, false)
	if id, ok := unparen(e).(*ast.Ident); ok && t.refs[t.obj(id)] {
		return s
	}
	if strings.HasPrefix(s, "nn!(") && strings.HasSuffix(s, ")") {
		return s
	}
	return "&" + s
}

func (t *trans) strOrParser(e ast.Expr) string {
	switch types.ExprString(e) {
	case "parser.charset":
		return "p.options.charset"
	case "parser.collation":
		return "p.options.collation"
	}
	return t.strref(e)
}

// methodCall translates a call of a method.
func (t *trans) methodCall(c *ast.CallExpr, sel *ast.SelectorExpr, s *types.Selection) string {
	m := sel.Sel.Name
	rt := nameOf(indirect(s.Recv()))
	if m == "SetNoBackslashEscapes" {
		return t.base(sel.X, true) + ".no_backslash_escapes = " + t.val(c.Args[0])
	}
	if isError(s.Recv()) && m == "Error" {
		return t.place(sel.X, false) + ".full()"
	}
	if rt == "ValueExpr" && m == "GetType" {
		return t.base(sel.X, true) + ".field_type_mut()"
	}
	if rt == "ValueExpr" && m == "GetProjectionOffset" {
		return t.base(sel.X, false) + ".projection_offset()"
	}
	if rt == "CiStr" && m == "String" {
		return t.place(sel.X, false) + ".o()"
	}
	if rt == "BinaryLiteral" || rt == "Value" {
		return t.place(sel.X, false) + ".to_bytes()"
	}
	if rt == "RestoreCtx" {
		switch m {
		case "WriteKeyWord", "WriteString", "WriteName", "WritePlain":
			a := t.strref(c.Args[0])
			if strings.HasPrefix(a, "&ctx.") {
				return "let s = " + a[1:] + ".clone();\n" + t.ctx(sel.X) + "." + snake(m) + "(&s)"
			}
			return t.ctx(sel.X) + "." + snake(m) + "(" + a + ")"
		case "WriteKeyWordWithSpecialComments":
			return t.ctx(sel.X) + ".write_key_word_with_special_comments(" + t.strs(c.Args) + ")"
		case "WritePlainf":
			return t.ctx(sel.X) + ".write_plain(&format_go(" + t.strref(c.Args[0]) + ", &[" + t.args(c.Args[1:]) + "]))"
		case "WriteWithSpecialComments":
			f, ok := c.Args[1].(*ast.FuncLit)
			if !ok {
				return "ctx.write_with_special_comments(" + t.strref(c.Args[0]) + ", " + t.name(c.Args[1].(*ast.Ident)) + ")"
			}
			old := t.ret
			t.ret = "error"
			b := t.block(f.Body.List)
			t.ret = old
			return t.ctx(sel.X) + ".write_with_special_comments(" + t.strref(c.Args[0]) + ", |ctx| {\n" + strings.TrimSuffix(b, "return Ok(());\n") + "Ok(())\n})"
		case "IsCTETableName", "RecordCTEName":
			return t.ctx(sel.X) + "." + snake(m) + "(" + t.strref(c.Args[0]) + ")"
		}
	}
	f := s.Obj().(*types.Func)
	mut := strings.HasPrefix(m, "Set") || strings.HasPrefix(m, "Add") || strings.HasPrefix(m, "Del")
	x := t.base(sel.X, mut)
	// The embedded struct that has the method.
	ty := s.Recv()
	idx := s.Index()
	for _, i := range idx[:len(idx)-1] {
		fl := indirect(ty).Underlying().(*types.Struct).Field(i)
		if !bases[fl.Name()] && fl.Name() != "CTERestorer" {
			x += "." + t.m.fieldName(fl)
		}
		ty = fl.Type()
	}
	if t.m.isEnum(indirect(ty)) && strings.HasPrefix(x, "*") {
		x = "(" + x + ")"
	}
	t.m.want(f)
	var args []string
	sig := f.Type().(*types.Signature)
	if sig.Variadic() {
		return t.fail(c, "variadic method %s", m)
	}
	for i, a := range c.Args {
		pt := sig.Params().At(i).Type()
		switch {
		case nameOf(indirect(pt)) == "RestoreCtx":
			args = append(args, t.ctx(a))
		case t.m.isCopy(pt):
			args = append(args, t.as(a, pt, false))
		case isString(pt):
			args = append(args, "bytes("+t.strref(a)+")")
		case mut:
			args = append(args, t.as(a, pt, false))
		default:
			args = append(args, "&"+strings.TrimPrefix(t.place(a, false), "&"))
		}
	}
	if handTypes[nameGo(ty)] && mut {
		for i, a := range c.Args {
			if isString(t.typeOf(a)) {
				args[i] = t.strref(a)
			}
		}
	}
	if isIface(indirect(ty)) && m != "Restore" {
		t.m.wantAll(named(indirect(ty)), m, sig)
	}
	all := strings.Join(args, ", ")
	if mut && strings.Contains(all, x+".") {
		return "let n = " + all + ";\n" + x + "." + methodName(m) + "(n)"
	}
	return x + "." + methodName(m) + "(" + all + ")"
}

// wantAll notes a method that an enum of nodes passes on.
func (m *model) wantAll(i *types.Named, name string, sig *types.Signature) {
	key := i.Obj().Name() + "." + name
	if m.passed[key] != nil {
		return
	}
	m.passed[key] = sig
	for _, x := range m.implementers(i) {
		o, _, _ := types.LookupFieldOrMethod(types.NewPointer(x), true, x.Obj().Pkg(), name)
		if f, ok := o.(*types.Func); ok {
			m.want(f)
		}
	}
}

func nameGo(t types.Type) string {
	if n := named(indirect(t)); n != nil {
		return n.Obj().Name()
	}
	return ""
}

func methodName(m string) string {
	if m == "String" {
		return "as_text"
	}
	if m == "restore" {
		return "restore_inner"
	}
	return snake(m)
}

func (t *trans) ctx(e ast.Expr) string {
	if u, ok := unparen(e).(*ast.UnaryExpr); ok {
		e = u.X
	}
	if id, ok := unparen(e).(*ast.Ident); ok && t.copies[id.Name] {
		return "ctx"
	}
	return types.ExprString(unparen(e))
}

func (t *trans) setText(c *ast.CallExpr) string {
	src := ""
	a := c.Args[1]
	trim := ""
	if x, ok := a.(*ast.CallExpr); ok && types.ExprString(x.Fun) == "strings.TrimSpace" {
		a = x.Args[0]
		trim = ".trim()"
	}
	if _, ok := a.(*ast.SliceExpr); !ok {
		return t.fail(c, "text %s", types.ExprString(a))
	}
	n := c.Args[0]
	if nm := named(indirect(t.typeOf(n))); nameOf(t.typeOf(n)) == "Expr" || isStruct(nm) && !t.m.hasText(nm) {
		// Nothing uses these texts.
		return ""
	}
	src = t.val(a) + trim
	out := "let src = " + src + ";\nlet text = p.text_of(src);\n"
	if isIface(t.typeOf(n)) {
		return out + "if let Some(x) = " + t.base(n, true) + ".text_mut() {\n*x = text;\n}"
	}
	return out + t.base(n, true) + ".text = text"
}

// errorOf gives an Error.
func (t *trans) errorOf(e ast.Expr) string {
	if id, ok := e.(*ast.Ident); ok {
		if id.Name == "err" {
			return "err"
		}
		if t.obj(id) != nil && t.obj(id).Parent() != t.obj(id).Pkg().Scope() {
			return t.name(id)
		}
		return "errs::" + t.errName(e) + ".plain()"
	}
	c, ok := e.(*ast.CallExpr)
	if !ok {
		return t.fail(e, "error %s", types.ExprString(e))
	}
	s, ok := c.Fun.(*ast.SelectorExpr)
	if !ok {
		return t.fail(e, "error %s", types.ExprString(e))
	}
	recv := types.ExprString(s.X)
	switch s.Sel.Name {
	case "Errorf":
		if recv == "yylex" {
			return "p.errorf(" + t.strref(c.Args[0]) + ", &[" + t.args(c.Args[1:]) + "])"
		}
		return "Error::plain(&format_go(" + t.strref(c.Args[0]) + ", &[" + t.args(c.Args[1:]) + "]))"
	case "New":
		return "Error::plain(" + t.strref(c.Args[0]) + ")"
	case "GenWithStackByArgs", "FastGenByArgs", "GenWithStack":
		n := t.errName(s.X)
		if s.Sel.Name == "GenWithStack" {
			return "errs::" + n + ".format(" + t.strref(c.Args[0]) + ", &[" + t.args(c.Args[1:]) + "])"
		}
		return "errs::" + n + ".with(&[" + t.args(c.Args) + "])"
	}
	return t.fail(e, "error %s", types.ExprString(e))
}

func (t *trans) convert(c *ast.CallExpr) string {
	to := t.typeOf(c.Fun)
	a := c.Args[0]
	if t.isNil(a) {
		if _, ok := to.Underlying().(*types.Slice); ok {
			return "Vec::new()"
		}
		return "None"
	}
	from := t.typeOf(a)
	if flagTypes[nameGo(to)] {
		return rustTypeName(named(to).Obj()) + "((" + t.num(a) + ") as u64)"
	}
	if isString(to) && isInt(from) {
		return "char_str(" + t.num(a) + ")"
	}
	if isString(to) && !t.m.isEnum(to) {
		if t.m.isEnum(from) {
			return "Str::from_static(" + t.place(a, false) + ".as_str())"
		}
		return t.val(a)
	}
	if isInt(to) && isInt(from) {
		x := t.num(a)
		if t.m.isEnum(to) {
			if numbered[nameGo(to)] {
				return t.m.rs(to, false) + "::from_number((" + x + ") as i64)"
			}
			return t.fail(c, "number to enum %s", to)
		}
		if strings.ContainsAny(x, " ") && !strings.HasPrefix(x, "(") || strings.HasPrefix(x, "*") {
			x = "(" + x + ")"
		}
		return "(" + x + " as " + t.m.rs(to, false) + ")"
	}
	if types.Identical(to.Underlying(), from.Underlying()) {
		return t.val(a)
	}
	return t.fail(c, "conversion %s to %s", from, to)
}

// want notes that a method of the syntax tree is needed.
func (m *model) want(f *types.Func) {
	if m.wanted[f] || m.w.funcs[f] == nil {
		return
	}
	r := f.Type().(*types.Signature).Recv()
	if r == nil || handTypes[nameGo(r.Type())] || nameGo(r.Type()) == "Op" {
		return
	}
	m.wanted[f] = true
	m.methods = append(m.methods, f)
}

// isStatic tells whether a function gives only constant strings.
func (m *model) isStatic(f *types.Func) bool {
	d := m.w.funcs[f]
	ok := true
	ast.Inspect(d.Body, func(n ast.Node) bool {
		if r, is := n.(*ast.ReturnStmt); is {
			for _, e := range r.Results {
				if m.w.info.Types[e].Value == nil {
					if c, is := e.(*ast.CallExpr); is {
						if s, is := c.Fun.(*ast.SelectorExpr); is {
							if g, is := m.w.info.Uses[s.Sel].(*types.Func); is && g != f && m.w.funcs[g] != nil && m.isStatic(g) {
								continue
							}
						}
					}
					ok = false
				}
			}
		}
		return true
	})
	return ok
}

// emitMethod translates a method of the syntax tree.
func (m *model) emitMethod(f *types.Func, over map[string]string) (string, []string) {
	d := m.w.funcs[f]
	sig := f.Type().(*types.Signature)
	rt := nameGo(sig.Recv().Type())
	if bases[named(indirect(sig.Recv().Type())).Obj().Name()] {
		return "", nil
	}
	if o := over[rt+"."+f.Name()]; o != "" {
		return "impl " + rustTypeName(named(indirect(sig.Recv().Type())).Obj()) + " {\n" + o + "}\n\n", nil
	}
	if over[rt+"."+f.Name()+" skip"] != "" {
		return "", nil
	}
	t := m.newTrans(-1, d.Body.List)
	t.method = true
	if len(d.Recv.List[0].Names) > 0 {
		t.self = m.w.info.Defs[d.Recv.List[0].Names[0]]
	}
	self := "&self"
	if m.isCopy(indirect(sig.Recv().Type())) {
		self = "self"
	}
	mut := strings.HasPrefix(f.Name(), "Set")
	if mut {
		self = "&mut self"
	}
	var ps []string
	for i := 0; i < sig.Params().Len(); i++ {
		p := sig.Params().At(i)
		n := snake(p.Name())
		if n == "_" || n == "" {
			n = "_"
		}
		switch {
		case nameOf(indirect(p.Type())) == "RestoreCtx":
			ps = append(ps, n+": &mut RestoreCtx")
		case m.isCopy(p.Type()):
			ps = append(ps, n+": "+m.rs(p.Type(), false))
		case isString(p.Type()):
			t.refs[p] = true
			ps = append(ps, n+": &[u8]")
		case mut:
			ps = append(ps, n+": "+m.rs(p.Type(), false))
		default:
			t.refs[p] = true
			ps = append(ps, n+": &"+m.rs(indirect(p.Type()), false))
		}
	}
	ret := ""
	switch sig.Results().Len() {
	case 0:
	case 1:
		r := sig.Results().At(0).Type()
		switch {
		case isError(r):
			t.ret, ret = "error", " -> Result<(), Error>"
		case isString(r) && m.isStatic(f):
			t.ret, ret = "static", " -> &'static str"
		default:
			ret = " -> " + m.rs(r, m.funcNil[f])
		}
	default:
		return "", []string{fmt.Sprintf("%s.%s: %d results", rt, f.Name(), sig.Results().Len())}
	}
	body := t.block(d.Body.List)
	if t.ret == "static" && !strings.HasSuffix(strings.TrimSpace(body), "}") == false {
		body += "#[allow(unreachable_code)]\n\"\"\n"
	}
	if t.ret == "error" {
		body = strings.TrimSuffix(body, "return Ok(());\n") + "Ok(())\n"
		if t.ctes || t.braces {
			body = "let names = ctx.cte_names.len();\nlet r = (|ctx: &mut RestoreCtx| -> Result<(), Error> {\n" + body + "})(ctx);\n"
			if t.ctes {
				body += "ctx.cte_names.truncate(names);\n"
			}
			if t.braces {
				body += "if self.is_in_braces {\nctx.write_plain(\")\");\n}\n"
			}
			body += "r\n"
		}
	}
	return fmt.Sprintf("impl %s {\n    pub fn %s(%s)%s {\n%s}\n}\n\n", rustTypeName(named(indirect(sig.Recv().Type())).Obj()), methodName(f.Name()), strings.Join(append([]string{self}, ps...), ", "), ret, body), t.bad
}

func (t *trans) errName(e ast.Expr) string {
	id, ok := e.(*ast.Ident)
	if s, sel := e.(*ast.SelectorExpr); sel {
		id, ok = s.Sel, true
	}
	if !ok {
		return t.fail(e, "error %s", types.ExprString(e))
	}
	return errName(t.w.info.Uses[id].Pkg().Path(), id.Name)
}
