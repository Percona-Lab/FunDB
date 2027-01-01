package main

import (
	"fmt"
	"go/ast"
	"go/constant"
	"go/types"
	"log"
	"slices"
	"sort"
	"strings"
	"unicode"
)

// Bases are embedded structs that hold positions and texts. They have no field of their own in Rust.
var bases = map[string]bool{"node": true, "stmtNode": true, "ddlNode": true, "dmlNode": true, "exprNode": true, "TexprNode": true, "funcNode": true}

// flagTypes are numbers made of bits.
var flagTypes = map[string]bool{"MaskingPolicyRestrictOps": true, "RestoreFlags": true, "FulltextSearchModifier": true}

// handTypes are written by hand in Rust.
var handTypes = map[string]bool{"CIStr": true, "FieldType": true, "ValueExpr": true, "ParamMarkerExpr": true, "Datum": true, "RestoreCtx": true, "RestoreFlags": true, "SQLMode": true, "LeadingList": true}

// fieldTypes are fields that can have values of several types in Go.
var fieldTypes = map[string]string{"TableOptimizerHint.hint_data": "HintData", "RoleOrPriv.node": "Option<RoleNode>"}

// skipped fields are never set by the parser.
var skipped = map[string]bool{"BinaryArgs": true, "PrepStmt": true, "Re": true, "Sexpr": true, "PatChars": true, "PatTypes": true}

// untyped names the first constant of types whose constants have no type.
var untyped = map[string]string{"ShowStmtType": "ShowNone", "AnalyzeOptionType": "AnalyzeOptNumBuckets", "CompactReplicaKind": "CompactReplicaKindAll", "DynamicCalibrateType": "CalibrateStartTime", "BoundType": "Following", "FrameType": "Rows"}

// only names the nodes that are there for interfaces that all nodes have.
var only = map[string][]string{
	"SetOprNode": {"SelectStmt", "SetOprSelectList", "SetOprStmt", "TableName", "SubqueryExpr"},
	"DeclNode":   {"ProcedureErrorControl", "ProcedureCursor", "ProcedureDecl"},
	"ErrNode":    {"ProcedureErrorCon", "ProcedureErrorVal", "ProcedureErrorState"},
}

// numbered enums are made from numbers.
var numbered = map[string]bool{"GeometryType": true, "DatabaseOptionType": true, "TableOptionType": true, "BRIEOptionLevel": true, "PlacementOptionType": true}

// noDefault fields have no zero value when they are not given.
type model struct {
	w *world
	g *grammar
	// nullable fields and variables may be nil.
	nullable map[types.Object]bool
	// symNil symbols may be nil.
	symNil   map[string]bool
	funcNil  map[*types.Func]bool
	structs  map[string]*types.Named
	enums    map[string]*types.Named
	ifaces   map[string]*types.Named
	vals     map[string]types.Type
	texts    map[string]bool
	queue    []types.Type
	variants map[string]map[string]string // enum type, constant, variant
	made     map[string]bool
	symTyped map[string]bool
	wanted   map[*types.Func]bool
	methods  []*types.Func
	passed   map[string]*types.Signature
}

func deref(t types.Type) (types.Type, bool) {
	if p, ok := t.Underlying().(*types.Pointer); ok {
		return p.Elem(), true
	}
	return t, false
}

func named(t types.Type) *types.Named {
	n, _ := types.Unalias(t).(*types.Named)
	return n
}

func nameOf(t types.Type) string {
	if n := named(t); n != nil {
		return rustTypeName(n.Obj())
	}
	return ""
}

func rustTypeName(o types.Object) string {
	n := o.Name()
	switch n {
	case "CIStr":
		return "CiStr"
	case "ExprNode":
		return "Expr"
	case "StmtNode":
		return "Stmt"
	case "ResultSetNode":
		return "ResultSet"
	case "Node":
		return "SetOprNode"
	}
	return strings.ToUpper(n[:1]) + n[1:]
}

func isIface(t types.Type) bool { return types.IsInterface(t) }

func isAny(t types.Type) bool {
	i, ok := t.Underlying().(*types.Interface)
	return ok && i.NumMethods() == 0
}

func isError(t types.Type) bool { return types.TypeString(t, nil) == "error" }

func basicOf(t types.Type) *types.Basic {
	b, _ := t.Underlying().(*types.Basic)
	return b
}

func isString(t types.Type) bool {
	b := basicOf(t)
	return b != nil && b.Info()&types.IsString != 0
}

