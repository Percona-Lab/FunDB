package main

import (
	"fmt"
	"go/ast"
	"go/constant"
	"go/token"
	"go/types"
	"path/filepath"
	"strconv"
	"strings"
)

// trans translates one function body to Rust.
type trans struct {
	m      *model
	w      *world
	rule   int
	method bool // a method with &self: values are borrowed
	self   types.Object
	ret    string
	parent map[ast.Node]ast.Node
	uses   map[any][]ast.Node
	refs   map[types.Object]bool
	typ    map[types.Object]string // locals that are options of references
	bad    []string
	tmp    int
	keep   bool
	ctes   bool                  // names of CTEs are forgotten at the end
	braces bool                  // a parenthesis is written at the end
	copies map[string]bool       // copies of the context: they are the context itself, with flags put back
	sw     int                   // number of labels
	result map[types.Object]bool // errors that are a Result in Rust
	flags  bool                  // flags are put back at the end
}

func (m *model) newTrans(rule int, body []ast.Stmt) *trans {
	t := &trans{m: m, w: m.w, rule: rule, parent: map[ast.Node]ast.Node{}, uses: map[any][]ast.Node{}, refs: map[types.Object]bool{}, typ: map[types.Object]string{}, copies: map[string]bool{}, result: map[types.Object]bool{}}
	root := &ast.BlockStmt{List: body}
	var stack []ast.Node
	ast.Inspect(root, func(n ast.Node) bool {
		if n == nil {
			stack = stack[:len(stack)-1]
			return true
		}
		if len(stack) > 0 {
			t.parent[n] = stack[len(stack)-1]
		}
		stack = append(stack, n)
		if id, ok := n.(*ast.Ident); ok {
			if o := t.w.info.Uses[id]; o != nil {
				t.uses[o] = append(t.uses[o], n)
			}
		}
		if rule >= 0 {
			if e, ok := n.(ast.Expr); ok {
				if i, ok := m.slotIndex(rule, e); ok {
					t.uses[i] = append(t.uses[i], n)
				}
			}
		}
		return true
	})
	return t
}

func (t *trans) fail(n ast.Node, f string, a ...any) string {
	s := fmt.Sprintf(f, a...)
	t.bad = append(t.bad, t.w.at(n)+": "+s)
	return "todo!()"
}

func (t *trans) path(n ast.Node) (out []ast.Node) {
	for ; n != nil; n = t.parent[n] {
		out = append(out, n)
	}
	return out
}

// last tells whether nothing uses key after n.
func (t *trans) last(key any, n ast.Node) bool {
	pn := t.path(n)
	in := map[ast.Node]int{}
	for i, x := range pn {
		in[x] = i
	}
	var decl ast.Node
	if o, ok := key.(types.Object); ok {
		// The loop that declares the variable does not use it again.
		for _, x := range pn {
			if x.Pos() <= o.Pos() && o.Pos() < x.End() {
				decl = x
				break
			}
		}
	}
	for _, x := range pn {
		if x == decl {
			if _, ok := x.(*ast.RangeStmt); !ok {
				break
			}
			break
		}
		switch x.(type) {
		case *ast.ForStmt, *ast.RangeStmt:
			if r, ok := x.(*ast.RangeStmt); ok && n.End() <= r.Body.Pos() {
				continue
			}
			return false
		}
	}
	for _, u := range t.uses[key] {
		if u.Pos() <= n.Pos() {
			continue
		}
		pu := t.path(u)
		var child, other, lca ast.Node
		for i, x := range pu {
			if j, ok := in[x]; ok {
				lca = x
				if i > 0 {
					other = pu[i-1]
				}
				if j > 0 {
					child = pn[j-1]
				}
				break
			}
		}
		if s, ok := lca.(*ast.IfStmt); ok && (child == s.Body && other == s.Else || child == s.Else && other == s.Body) {
			continue
		}
		if _, ok := child.(*ast.CaseClause); ok && child != other {
			if _, ok := other.(*ast.CaseClause); ok {
				continue
			}
		}
		// A block that ends with return before the other use.
		ends := false
		for _, x := range pn {
			if x == lca {
				break
			}
			if b, ok := x.(*ast.BlockStmt); ok && len(b.List) > 0 {
				if _, ok := b.List[len(b.List)-1].(*ast.ReturnStmt); ok {
					ends = true
				}
			}
			if b, ok := x.(*ast.CaseClause); ok && len(b.Body) > 0 {
				if _, ok := b.Body[len(b.Body)-1].(*ast.ReturnStmt); ok {
					ends = true
				}
			}
			if _, ok := x.(*ast.ReturnStmt); ok {
				ends = true
			}
		}
		if ends {
			continue
		}
		return false
	}
	return true
}

