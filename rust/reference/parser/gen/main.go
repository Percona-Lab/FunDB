package main

import (
	"fmt"
	"go/types"
	"log"
	"os"
	"regexp"
	"strings"
)

// readOverrides reads Rust bodies that are written by hand. Each begins with a line "//@ name".
func readOverrides(name string) map[string]string {
	b, err := os.ReadFile(name)
	check(err)
	out := map[string]string{}
	for _, s := range strings.Split("\n"+string(b), "\n//@ ")[1:] {
		i := strings.Index(s, "\n")
		out[strings.TrimSpace(s[:i])] = s[i+1:]
	}
	return out
}

func main() {
	w := loadWorld()
	g := w.readGrammar("parser.y", "yy")
	h := w.readGrammar("hintparser.y", "yyhint")
	m := newModel(w, g)
	m.seed()
	over := readOverrides("gen/overrides.rs")
	used := map[string]bool{}
	check(os.MkdirAll("out", 0o755))
	nbad := 0
	report := func(name string, bad []string) {
		if len(bad) > 0 {
			nbad++
			for _, s := range bad {
				fmt.Println("BAD", name, s)
			}
		}
	}
	// Actions. Equal ones share a function.
	var fns, tab strings.Builder
	same := map[string]string{}
	for k, r := range g.rules {
		body := g.cases[k]
		key := r.lhs + ": " + strings.Join(r.rhs, " ")
		if len(body) == 0 {
			if len(r.rhs) == 0 {
				fmt.Fprintf(&tab, "    nothing,\n")
			} else {
				fmt.Fprintf(&tab, "    pass,\n")
			}
			continue
		}
		var s string
		if o := over[key]; o != "" {
			used[key] = true
			s = o
		} else {
			t := m.newTrans(k, body)
			s = t.block(body)
			report(fmt.Sprint(k, " ", key), t.bad)
			s = finish(s, assigns(w, body), len(r.rhs))
			if r.lhs == "InsertValues" && len(r.rhs) > 1 && r.rhs[1] == "ColumnNameListOpt" {
				s = strings.ReplaceAll(s, "InsertStmt { ", "InsertStmt { no_columns: p.peek::<Vec<ColumnName>>(b + 1)?.is_empty(), ")
			}
		}
		if old := same[s]; old != "" {
			fmt.Fprintf(&tab, "    %s,\n", old)
			continue
		}
		name := fmt.Sprintf("r%d", k)
		same[s] = name
		fmt.Fprintf(&tab, "    %s,\n", name)
		fmt.Fprintf(&fns, "/// `%s`\n#[inline(always)]\nfn %s<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {\n%s}\n\n", key, name, s)
	}
	// Methods: Restore of all nodes, and what these and the actions call.
	types_ := m.emitTypes()
	for _, name := range sorted(m.structs) {
		n := m.structs[name]
		if o, _, _ := types.LookupFieldOrMethod(types.NewPointer(n), true, n.Obj().Pkg(), "Restore"); o != nil {
			if f, ok := o.(*types.Func); ok {
				m.want(f)
			}
		}
	}
	// Methods that only code written by hand calls.
	for _, x := range []string{"AlterTableStmt.restore", "AlterTableStmt.HaveOnlyPlacementOptions"} {
		a, b, _ := strings.Cut(x, ".")
		o, _, _ := types.LookupFieldOrMethod(types.NewPointer(m.structs[a]), true, m.structs[a].Obj().Pkg(), b)
		m.want(o.(*types.Func))
	}
	for _, i := range m.ifaces {
		if i.Obj().Name() == "PartitionDefinitionClause" {
			u := i.Underlying().(*types.Interface)
			for k := 0; k < u.NumMethods(); k++ {
				if f := u.Method(k); f.Name() == "Validate" || f.Name() == "restore" {
					m.wantAll(i, f.Name(), f.Type().(*types.Signature))
				}
			}
		}
	}
	var ms strings.Builder
	for k := 0; k < len(m.methods); k++ {
		f := m.methods[k]
		s, bad := m.emitMethod(f, over)
		key := nameGo(f.Type().(*types.Signature).Recv().Type()) + "." + f.Name()
		if over[key] != "" {
			used[key] = true
		}
		report(key, bad)
		if key == "InsertStmt.Restore" {
			s = strings.Replace(s, "if !self.columns.is_empty() {", "if !self.columns.is_empty() || self.no_columns {", 1)
		}
		ms.WriteString(s)
	}
	for k := range over {
		if !used[k] && !strings.HasPrefix(k, "Op.") {
			log.Println("override not used:", k)
		}
	}
	types_ = m.emitTypes()
	write("out/ast.rs", types_)
	write("out/restore_nodes.rs", header+"#![allow(clippy::all, unused_mut, unused_variables, unused_assignments, unused_parens, unused_braces, unreachable_code, unused_imports, clippy::pedantic)]\n\nuse crate::base::*;\nuse crate::help::*;\nuse crate::hint::FromHint;\nuse crate::restore::*;\nuse crate::types::*;\nuse crate::parse::nn;\nuse crate::*;\n\n"+ms.String()+m.emitDispatch())
	write("out/vals.rs", m.emitVals())
	write("out/actions.rs", header+"#![allow(clippy::all, unused_mut, unused_variables, unused_assignments, unused_parens, unused_braces, unused_imports, unreachable_code)]\n\nuse crate::base::*;\nuse crate::help::*;\nuse crate::lexer::is_in_token_map;\nuse crate::make::*;\nuse crate::parse::*;\nuse crate::types::*;\nuse crate::vals::Val;\nuse crate::*;\n\n"+
		"/// Functions that run an action and put its value on the stack.\nmacro_rules! actions {\n    ($($f:ident,)*) => {\n        [$(|p, b| {\n            let v = $f(p, b)?;\n            p.put(b, v);\n            Ok(())\n        },)*]\n    };\n}\n\n"+fns.String()+
		fmt.Sprintf("/// The action of each rule.\npub(crate) static ACTIONS: [for<'a> fn(&mut Run<'a>, usize) -> Result<(), Abort>; %d] = actions![\n%s];\n", len(g.rules), tab.String()))
	m.emitTables(g, h)
	write("out/nodes.rs", m.emitNodes())
	write("out/dump_nodes.rs", m.emitDump())
	fmt.Println("bad:", nbad, "functions:", len(same), "methods:", len(m.methods))
}

var onlyAssign = regexp.MustCompile(`(?s)^yy = (.*);\n$`)

// finish makes the value of $$ the result.
func finish(s string, all bool, n int) string {
	if strings.Count(s, "yy = ") == 1 {
		i := strings.Index(s, "yy = ")
		if x := onlyAssign.FindStringSubmatch(s[i:]); x != nil && !strings.Contains(x[1], ";\n") && (i == 0 || s[i-1] == '\n') && depth(s[:i]) == 0 {
			return s[:i] + "Ok(" + x[1] + ")\n"
		}
	}
	if !strings.Contains(s, "yy = ") {
		if n == 0 {
			return s + "Ok(Val::None)\n"
		}
		return s + "Ok(p.take(b))\n"
	}
	if all || n == 0 {
		return "let mut yy = Val::None;\n" + s + "Ok(yy)\n"
	}
	return "let mut yy = Val::None;\nlet mut keep = true;\n" + strings.ReplaceAll(s, "yy = ", "keep = false;\nyy = ") + "if keep {\nyy = p.take(b);\n}\nOk(yy)\n"
}

func depth(s string) int { return strings.Count(s, "{") - strings.Count(s, "}") }