func isInt(t types.Type) bool {
	b := basicOf(t)
	return b != nil && b.Info()&types.IsInteger != 0
}

func isBool(t types.Type) bool {
	b := basicOf(t)
	return b != nil && b.Info()&types.IsBoolean != 0
}

func isStruct(t types.Type) bool {
	_, ok := t.Underlying().(*types.Struct)
	return ok
}

// canNil tells whether a value of t can be nil and the Rust type then is an Option.
func canNil(t types.Type) bool {
	if isAny(t) || isError(t) {
		return false
	}
	if isIface(t) {
		return true
	}
	_, ok := t.Underlying().(*types.Pointer)
	return ok
}

func (m *model) isEnum(t types.Type) bool {
	n := named(t)
	if n == nil || n.Obj().Pkg() == nil || !(isInt(t) || isString(t)) || !strings.HasPrefix(n.Obj().Pkg().Path(), base) {
		return false
	}
	if flagTypes[n.Obj().Name()] {
		return false
	}
	return len(m.consts(n)) > 0
}

func (m *model) consts(n *types.Named) (out []*types.Const) {
	s := n.Obj().Pkg().Scope()
	for _, name := range s.Names() {
		if c, ok := s.Lookup(name).(*types.Const); ok && types.Identical(c.Type(), n) {
			out = append(out, c)
		}
	}
	if first := untyped[n.Obj().Name()]; first != "" {
		// Constants without a type: those of the block that has the first one.
		for _, p := range m.w.pkgs {
			if p.types != n.Obj().Pkg() {
				continue
			}
			for _, f := range p.files {
				for _, d := range f.Decls {
					g, ok := d.(*ast.GenDecl)
					if !ok || s.Lookup(first).Pos() < g.Pos() || s.Lookup(first).Pos() > g.End() {
						continue
					}
					for _, sp := range g.Specs {
						for _, id := range sp.(*ast.ValueSpec).Names {
							if c, ok := m.w.info.Defs[id].(*types.Const); ok && id.Name != "_" {
								out = append(out, c)
							}
						}
					}
				}
			}
		}
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].Pos() < out[j].Pos() })
	return out
}

func words(s string) (out []string) {
	r := []rune(s)
	i := 0
	for j := 1; j <= len(r); j++ {
		if j == len(r) || unicode.IsUpper(r[j]) && (!unicode.IsUpper(r[j-1]) || j+1 < len(r) && unicode.IsLower(r[j+1])) {
			out = append(out, string(r[i:j]))
			i = j
		}
	}
	return out
}

func snake(s string) string {
	s = strings.NewReplacer("TiDB", "Tidb", "TiKV", "Tikv", "MView", "Mview", "MLog", "Mlog", "IDs", "Ids", "OOM", "Oom").Replace(s)
	n := strings.ToLower(strings.Join(words(s), "_"))
	switch n {
	case "type", "match", "where", "as", "box", "move", "ref", "loop", "mod", "use", "in", "fn", "impl", "for", "if", "let", "static", "self", "final", "priv", "virtual", "do", "macro", "override", "yield", "try", "abstract", "become", "struct", "enum", "const", "true", "false", "return", "break", "continue", "else", "while", "trait", "extern", "pub", "mut", "dyn", "async", "await", "crate", "super", "unsafe":
		return n + "_"
	}
	return n
}

// variantsOf gives each constant of an enum its name in Rust.
func (m *model) variantsOf(n *types.Named) map[string]string {
	key := n.Obj().Name()
	if v := m.variants[key]; v != nil {
		return v
	}
	cs := m.consts(n)
	var common []string
	for i, c := range cs {
		w := words(c.Name())
		if i == 0 {
			common = w
			continue
		}
		k := 0
		for k < len(common) && k < len(w) && common[k] == w[k] {
			k++
		}
		common = common[:k]
	}
	if len(cs) == 1 {
		common = words(key)
	}
	tw := strings.Join(common, "")
	out := map[string]string{}
	seen := map[string]bool{}
	for _, c := range cs {
		v := c.Name()
		cut := false
		for _, k := range []string{key, strings.TrimSuffix(key, "StmtType"), strings.TrimSuffix(key, "Type"), strings.TrimSuffix(key, "Tp"), strings.TrimSuffix(key, "Kind"), strings.TrimSuffix(key, "Level")} {
			if strings.HasPrefix(v, k) && len(v) > len(k) {
				v, cut = v[len(k):], true
				break
			}
		}
		if cut {
		} else if strings.HasPrefix(v, tw) && len(v) > len(tw) {
			v = v[len(tw):]
		}
		if v[0] >= '0' && v[0] <= '9' || v == "Self" {
			v = "N" + v
		}
		v = strings.ToUpper(v[:1]) + v[1:]
		if seen[v] {
			v = strings.ToUpper(c.Name()[:1]) + c.Name()[1:]
		}
		seen[v] = true
		out[c.Name()] = v
	}
	m.variants[key] = out
	return out
}