func (t *trans) typeOf(e ast.Expr) types.Type {
	if tv, ok := t.w.info.Types[e]; ok && tv.Type != nil {
		return tv.Type
	}
	if id, ok := e.(*ast.Ident); ok {
		if o := t.obj(id); o != nil {
			return o.Type()
		}
	}
	return types.Typ[types.Invalid]
}

func (t *trans) obj(id *ast.Ident) types.Object {
	if o := t.w.info.Uses[id]; o != nil {
		return o
	}
	return t.w.info.Defs[id]
}

func (t *trans) isNil(e ast.Expr) bool { return t.w.info.Types[e].IsNil() }
func (t *trans) null(e ast.Expr) bool  { return t.m.null(t.rule, e) }

func (m *model) isCopy(ty types.Type) bool {
	if isString(ty) {
		return m.isEnum(ty)
	}
	if basicOf(ty) != nil {
		return true
	}
	if e, ok := deref(ty); ok && !isStruct(e) {
		return m.isCopy(e)
	}
	if nameOf(ty) == "AutoRandomOption" {
		return false
	}
	return false
}

func unparen(e ast.Expr) ast.Expr {
	for {
		p, ok := e.(*ast.ParenExpr)
		if !ok {
			return e
		}
		e = p.X
	}
}

// slot gives the place of a semantic value.
func (t *trans) slot(e ast.Expr) (string, string, int, bool) {
	s, ok := e.(*ast.SelectorExpr)
	if !ok || t.rule < 0 {
		return "", "", 0, false
	}
	i, ok := t.m.slotIndex(t.rule, s.X)
	if !ok {
		return "", "", 0, false
	}
	return at(i), s.Sel.Name, i, true
}

func at(i int) string {
	if i == 0 {
		return "b"
	}
	return fmt.Sprintf("b + %d", i)
}

func (t *trans) lit(v constant.Value) string { return rustString(constant.StringVal(v)) }

func rustString(s string) string {
	var b strings.Builder
	b.WriteByte('"')
	for _, r := range s {
		switch r {
		case '"', '\\':
			b.WriteByte('\\')
			b.WriteRune(r)
		case '\n':
			b.WriteString("\\n")
		case '\r':
			b.WriteString("\\r")
		case '\t':
			b.WriteString("\\t")
		case 0:
			b.WriteString("\\0")
		default:
			b.WriteRune(r)
		}
	}
	return b.String() + `"`
}

// constant gives the Rust form of a constant, or "".
func (t *trans) constant(e ast.Expr) string {
	tv := t.w.info.Types[e]
	if tv.Value == nil {
		return ""
	}
	ty := tv.Type
	if t.m.isEnum(ty) {
		n := named(ty)
		t.m.need(ty)
		vs := t.m.variantsOf(n)
		for _, c := range t.m.consts(n) {
			if constant.Compare(c.Val(), token.EQL, tv.Value) {
				if id, ok := unparen(e).(*ast.SelectorExpr); ok && vs[id.Sel.Name] != "" {
					return rustTypeName(n.Obj()) + "::" + vs[id.Sel.Name]
				}
				return rustTypeName(n.Obj()) + "::" + vs[c.Name()]
			}
		}
		if v := tv.Value.ExactString(); v == "0" || v == `""` {
			return rustTypeName(n.Obj()) + "::Unset"
		}
		return t.fail(e, "constant without a name")
	}
	if n := named(ty); n != nil && flagTypes[n.Obj().Name()] {
		if s, ok := unparen(e).(*ast.SelectorExpr); ok {
			return rustTypeName(n.Obj()) + "::" + t.m.flagName(n, s.Sel.Name)
		}
		return rustTypeName(n.Obj()) + "(" + tv.Value.ExactString() + ")"
	}
	switch tv.Value.Kind() {
	case constant.Bool:
		return tv.Value.ExactString()
	case constant.String:
		return t.lit(tv.Value)
	case constant.Int:
		if s, ok := unparen(e).(*ast.SelectorExpr); ok {
			if x, ok := s.X.(*ast.Ident); ok && x.Name == "mysql" {
				if c := t.m.mysqlConst(s.Sel.Name); c != "" {
					return c
				}
			}
		}
		if b, ok := unparen(e).(*ast.BasicLit); ok && b.Kind == token.CHAR && isByteLit(b.Value) {
			return "b" + b.Value
		}
		return tv.Value.ExactString()
	}
	return t.fail(e, "constant %s", tv.Value)
}

