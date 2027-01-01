package main

import (
	"fmt"
	"go/types"
	"strings"
)

// emitDump makes the part of the test program in Rust that prints trees as the program in
// rust/reference/parser/dump does.
func (m *model) emitDump() string {
	var b strings.Builder
	b.WriteString(header + "use super::*;\n\n")
	for _, name := range sorted(m.structs) {
		n := m.structs[name]
		if handTypes[name] || n.Obj().Pkg().Path() == base && name == "Parser" {
			continue
		}
		var a, z strings.Builder
		for _, f := range fields(n.Underlying().(*types.Struct)) {
			fn := m.fieldName(f)
			fmt.Fprintf(&a, "        f.field(%q, &self.%s);\n", f.Name(), fn)
			fmt.Fprintf(&z, " && self.%s.zero()", fn)
		}
		zero := strings.TrimPrefix(z.String(), " && ")
		if zero == "" {
			zero = "true"
		}
		end := ""
		if m.hasPos(n) {
			end += "        o.pos(self.pos);\n"
			if name == "ExistsSubqueryExpr" {
				end = "        if !self.not {\n            o.pos(self.pos);\n        }\n"
			}
		} else if m.hasText(n) {
			end += "        o.text(&self.text);\n"
		}
		v := "mut f"
		if a.Len() == 0 {
			v = "_"
		}
		fmt.Fprintf(&b, "impl Dump for %s {\n    fn dump(&self, o: &mut Out) {\n        let %s = o.open(%q);\n%s        o.close();\n%s    }\n    fn zero(&self) -> bool {\n        %s\n    }\n}\n\n", rustTypeName(n.Obj()), v, n.Obj().Name(), a.String(), end, zero)
	}
	for _, name := range sorted(m.ifaces) {
		n := m.ifaces[name]
		im := m.implementers(n)
		if len(im) == 0 {
			continue
		}
		var a strings.Builder
		for _, x := range im {
			fmt.Fprintf(&a, "            Self::%s(x) => x.dump(o),\n", variant(x))
		}
		fmt.Fprintf(&b, "impl Dump for %s {\n    fn dump(&self, o: &mut Out) {\n        match self {\n%s        }\n    }\n    fn zero(&self) -> bool {\n        false\n    }\n}\n\n", rustTypeName(n.Obj()), a.String())
	}
	for _, name := range sorted(m.enums) {
		n := m.enums[name]
		val := "*self as i64"
		switch {
		case flagTypes[name]:
			val = "self.0"
		case isString(n):
			val = "self.as_str()"
		}
		fmt.Fprintf(&b, "impl Dump for %s {\n    fn dump(&self, o: &mut Out) {\n        (%s).dump(o);\n    }\n    fn zero(&self) -> bool {\n        (%s).zero()\n    }\n}\n\n", rustTypeName(n.Obj()), val, val)
	}
	return b.String()
}