// rs is the Rust type for a Go type. A value that is never nil has no Option.
func (m *model) rs(t types.Type, null bool) string {
	opt := func(s string) string {
		if null {
			return "Option<" + s + ">"
		}
		return s
	}
	t = types.Unalias(t)
	if n := named(t); n != nil {
		name := n.Obj().Name()
		switch {
		case name == "error" && n.Obj().Pkg() == nil:
			return "Error"
		case isIface(t) && (name == "ValueExpr" || name == "ParamMarkerExpr"):
			return opt(name)
		case name == "BinaryLiteral":
			return "Value"
		case isIface(t) && !isAny(t):
			m.need(t)
			return opt(rustTypeName(n.Obj()))
		case isStruct(t) && (n.Obj().Pkg() == nil || !strings.HasPrefix(n.Obj().Pkg().Path(), base)):
			return "UNKNOWN"
		case isStruct(t):
			m.need(t)
			return rustTypeName(n.Obj())
		case m.isEnum(t) || flagTypes[name]:
			m.need(t)
			return rustTypeName(n.Obj())
		}
	}
	switch u := t.Underlying().(type) {
	case *types.Basic:
		switch u.Kind() {
		case types.Bool, types.UntypedBool:
			return "bool"
		case types.Int, types.Int64, types.UntypedInt:
			return "i64"
		case types.Uint64, types.Uint:
			return "u64"
		case types.Uint32:
			return "u32"
		case types.Int32:
			return "i32"
		case types.Int8:
			return "i8"
		case types.Uint8:
			return "u8"
		case types.Uint16:
			return "u16"
		case types.Float64:
			return "f64"
		case types.String, types.UntypedString:
			return "Str"
		}
	case *types.Pointer:
		if isStruct(u.Elem()) {
			return opt("P<" + m.rs(u.Elem(), false) + ">")
		}
		return "Option<" + m.rs(u.Elem(), false) + ">"
	case *types.Slice:
		return "Vec<" + m.elem(u.Elem()) + ">"
	case *types.Array:
		return "Vec<" + m.elem(u.Elem()) + ">"
	case *types.Interface:
		if u.NumMethods() > 0 {
			return opt("Stmt") // ShardableDMLStmt
		}
		return "Val"
	}
	log.Println("no Rust type for", t)
	return "UNKNOWN"
}

// elem is the type of elements of lists. Pointers to structs become the structs.
func (m *model) elem(t types.Type) string {
	if e, ok := deref(t); ok && isStruct(e) {
		return m.rs(e, false)
	}
	return m.rs(t, false)
}

func (m *model) need(t types.Type) {
	n := named(t)
	name := n.Obj().Name()
	switch {
	case handTypes[name]:
	case isIface(t):
		if m.ifaces[name] == nil {
			m.ifaces[name] = n
			m.queue = append(m.queue, t)
		}
	case isStruct(t):
		if m.structs[name] == nil {
			m.structs[name] = n
			m.queue = append(m.queue, t)
		}
	default:
		if m.enums[name] == nil {
			m.enums[name] = n
		}
	}
}

// implementers are the structs that implement an interface.
func (m *model) implementers(t types.Type) (out []*types.Named) {
	i := t.Underlying().(*types.Interface)
	for _, p := range []string{base + "/ast", base + "/test_driver"} {
		s := m.w.pkgs[p].types.Scope()
		for _, name := range s.Names() {
			tn, ok := s.Lookup(name).(*types.TypeName)
			if !ok || tn.IsAlias() || !isStruct(tn.Type()) {
				continue
			}
			if o := only[nameOf(t)]; o != nil && !slices.Contains(o, name) {
				continue
			}
			if types.Implements(types.NewPointer(tn.Type()), i) && m.made[name] {
				out = append(out, tn.Type().(*types.Named))
			}
		}
	}
	return out
}

func (m *model) fieldName(v *types.Var) string { return snake(v.Name()) }