func isByteLit(s string) bool { return len(s) == 3 || s[1] == '\\' }

func (m *model) mysqlConst(name string) string {
	if strings.HasPrefix(name, "Type") || strings.HasSuffix(name, "Flag") {
		return "mysql::" + strings.ToUpper(snake(name))
	}
	if strings.HasPrefix(name, "Mode") {
		return "mysql::" + strings.ToUpper(snake(name))
	}
	return ""
}

// parserFields are parts of the running parser.
var parserFields = map[string]string{
	"parser.yylval.offset": "(p.look as i64)", "parser.yyVAL.offset": "(p.begin as i64)", "parser.src": "p.src",
	"parser.explicitCharset": "p.explicit_charset", "parser.strictDoubleFieldType": "p.options.strict_double_field_type",
	"parser.enableMariaDB": "p.options.enable_maria_db", "parser.enableUnsupportedMySQLSyntax": "p.options.enable_unsupported_mysql_syntax",
	"parser.charset": "p.options.charset", "parser.collation": "p.options.collation",
}

// place gives an expression that names a value without moving it.
func (t *trans) place(e ast.Expr, mut bool) string {
	e = unparen(e)
	if c := t.constant(e); c != "" {
		return c
	}
	if b, f, _, ok := t.slot(e); ok {
		ref := "peek"
		if mut {
			ref = "peek_mut"
		}
		switch f {
		case "ident":
			return "p.ident_ref(" + b + ")?"
		case "expr":
			return "p." + ref + "::<Expr>(" + b + ")?"
		case "statement":
			return "p." + ref + "::<Stmt>(" + b + ")?"
		case "offset":
			return "p.start_offset(" + b + ")"
		}
		if mut {
			return "p.st[" + b + "]"
		}
		return "p.raw(" + b + ")"
	}
	switch e := e.(type) {
	case *ast.Ident:
		o := t.obj(e)
		if o == t.self && o != nil {
			return "self"
		}
		return t.name(e)
	case *ast.SelectorExpr:
		if s := parserFields[types.ExprString(e)]; s != "" && t.rule >= 0 {
			return s
		}
		sel := t.w.info.Selections[e]
		if sel == nil {
			return t.fail(e, "selector %s", types.ExprString(e))
		}
		if nameOf(indirect(sel.Recv())) == "CiStr" {
			return t.place(e.X, false) + "." + strings.ToLower(e.Sel.Name) + "()"
		}
		return t.base(e.X, mut) + t.fieldPath(sel)
	case *ast.IndexExpr:
		x := t.typeOf(e.X)
		if isString(x) {
			return "byte_at(" + t.strref(e.X) + ", " + t.num(e.Index) + ")"
		}
		if types.ExprString(e.X) == "AnalyzeOptionString" {
			return "analyze_option_name(" + t.val(e.Index) + ")"
		}
		amp := "&"
		f := "item"
		if mut {
			amp, f = "&mut ", "item_mut"
		}
		if bin, ok := e.Index.(*ast.BinaryExpr); ok && bin.Op == token.SUB && types.ExprString(bin.Y) == "1" && types.ExprString(bin.X) == "len("+types.ExprString(e.X)+")" {
			if mut {
				return "nn!(" + t.place(e.X, mut) + ".last_mut())"
			}
			return "nn!(" + t.place(e.X, mut) + ".last())"
		}
		return "nn!(" + f + "(" + amp + t.place(e.X, mut) + ", " + t.num(e.Index) + "))"
	case *ast.TypeAssertExpr:
		to := t.typeOf(e.Type)
		if b, _, _, ok := t.slot(e.X); ok {
			ref := "peek"
			if mut {
				ref = "peek_mut"
			}
			if t.null(e) {
				return "p." + ref + "_opt::<" + t.m.rs(to, false) + ">(" + b + ")?"
			}
			return "p." + ref + "::<" + t.m.rs(to, false) + ">(" + b + ")?"
		}
		if isAny(t.typeOf(e.X)) {
			if t.m.isCopy(to) {
				return "*nn!(" + turbo(t.m.rs(to, false)) + "::peek(" + amp(t.place(e.X, false)) + "))"
			}
			return "nn!(" + turbo(t.m.rs(to, false)) + "::peek(" + amp(t.place(e.X, false)) + "))"
		}
		ref := "pick"
		if mut {
			ref = "pick_mut"
		}
		return "nn!(" + t.base(e.X, mut) + "." + ref + "::<" + t.m.rs(to, false) + ">())"
	case *ast.StarExpr:
		if id, ok := e.X.(*ast.Ident); ok && t.self != nil && t.obj(id) == t.self {
			return "self"
		}
		if ty, ok := deref(t.typeOf(e.X)); ok && !isStruct(ty) {
			return "nn!(" + t.place(e.X, mut) + ".as_ref())"
		}
		return t.base(e.X, mut)
	case *ast.CallExpr:
		return t.call(e)
	case *ast.UnaryExpr:
		if e.Op == token.AND {
			return t.place(e.X, mut)
		}
	}
	return "(" + t.val(e) + ")"
}

func indirect(ty types.Type) types.Type {
	if e, ok := deref(ty); ok {
		return e
	}
	return ty
}

func (t *trans) name(id *ast.Ident) string {
	if t.copies[id.Name] {
		return "ctx"
	}
	if id.Name == "self" || id.Name == "yy" || id.Name == "b" || id.Name == "p" {
		return id.Name + "_"
	}
	return snake(id.Name)
}

// fieldPath is the path of a selection through embedded structs.
func (t *trans) fieldPath(sel *types.Selection) string {
	ty := sel.Recv()
	out := ""
	for _, i := range sel.Index() {
		f := indirect(ty).Underlying().(*types.Struct).Field(i)
		if !bases[f.Name()] {
			out += "." + t.m.fieldName(f)
		}
		ty = f.Type()
	}
	return out
}

// base is place for reaching a field: a pointer that may be nil is looked through.
func (t *trans) base(e ast.Expr, mut bool) string {
	s := t.place(e, mut)
	if canNil(t.typeOf(e)) && t.null(e) {
		if o, ok := unparen(e).(*ast.Ident); ok && t.typ[t.obj(o)] == "optref" {
			return "nn!(" + s + ")"
		}
		if mut {
			return "nn!(" + s + ".as_mut())"
		}
		return "nn!(" + s + ".as_ref())"
	}
	return s
}

// strref gives something that can be seen as bytes.
func (t *trans) strref(e ast.Expr) string {
	if x, ok := e.(*ast.IndexExpr); ok && types.ExprString(x.X) == "mysql.Priority2Str" {
		return "priority_name(" + t.val(x.Index) + ")"
	}
	e = unparen(e)
	if t.w.info.Types[e].Value != nil {
		return t.constant(e)
	}
	if isError(t.typeOf(e)) {
		return "&" + t.place(e, false)
	}
	if t.m.isEnum(t.typeOf(e)) {
		return t.place(e, false) + ".as_str()"
	}
	s := t.place(e, false)
	if strings.HasPrefix(s, "p.ident_ref(") || strings.HasPrefix(s, "nn!(") && strings.HasSuffix(s, ".as_ref())") || strings.HasPrefix(s, "p.peek") && strings.HasSuffix(s, "?") || strings.HasSuffix(s, ".o()") || strings.HasSuffix(s, ".l()") || strings.HasPrefix(s, "&") {
		return s
	}
	if id, ok := e.(*ast.Ident); ok && t.refs[t.obj(id)] {
		return s
	}
	return "&" + s
}

func (t *trans) num(e ast.Expr) string {
	e = unparen(e)
	if c := t.constant(e); c != "" {
		return c
	}
	if c, ok := e.(*ast.CallExpr); ok {
		if id, ok := c.Fun.(*ast.Ident); ok && id.Name == "len" {
			return t.place(c.Args[0], false) + ".len() as i64"
		}
	}
	return t.val(e)
}