// fields are the fields of a struct, without bases.
func fields(s *types.Struct) (out []*types.Var) {
	for i := 0; i < s.NumFields(); i++ {
		if f := s.Field(i); !bases[f.Name()] && !skipped[f.Name()] && f.Name() != "_" {
			out = append(out, f)
		}
	}
	return out
}

func (m *model) fieldType(n *types.Named, f *types.Var) string {
	if s := fieldTypes[n.Obj().Name()+"."+m.fieldName(f)]; s != "" {
		return s
	}
	return m.rs(f.Type(), m.nullable[f])
}

func (m *model) isExpr(n *types.Named) bool {
	e := m.w.pkgs[base+"/ast"].types.Scope().Lookup("ExprNode").Type().Underlying().(*types.Interface)
	return types.Implements(types.NewPointer(n), e)
}

func (m *model) isStmt(n *types.Named) bool {
	e := m.w.pkgs[base+"/ast"].types.Scope().Lookup("StmtNode").Type().Underlying().(*types.Interface)
	return types.Implements(types.NewPointer(n), e)
}

func doc(w *world, o types.Object) string {
	for _, p := range w.pkgs {
		if p.types != o.Pkg() {
			continue
		}
		for _, f := range p.files {
			for _, d := range f.Decls {
				g, ok := d.(*ast.GenDecl)
				if !ok {
					continue
				}
				for _, s := range g.Specs {
					if t, ok := s.(*ast.TypeSpec); ok && w.info.Defs[t.Name] == o {
						c := t.Doc
						if c == nil {
							c = g.Doc
						}
						if c == nil {
							return ""
						}
						s := strings.Split(c.Text(), "\n")[0]
						return "/// " + strings.NewReplacer("[", "\\[", "]", "\\]", "<", "\\<").Replace(s) + "\n"
					}
				}
			}
		}
	}
	return ""
}