// val gives an owned value of the type of e. A value that may be nil is an Option.
func (t *trans) val(e ast.Expr) string {
	e = unparen(e)
	ty := t.typeOf(e)
	if t.isNil(e) {
		return "None"
	}
	if c := t.constant(e); c != "" {
		if isString(ty) && !t.m.isEnum(ty) {
			if c == `""` {
				return "Str::new()"
			}
			return "Str::from_static(" + c + ")"
		}
		if isInt(ty) && types.TypeString(ty, nil) == "byte" && !strings.HasPrefix(c, "b") && !strings.HasPrefix(c, "mysql") {
			return c + "u8"
		}
		return c
	}
	if b, f, i, ok := t.slot(e); ok {
		last := t.last(i, e.(*ast.SelectorExpr).X)
		switch f {
		case "ident":
			if last {
				return "p.ident(" + b + ")?"
			}
			return "Str::new_from(p.ident_ref(" + b + ")?)"
		case "item":
			if last {
				return "p.take(" + b + ")"
			}
			return "p.raw(" + b + ").clone()"
		}
		r := map[string]string{"expr": "Expr", "statement": "Stmt"}[f]
		if r == "" {
			return t.place(e, false)
		}
		switch {
		case t.null(e) && last:
			return "p.get_opt::<" + r + ">(" + b + ")?"
		case t.null(e):
			return "p.peek_opt::<" + r + ">(" + b + ")?.cloned()"
		case last:
			return "p.get::<" + r + ">(" + b + ")?"
		}
		return "p.peek::<" + r + ">(" + b + ")?.clone()"
	}
	switch e := e.(type) {
	case *ast.Ident:
		o := t.obj(e)
		s := t.place(e, false)
		if t.m.isCopy(ty) {
			return s
		}
		if t.refs[o] {
			if t.typ[o] == "optref" {
				return s + ".cloned()"
			}
			if isString(ty) {
				return "Str::new_from(" + s + ")"
			}
			return s + ".clone()"
		}
		if t.last(o, e) {
			return s
		}
		return s + ".clone()"
	case *ast.SelectorExpr:
		if s := parserFields[types.ExprString(e)]; s != "" && t.rule >= 0 {
			if isString(ty) && s != "p.src" {
				return "Str::new_from(" + s + ")"
			}
			return s
		}
		if t.w.info.Selections[e] == nil {
			return t.fail(e, "value of %s", types.ExprString(e))
		}
		if nameOf(indirect(t.typeOf(e.X))) == "CiStr" {
			return "Str::new_from(" + t.place(e, false) + ")"
		}
		if t.m.isCopy(ty) {
			return t.place(e, false)
		}
		path := t.fieldPath(t.w.info.Selections[e])
		if s, ok := t.owned(e.X); ok {
			return s + path
		}
		return t.place(e, false) + ".clone()"
	case *ast.StarExpr:
		if id, ok := e.X.(*ast.Ident); ok && t.self != nil && t.obj(id) == t.self {
			return "self"
		}
		if s, ok := t.owned(e.X); ok {
			return s
		}
		if x, ok := deref(t.typeOf(e.X)); ok && isStruct(x) {
			return "(*" + t.base(e.X, false) + ").clone()"
		}
		return "nn!(" + t.place(e.X, false) + ".clone())"
	case *ast.IndexExpr:
		if types.ExprString(e.X) == "mysql.Priority2Str" {
			return "priority_name(" + t.val(e.Index) + ")"
		}
		s := t.place(e, false)
		if t.m.isCopy(ty) {
			if isString(t.typeOf(e.X)) {
				return s
			}
			return "*" + s
		}
		return s + ".clone()"
	case *ast.UnaryExpr:
		switch e.Op {
		case token.NOT:
			return "!" + t.cond(e.X)
		case token.SUB:
			return "-" + t.num(e.X)
		case token.AND:
			if c, ok := e.X.(*ast.CompositeLit); ok {
				return "P::new(" + t.composite(c) + ")"
			}
			x := t.val(e.X)
			if isStruct(t.typeOf(e.X)) {
				return "P::new(" + x + ")"
			}
			return "Some(" + x + ")"
		}
	case *ast.CompositeLit:
		return t.composite(e)
	case *ast.BinaryExpr:
		switch e.Op {
		case token.LAND, token.LOR, token.EQL, token.NEQ, token.LSS, token.LEQ, token.GTR, token.GEQ:
			return t.cond(e)
		case token.ADD:
			if isString(ty) {
				return "concat(&[" + "bytes(" + t.strref(e.X) + "), bytes(" + t.strref(e.Y) + ")])"
			}
		}
		if e.Op == token.AND_NOT {
			return "(" + t.num(e.X) + " & !" + t.num(e.Y) + ")"
		}
		return "(" + t.num(e.X) + " " + e.Op.String() + " " + t.num(e.Y) + ")"
	case *ast.TypeAssertExpr:
		to := t.m.rs(t.typeOf(e.Type), false)
		if b, _, i, ok := t.slot(e.X); ok {
			last := t.last(i, e.X.(*ast.SelectorExpr).X)
			if isStmtVariant(t, e) {
				return "p.get_stmt::<" + to + ">(" + b + ")?"
			}
			switch {
			case t.m.isCopy(t.typeOf(e.Type)) && !strings.HasPrefix(to, "Option"):
				return "*p.peek::<" + to + ">(" + b + ")?"
			case t.null(e) && last:
				return flat("p.get_opt::<"+to+">("+b+")?", to)
			case t.null(e):
				return flat("p.peek_opt::<"+to+">("+b+")?.cloned()", to)
			case last:
				return "p.get::<" + to + ">(" + b + ")?"
			}
			return "p.peek::<" + to + ">(" + b + ")?.clone()"
		}
		if isAny(t.typeOf(e.X)) {
			s := t.place(e.X, false)
			if t.m.isCopy(t.typeOf(e.Type)) {
				return "*nn!(" + to + "::peek(" + amp(s) + "))"
			}
			return "nn!(" + turbo(to) + "::peek(" + amp(s) + ")).clone()"
		}
		x := t.val(e.X)
		if t.null(e.X) {
			x = "nn!(" + x + ")"
		}
		if isIface(t.typeOf(e.Type)) {
			if t.m.rs(t.typeOf(e.X), false) == to {
				return x
			}
			return "nn!(" + to + "::try_from(" + x + ").ok())"
		}
		return "nn!(" + x + ".pick_into::<" + to + ">())"
	case *ast.CallExpr:
		s := t.call(e)
		if isString(ty) {
			if strings.HasSuffix(s, ".to_bytes()") || strings.HasSuffix(s, ".get_string()") {
				return "Str::new_from(" + s + ")"
			}
			if x, ok := e.Fun.(*ast.SelectorExpr); ok && t.w.info.Selections[x] != nil {
				if f, ok := t.w.info.Selections[x].Obj().(*types.Func); ok && t.w.funcs[f] != nil && !handTypes[nameOf(indirect(t.w.info.Selections[x].Recv()))] && t.m.isStatic(f) {
					return "Str::from_static(" + s + ")"
				}
			}
		}
		return s
	case *ast.SliceExpr:
		if s := types.ExprString(e.X); s == "parser.src" || s == "src" {
			lo, hi := "0", "p.src.len() as i64"
			if e.Low != nil {
				lo = t.num(e.Low)
			}
			if e.High != nil {
				hi = t.num(e.High)
			}
			return "p.src_at(" + lo + ", " + hi + ")?"
		}
		return t.fail(e, "slice %s", types.ExprString(e))
	case *ast.FuncLit:
		return t.fail(e, "function literal")
	}
	return t.fail(e, "value %T %s", e, types.ExprString(e))
}

// flat is for values that may be nil and are options themselves.
func flat(s, to string) string {
	if strings.HasPrefix(to, "Option<") {
		return s + ".flatten()"
	}
	return s
}

func amp(s string) string {
	if strings.HasPrefix(s, "p.raw(") || strings.HasPrefix(s, "nn!(item") {
		return s
	}
	return "&" + s
}

func turbo(s string) string {
	if i := strings.Index(s, "<"); i >= 0 {
		return s[:i] + "::" + s[i:]
	}
	return s
}

// isStmtVariant is for assertions that change one enum of nodes to another.
func isStmtVariant(t *trans, e *ast.TypeAssertExpr) bool { return false }

// owned gives the struct that e points to, when it is not needed later.
func (t *trans) owned(e ast.Expr) (string, bool) {
	e = unparen(e)
	ty := t.typeOf(e)
	_, ptr := deref(ty)
	in := func(s string) string {
		if t.null(e) {
			s = "nn!(" + s + ")"
		}
		if ptr {
			return s + ".into_inner()"
		}
		return s
	}
	switch x := e.(type) {
	case *ast.Ident:
		o := t.obj(x)
		if t.refs[o] || t.method || !t.last(o, x) || o == t.self {
			return "", false
		}
		if t.typ[o] == "struct" {
			return t.name(x), true
		}
		return in(t.name(x)), true
	case *ast.TypeAssertExpr:
		if _, _, i, ok := t.slot(x.X); ok && t.last(i, x.X.(*ast.SelectorExpr).X) {
			return in(t.val(x)), true
		}
	case *ast.SelectorExpr:
		if t.w.info.Selections[x] == nil {
			return "", false
		}
		if s, ok := t.owned(x.X); ok {
			return in(s + t.fieldPath(t.w.info.Selections[x])), true
		}
	}
	return "", false
}