func (m *model) emitTypes() string {
	var b strings.Builder
	b.WriteString(header + "#![allow(clippy::derive_partial_eq_without_eq, non_camel_case_types)]\n\nuse crate::*;\n\n")
	for k := 0; k < len(m.queue); k++ {
		t := m.queue[k]
		if isStruct(t) {
			for _, f := range fields(t.Underlying().(*types.Struct)) {
				m.rs(f.Type(), false)
			}
		} else {
			for _, n := range m.implementers(t) {
				m.rs(n, false)
			}
		}
	}
	for _, name := range sorted(m.structs) {
		n := m.structs[name]
		if n.Obj().Pkg().Path() == base && n.Obj().Name() == "Parser" {
			continue
		}
		b.WriteString(doc(m.w, n.Obj()))
		derive := "Debug, Clone, PartialEq"
		if m.hasDefault(n) {
			derive += ", Default"
		}
		fmt.Fprintf(&b, "#[derive(%s)]\npub struct %s {\n", derive, rustTypeName(n.Obj()))
		for _, f := range fields(n.Underlying().(*types.Struct)) {
			if fn := named(f.Type()); fn != nil && fn.Obj().Pkg() != nil && (isInt(fn) || isString(fn)) && !m.isEnum(fn) && !flagTypes[fn.Obj().Name()] {
				log.Println("no constants:", n.Obj().Name(), f.Name(), fn)
			}
			fmt.Fprintf(&b, "    pub %s: %s,\n", m.fieldName(f), m.fieldType(n, f))
		}
		if m.hasPos(n) {
			b.WriteString("    /// Where the expression begins in the text.\n    pub pos: u32,\n")
		}
		if rustTypeName(n.Obj()) == "AlterTableSpec" {
			b.WriteString("    /// The statement was read with NO_BACKSLASH_ESCAPES.\n    pub no_backslash_escapes: bool,\n")
		}
		if rustTypeName(n.Obj()) == "InsertStmt" {
			b.WriteString("    /// There are parentheses for columns, without columns in them.\n    pub no_columns: bool,\n")
		}
		if m.hasText(n) {
			b.WriteString("    pub text: Text,\n")
		}
		b.WriteString("}\n\n")
	}
	for _, name := range sorted(m.ifaces) {
		n := m.ifaces[name]
		rn := rustTypeName(n.Obj())
		im := m.implementers(n)
		b.WriteString(doc(m.w, n.Obj()))
		fmt.Fprintf(&b, "#[derive(Debug, Clone, PartialEq)]\npub enum %s {\n", rn)
		for _, x := range im {
			fmt.Fprintf(&b, "    %s(%s),\n", variant(x), m.boxed(x))
		}
		b.WriteString("}\n\n")
		for _, x := range im {
			fmt.Fprintf(&b, "impl From<%s> for %s {\n    fn from(x: %s) -> Self {\n        Self::%s(x)\n    }\n}\n\n", m.boxed(x), rn, m.boxed(x), variant(x))
		}
		// From the other enums.
		for _, other := range sorted(m.ifaces) {
			o := m.ifaces[other]
			if o == n {
				continue
			}
			ims := map[string]bool{}
			for _, x := range im {
				ims[x.Obj().Name()] = true
			}
			var both []string
			all := true
			for _, x := range m.implementers(o) {
				if ims[x.Obj().Name()] {
					both = append(both, variant(x))
				} else {
					all = false
				}
			}
			if len(both) == 0 {
				continue
			}
			on := rustTypeName(o.Obj())
			if all {
				fmt.Fprintf(&b, "impl From<%s> for %s {\n    fn from(x: %s) -> Self {\n        match x {\n", on, rn, on)
				for _, v := range both {
					fmt.Fprintf(&b, "            %s::%s(x) => Self::%s(x),\n", on, v, v)
				}
				b.WriteString("        }\n    }\n}\n\n")
			} else {
				fmt.Fprintf(&b, "impl TryFrom<%s> for %s {\n    type Error = %s;\n    fn try_from(x: %s) -> Result<Self, %s> {\n        match x {\n", on, rn, on, on, on)
				for _, v := range both {
					fmt.Fprintf(&b, "            %s::%s(x) => Ok(Self::%s(x)),\n", on, v, v)
				}
				b.WriteString("            x => Err(x),\n        }\n    }\n}\n\n")
			}
		}
	}
	// Positions and texts.
	b.WriteString("impl Expr {\n    /// Where the expression begins in the text.\n    pub fn pos(&self) -> u32 {\n        match self {\n")
	ex := m.implementers(m.ifaces["ExprNode"])
	for _, x := range ex {
		fmt.Fprintf(&b, "            Self::%s(x) => x.pos,\n", variant(x))
	}
	b.WriteString("        }\n    }\n\n    pub fn set_pos(&mut self, pos: u32) {\n        match self {\n")
	for _, x := range ex {
		fmt.Fprintf(&b, "            Self::%s(x) => x.pos = pos,\n", variant(x))
	}
	b.WriteString("        }\n    }\n}\n\n")
	for _, in := range []string{"StmtNode", "ResultSetNode"} {
		rn := rustTypeName(m.ifaces[in].Obj())
		fmt.Fprintf(&b, "impl %s {\n    /// The text of the statement.\n    pub fn text(&self) -> Option<&Text> {\n        match self {\n", rn)
		rest := false
		for _, x := range m.implementers(m.ifaces[in]) {
			if m.hasText(x) {
				fmt.Fprintf(&b, "            Self::%s(x) => Some(&x.text),\n", variant(x))
			} else {
				rest = true
			}
		}
		if rest {
			b.WriteString("            _ => None,\n")
		}
		b.WriteString("        }\n    }\n\n    pub fn text_mut(&mut self) -> Option<&mut Text> {\n        match self {\n")
		for _, x := range m.implementers(m.ifaces[in]) {
			if m.hasText(x) {
				fmt.Fprintf(&b, "            Self::%s(x) => Some(&mut x.text),\n", variant(x))
			}
		}
		if rest {
			b.WriteString("            _ => None,\n")
		}
		b.WriteString("        }\n    }\n}\n\n")
	}
	for _, name := range sorted(m.enums) {
		m.emitEnum(&b, m.enums[name])
	}
	return b.String()
}

func (m *model) hasPos(n *types.Named) bool { return m.isExpr(n) }

func (m *model) hasText(n *types.Named) bool { return m.isStmt(n) || n.Obj().Name() == "SelectField" }

// boxed is how an enum of nodes holds a node.
func (m *model) boxed(n *types.Named) string {
	if n.Obj().Name() == "ValueExpr" || n.Obj().Name() == "ParamMarkerExpr" {
		return n.Obj().Name()
	}
	return "P<" + rustTypeName(n.Obj()) + ">"
}

func variant(n *types.Named) string {
	s := rustTypeName(n.Obj())
	for _, e := range []string{"Stmt", "Expr"} {
		if t := strings.TrimSuffix(s, e); t != "" && t != s {
			return t
		}
	}
	return s
}

// flagName is the name of a bit.
func (m *model) flagName(n *types.Named, name string) string {
	return strings.ToUpper(snake(m.variantsOf(n)[name]))
}