// coerce gives e as a value of another type.
func (t *trans) as(e ast.Expr, to types.Type, null bool) string {
	e = unparen(e)
	if t.isNil(e) {
		if isAny(to) {
			return "Val::None"
		}
		if canNil(to) {
			return "None"
		}
		return "Vec::new()"
	}
	from := t.typeOf(e)
	if isAny(to) {
		return t.toVal(e)
	}
	s := t.val(e)
	fnull := t.null(e)
	if x, ok := deref(to); ok && isStruct(x) {
		if id, ok := e.(*ast.Ident); ok && t.typ[t.obj(id)] == "struct" {
			s = "P::new(" + s + ")"
		} else if _, ok := e.(*ast.IndexExpr); ok {
			s = "P::new(" + s + ")"
		}
	}
	if b := basicOf(to); b != nil && t.w.info.Types[e].Value != nil && isInt(to) {
		// Constants fit without a conversion.
		return strings.TrimSuffix(s, "u8")
	}
	if e, ok := deref(to); ok && !isStruct(e) {
		return s
	}
	if isIface(to) && !isError(to) {
		if fr, tr := t.m.rs(from, false), t.m.rs(to, false); fr != tr {
			if isIface(from) && !t.superset(from, to) {
				if fnull {
					s = "nn!(" + s + ")"
					fnull = false
				}
				s = "nn!(" + tr + "::try_from(" + s + ").ok())"
			} else if fnull {
				s += ".map(" + tr + "::from)"
			} else {
				s = tr + "::from(" + s + ")"
			}
		}
	}
	if canNil(to) {
		if null && !fnull {
			return "Some(" + s + ")"
		}
		if !null && fnull {
			return "nn!(" + s + ")"
		}
	}
	return s
}

func (t *trans) superset(from, to types.Type) bool {
	if nameOf(from) == "ValueExpr" || nameOf(from) == "ParamMarkerExpr" {
		return true
	}
	has := map[string]bool{}
	for _, x := range t.m.implementers(to) {
		has[x.Obj().Name()] = true
	}
	for _, x := range t.m.implementers(from) {
		if !has[x.Obj().Name()] {
			return false
		}
	}
	return true
}

// toVal gives e as a semantic value.
func (t *trans) toVal(e ast.Expr) string {
	e = unparen(e)
	if t.isNil(e) {
		return "Val::None"
	}
	ty := t.typeOf(e)
	if isAny(ty) {
		return t.val(e)
	}
	name := t.m.val(ty)
	s := t.val(e)
	if canNil(ty) && t.null(e) {
		if x, ok := deref(ty); !ok || isStruct(x) {
			return s + ".map_or(Val::None, Val::" + name + ")"
		}
	}
	if b := basicOf(ty); b != nil && b.Info()&types.IsUntyped != 0 && isInt(ty) {
		return "Val::Int(" + s + ")"
	}
	if big(ty) {
		s = "P::new(" + s + ")"
	}
	return "Val::" + name + "(" + s + ")"
}

func (t *trans) composite(c *ast.CompositeLit) string {
	ty := t.typeOf(c)
	if e, ok := deref(ty); ok {
		ty = e
	}
	switch u := ty.Underlying().(type) {
	case *types.Slice, *types.Array:
		var elem types.Type
		if s, ok := u.(*types.Slice); ok {
			elem = s.Elem()
		} else {
			elem = u.(*types.Array).Elem()
		}
		var out []string
		for _, e := range c.Elts {
			out = append(out, t.elem(e, elem))
		}
		if len(out) == 0 {
			return "Vec::new()"
		}
		return "vec![" + strings.Join(out, ", ") + "]"
	case *types.Struct:
		name := t.m.rs(ty, false)
		if name == "CiStr" {
			return "CiStr::default()"
		}
		given := map[types.Object]string{}
		var order []string
		for i, e := range c.Elts {
			var f *types.Var
			v := e
			if kv, ok := e.(*ast.KeyValueExpr); ok {
				f = t.w.info.Uses[kv.Key.(*ast.Ident)].(*types.Var)
				v = kv.Value
			} else {
				f = u.Field(i)
			}
			given[f] = "x"
			if fieldTypes[n_(ty)+"."+t.m.fieldName(f)] == "Option<RoleNode>" {
				order = append(order, t.m.fieldName(f)+": Some(role_node("+t.toVal(v)+")?)")
				continue
			}
			order = append(order, t.m.fieldName(f)+": "+t.as(v, f.Type(), t.m.nullable[f]))
		}
		missing := 0
		for _, f := range fields(u) {
			if given[f] == "" {
				missing++
			}
		}
		n := named(ty)
		if missing == 0 && !t.m.hasPos(n) && !t.m.hasText(n) {
			return name + " { " + strings.Join(order, ", ") + " }"
		}
		if t.m.hasDefault(n) {
			if len(order) == 0 {
				return name + "::default()"
			}
			return name + " { " + strings.Join(order, ", ") + ", ..Default::default() }"
		}
		for _, f := range fields(u) {
			if given[f] == "" {
				order = append(order, t.m.fieldName(f)+": Default::default()")
			}
		}
		if t.m.hasPos(n) {
			order = append(order, "pos: 0")
		}
		if t.m.hasText(n) {
			order = append(order, "text: Text::default()")
		}
		return name + " { " + strings.Join(order, ", ") + " }"
	}
	return t.fail(c, "composite of %s", ty)
}