func (m *model) emitEnum(b *strings.Builder, n *types.Named) {
	rn := rustTypeName(n.Obj())
	cs := m.consts(n)
	b.WriteString(doc(m.w, n.Obj()))
	if flagTypes[n.Obj().Name()] {
		fmt.Fprintf(b, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]\npub struct %s(pub u64);\n\nimpl %s {\n", rn, rn)
		for _, c := range cs {
			fmt.Fprintf(b, "    pub const %s: Self = Self(%s);\n", m.flagName(n, c.Name()), c.Val())
		}
		b.WriteString("}\n\n")
		fmt.Fprintf(b, "impl std::ops::BitOr for %s {\n    type Output = Self;\n    fn bitor(self, x: Self) -> Self {\n        Self(self.0 | x.0)\n    }\n}\n\nimpl std::ops::BitAnd for %s {\n    type Output = Self;\n    fn bitand(self, x: Self) -> Self {\n        Self(self.0 & x.0)\n    }\n}\n\n", rn, rn)
		return
	}
	vs := m.variantsOf(n)
	str := isString(n)
	zero := false
	seen := map[string]string{}
	var body, same, arms strings.Builder
	for _, c := range cs {
		v := vs[c.Name()]
		val := c.Val().ExactString()
		if old := seen[val]; old != "" {
			fmt.Fprintf(&same, "    #[allow(non_upper_case_globals)]\n    pub const %s: Self = Self::%s;\n", v, old)
			continue
		}
		seen[val] = v
		if val == "0" || val == `""` {
			zero = true
			body.WriteString("    #[default]\n")
		}
		if str {
			fmt.Fprintf(&body, "    %s,\n", v)
			fmt.Fprintf(&arms, "            Self::%s => %q,\n", v, constant.StringVal(c.Val()))
		} else {
			fmt.Fprintf(&body, "    %s = %s,\n", v, val)
		}
	}
	if !zero {
		if str {
			arms.WriteString("            Self::Unset => \"\",\n")
			body.WriteString("    /// Not given.\n    #[default]\n    Unset,\n")
		} else {
			body.WriteString("    /// Not given.\n    #[default]\n    Unset = 0,\n")
		}
	}
	repr := ""
	if !str {
		r := "i32"
		if len(cs) < 250 {
			r = "u8"
		}
		for _, c := range cs {
			if x, ok := constant.Int64Val(c.Val()); !ok || x < 0 || x > 255 {
				r = "i64"
			}
		}
		repr = "#[repr(" + r + ")]\n"
	}
	fmt.Fprintf(b, "#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]\n%spub enum %s {\n%s}\n\n", repr, rn, body.String())
	if numbered[n.Obj().Name()] {
		fmt.Fprintf(b, "impl %s {\n    #[allow(dead_code)]\n    pub(crate) fn from_number(n: i64) -> Self {\n        match n {\n", rn)
		for _, v := range sorted(seen) {
			fmt.Fprintf(b, "            %s => Self::%s,\n", v, seen[v])
		}
		fmt.Fprintf(b, "            _ => Self::default(),\n        }\n    }\n}\n\n")
	}
	if same.Len() > 0 || str {
		fmt.Fprintf(b, "impl %s {\n%s", rn, same.String())
		if str {
			fmt.Fprintf(b, "    pub fn as_str(self) -> &'static str {\n        match self {\n%s        }\n    }\n", arms.String())
		}
		b.WriteString("}\n\n")
	}
}

// hasDefault tells whether all fields have a zero value.
func (m *model) hasDefault(n *types.Named) bool {
	if handTypes[n.Obj().Name()] {
		return n.Obj().Name() != "ParamMarkerExpr"
	}
	for _, f := range fields(n.Underlying().(*types.Struct)) {
		if !m.zeroable(f) {
			return false
		}
	}
	return true
}

func (m *model) zeroable(f *types.Var) bool {
	t := f.Type()
	if canNil(t) {
		if e, ok := deref(t); ok && !isStruct(e) {
			return true
		}
		return m.nullable[f]
	}
	if isStruct(t) {
		return m.hasDefault(named(t))
	}
	return true
}

func sorted[V any](m map[string]V) (out []string) {
	for k := range m {
		out = append(out, k)
	}
	sort.Strings(out)
	return out
}

const header = "// Made by rust/reference/parser/gen from TiDB's parser (Apache-2.0). Do not change by hand.\n\n"