// elem gives a value to put in a list. Lists hold structs, not pointers.
func (t *trans) elem(e ast.Expr, elem types.Type) string {
	e = unparen(e)
	if x, ok := deref(elem); ok && isStruct(x) {
		if u, ok := e.(*ast.UnaryExpr); ok && u.Op == token.AND {
			e = u.X
		}
		if c, ok := e.(*ast.CompositeLit); ok {
			return t.composite(c)
		}
		if s, ok := t.owned(e); ok {
			return s
		}
		if id, ok := e.(*ast.Ident); ok && t.typ[t.obj(id)] == "struct" {
			return t.val(e)
		}
		s := t.val(e)
		if t.null(e) {
			s = "nn!(" + s + ")"
		}
		return s + ".into_inner()"
	}
	return t.as(e, elem, false)
}

func (t *trans) cond(e ast.Expr) string {
	e = unparen(e)
	b, ok := e.(*ast.BinaryExpr)
	if !ok {
		if u, ok := e.(*ast.UnaryExpr); ok && u.Op == token.NOT {
			if s := t.cond(u.X); strings.HasPrefix(s, "!") {
				return s[1:]
			} else if strings.Contains(s, " ") {
				return "!(" + s + ")"
			} else {
				return "!" + s
			}
		}
		return t.val(e)
	}
	switch b.Op {
	case token.LAND, token.LOR:
		x, y := t.cond(b.X), t.cond(b.Y)
		if bx, ok := unparen(b.X).(*ast.BinaryExpr); ok && bx.Op != b.Op && (bx.Op == token.LAND || bx.Op == token.LOR) {
			x = "(" + x + ")"
		}
		if by, ok := unparen(b.Y).(*ast.BinaryExpr); ok && by.Op != b.Op && (by.Op == token.LAND || by.Op == token.LOR) {
			y = "(" + y + ")"
		}
		return x + " " + b.Op.String() + " " + y
	}
	eq := b.Op == token.EQL
	if t.isNil(b.Y) {
		return t.nilcmp(b.X, eq)
	}
	if isString(t.typeOf(b.X)) && !t.m.isEnum(t.typeOf(b.X)) && (eq || b.Op == token.NEQ) {
		not := ""
		if !eq {
			not = "!"
		}
		if t.constant(b.Y) == `""` {
			return not + t.place(b.X, false) + ".is_empty()"
		}
		return not + "same(" + t.strref(b.X) + ", " + t.strref(b.Y) + ")"
	}
	if c := t.constant(b.Y); isAny(t.typeOf(b.X)) && (c == "true" || c == "false") {
		x := "*" + "nn!(bool::peek(" + amp(t.place(b.X, false)) + "))"
		if (c == "true") == eq {
			return x
		}
		return "!" + x
	}
	l, r := t.num(b.X), t.num(b.Y)
	if isLen(b.X) && (t.w.info.Types[b.Y].Value != nil || isLen(b.Y)) {
		l, r = strings.TrimSuffix(l, " as i64"), strings.TrimSuffix(r, " as i64")
	}
	if strings.HasSuffix(l, "as i64") {
		l = "(" + l + ")"
	}
	return l + " " + b.Op.String() + " " + r
}

func isLen(e ast.Expr) bool {
	c, ok := unparen(e).(*ast.CallExpr)
	if !ok {
		return false
	}
	id, ok := c.Fun.(*ast.Ident)
	return ok && id.Name == "len"
}

func (t *trans) nilcmp(e ast.Expr, eq bool) string {
	e = unparen(e)
	not := "!"
	if eq {
		not = ""
	}
	if b, _, _, ok := t.slot(e); ok {
		return not + "p.is_nil(" + b + ")"
	}
	ty := t.typeOf(e)
	if isAny(ty) {
		return not + "matches!(" + t.place(e, false) + ", Val::None)"
	}
	if isError(ty) {
		if eq {
			return t.place(e, false) + ".is_ok()"
		}
		return t.place(e, false) + ".is_err()"
	}
	if canNil(ty) {
		if !t.null(e) {
			return strconv.FormatBool(!eq)
		}
		s := t.place(e, false)
		if eq {
			return s + ".is_none()"
		}
		return s + ".is_some()"
	}
	return not + t.place(e, false) + ".is_empty()"
}

func (t *trans) where() string { return filepath.Base(t.w.fset.Position(0).Filename) }

func n_(t types.Type) string { return rustTypeName(named(t).Obj()) }
