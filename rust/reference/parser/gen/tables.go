package main

import (
	"fmt"
	"go/ast"
	"go/constant"
	"go/types"
	"sort"
	"strconv"
	"strings"

	"github.com/pingcap/tidb/pkg/parser/mysql"
)

func array(b *strings.Builder, name, ty string, v []int) {
	fmt.Fprintf(b, "#[rustfmt::skip]\npub(crate) static %s: [%s; %d] = [", name, ty, len(v))
	for i, x := range v {
		if i%32 == 0 {
			b.WriteString("\n    ")
		}
		b.WriteString(strconv.Itoa(x))
		b.WriteString(",")
	}
	b.WriteString("\n];\n")
}

// comb packs sparse rows in one array.
type comb struct {
	val, check []int
	low        int
}

func (c *comb) put(row map[int]int, mark int) int {
	keys := make([]int, 0, len(row))
	for k := range row {
		keys = append(keys, k)
	}
	sort.Ints(keys)
	if len(keys) == 0 {
		return 0
	}
	for at := max(0, c.low-keys[0]); ; at++ {
		ok := true
		for _, k := range keys {
			if at+k < len(c.check) && c.check[at+k] != 0 {
				ok = false
				break
			}
		}
		if !ok {
			continue
		}
		for _, k := range keys {
			for len(c.check) <= at+k {
				c.check = append(c.check, 0)
				c.val = append(c.val, 0)
			}
			c.check[at+k] = mark
			c.val[at+k] = row[k]
		}
		for c.low < len(c.check) && c.check[c.low] != 0 {
			c.low++
		}
		return at
	}
}

// emitGrammar packs the tables of a grammar. Terminals come first in the new numbers of symbols.
func (w *world) emitGrammar(g *grammar, prefix string, flags []int) (string, map[int]int) {
	nt := map[string]bool{}
	for _, r := range g.rules {
		nt[r.lhs] = true
	}
	renum := make([]int, len(g.names))
	terms := 0
	for i, n := range g.names {
		if !nt[n] {
			renum[i] = terms
			terms++
		}
	}
	nts := 0
	for i, n := range g.names {
		if nt[n] {
			renum[i] = nts
			nts++
		}
	}
	var b strings.Builder
	type row struct{ act, def, set int }
	rows := map[string]int{}
	sets := map[string]int{"": 0}
	gotos := map[string]int{}
	var stateRow, stateGoto, rowBase, rowDef, rowSet, gotoBase []int
	var setWords []int
	width := (terms + 31) / 32
	for range width {
		setWords = append(setWords, 0)
	}
	ac, gc := &comb{}, &comb{}
	type pending struct {
		id  int
		row map[int]int
	}
	var ap, gp []pending
	for _, r := range g.table {
		acts, gos := map[int]int{}, map[int]int{}
		count := map[int]int{}
		for i, v := range r {
			if v == 0 {
				continue
			}
			v += g.tabOfs
			if nt[g.names[i]] {
				gos[renum[i]] = v
			} else {
				acts[renum[i]] = v
				if v < 0 {
					count[v]++
				}
			}
		}
		key := fmt.Sprint(acts)
		id, ok := rows[key]
		if !ok {
			id = len(rows)
			rows[key] = id
			def := 0
			for v, n := range count {
				if n > count[def] || n == count[def] && v > def {
					def = v
				}
			}
			words := make([]int, width)
			rest := map[int]int{}
			for k, v := range acts {
				if v == def {
					words[k/32] |= 1 << (k % 32)
				} else {
					rest[k] = v
				}
			}
			set := 0
			if def != 0 {
				sk := fmt.Sprint(words)
				if set, ok = sets[sk]; !ok {
					set = len(sets)
					sets[sk] = set
					setWords = append(setWords, words...)
				}
			}
			rowDef = append(rowDef, def)
			rowSet = append(rowSet, set)
			rowBase = append(rowBase, 0)
			ap = append(ap, pending{id, rest})
		}
		stateRow = append(stateRow, id)
		key = fmt.Sprint(gos)
		id, ok = gotos[key]
		if !ok {
			id = len(gotos)
			gotos[key] = id
			gotoBase = append(gotoBase, 0)
			gp = append(gp, pending{id, gos})
		}
		stateGoto = append(stateGoto, id)
	}
	sort.SliceStable(ap, func(i, j int) bool { return len(ap[i].row) > len(ap[j].row) })
	sort.SliceStable(gp, func(i, j int) bool { return len(gp[i].row) > len(gp[j].row) })
	for _, p := range ap {
		rowBase[p.id] = ac.put(p.row, p.id+1)
	}
	for _, p := range gp {
		gotoBase[p.id] = gc.put(p.row, p.id+1)
	}
	for range terms {
		ac.check = append(ac.check, 0)
		ac.val = append(ac.val, 0)
	}
	var lhs, cnt []int
	for i, r := range g.rules {
		for k, n := range g.names {
			if n == r.lhs {
				lhs = append(lhs, renum[k])
				break
			}
		}
		if len(lhs) == i {
			lhs = append(lhs, 0)
		}
		cnt = append(cnt, len(r.rhs))
	}
	// A state has its row, default, set and bases together.
	fmt.Fprintf(&b, "/// Words in a set of terminals.\npub(crate) const %sSET_WORDS: usize = %d;\n", prefix, width)
	fmt.Fprintf(&b, "#[rustfmt::skip]\npub(crate) static %sSTATES: [State; %d] = [\n", prefix, len(stateRow))
	for i, r := range stateRow {
		fmt.Fprintf(&b, "    State { base: %d, goto_base: %d, mark: %d, default: %d, set: %d },\n", rowBase[r], gotoBase[stateGoto[i]], r+1, rowDef[r], rowSet[r])
	}
	b.WriteString("];\n")
	fmt.Fprintf(&b, "#[rustfmt::skip]\npub(crate) static %sACTIONS: [(u16, i16); %d] = [", prefix, len(ac.val))
	for i := range ac.val {
		if i%16 == 0 {
			b.WriteString("\n    ")
		}
		fmt.Fprintf(&b, "(%d,%d),", ac.check[i], ac.val[i])
	}
	b.WriteString("\n];\n")
	array(&b, prefix+"GOTOS", "u16", gc.val)
	array(&b, prefix+"SETS", "u32", setWords)
	fmt.Fprintf(&b, "#[rustfmt::skip]\npub(crate) static %sRULES: [Rule; %d] = [\n", prefix, len(lhs))
	for i := range lhs {
		fmt.Fprintf(&b, "    Rule { lhs: %d, len: %d, kind: %d },\n", lhs[i], cnt[i], flags[i])
	}
	b.WriteString("];\n")
	// Codes of tokens to numbers of terminals.
	tok := map[int]int{}
	for code, x := range g.xlat {
		if x < len(g.names) && !nt[g.names[x]] {
			tok[code] = renum[x]
		}
	}
	fmt.Println(prefix, "terminals", terms, "comb", len(ac.val), "gotos", len(gc.val), "sets", len(sets), "rows", len(rows))
	return b.String(), tok
}

func (w *world) constOf(path, name string) *types.Const {
	c, _ := w.pkgs[path].types.Scope().Lookup(name).(*types.Const)
	return c
}

// mapLit reads a map with constant keys.
func (w *world) mapLit(path, name string) (keys []string, vals []ast.Expr) {
	for _, f := range w.pkgs[path].files {
		for _, d := range f.Decls {
			g, ok := d.(*ast.GenDecl)
			if !ok {
				continue
			}
			for _, s := range g.Specs {
				v, ok := s.(*ast.ValueSpec)
				if !ok || v.Names[0].Name != name || len(v.Values) == 0 {
					continue
				}
				for _, e := range v.Values[0].(*ast.CompositeLit).Elts {
					kv, ok := e.(*ast.KeyValueExpr)
					if !ok {
						keys, vals = append(keys, ""), append(vals, e)
						continue
					}
					c := w.info.Types[kv.Key].Value
					if c.Kind() == constant.String {
						keys = append(keys, constant.StringVal(c))
					} else {
						keys = append(keys, c.ExactString())
					}
					vals = append(vals, kv.Value)
				}
			}
		}
	}
	return keys, vals
}

const none = 65535

func tokenConst(name string) string { return strings.ToUpper(snake(name)) }

func (m *model) emitTables(g, h *grammar) {
	w := m.w
	flags := func(g *grammar, expr bool) (out []int) {
		for k, r := range g.rules {
			f := 0
			if len(g.cases[k]) > 0 {
				f = 1
				if expr && g.fields[r.lhs] == "expr" {
					f = 2
				}
			} else if len(r.rhs) == 0 {
				f = 1
			}
			out = append(out, f)
		}
		return out
	}
	s1, tok := w.emitGrammar(g, "", flags(g, true))
	s2, htok := w.emitGrammar(h, "HINT_", flags(h, false))
	write("out/tables.rs", header+"use crate::parse::{Rule, State};\n\n"+s1+s2)

	// Tokens.
	var b strings.Builder
	b.WriteString(header + "#![allow(dead_code)]\n\n")
	scope := w.pkgs[base].types.Scope()
	emit := func(g *grammar, tok map[int]int, hint bool) {
		n := max(len(tok), 0)
		codes := make([]int, n+1)
		for c, t := range tok {
			if t < len(codes) {
				codes[t] = c
			}
		}
		pre := ""
		if hint {
			pre = "HINT_"
		}
		chars := make([]int, 128)
		for i := range chars {
			chars[i] = none
			if t, ok := tok[i]; ok {
				chars[i] = t
			}
		}
		chars[0] = tok[g.eof]
		array(&b, pre+"CHARS", "u16", chars)
		array(&b, pre+"CODES", "u32", codes)
	}
	emit(g, tok, false)
	emit(h, htok, true)
	var names []string
	for _, n := range scope.Names() {
		names = append(names, n)
	}
	gt, ht := tokenDecls(w, "parser.y"), tokenDecls(w, "hintparser.y")
	code := func(n string) int {
		c, _ := constant.Int64Val(scope.Lookup(n).(*types.Const).Val())
		return int(c)
	}
	b.WriteString("/// Numbers of terminals of the SQL grammar.\npub(crate) mod t {\n")
	for _, n := range names {
		if gt[n] {
			v, ok := tok[code(n)]
			if !ok {
				v = none
			}
			fmt.Fprintf(&b, "    pub(crate) const %s: u16 = %d;\n", tokenConst(n), v)
		}
	}
	fmt.Fprintf(&b, "    pub(crate) const EOF: u16 = %d;\n    pub(crate) const QUOTED_IDENTIFIER: u16 = %d;\n}\n\n/// Numbers of terminals of the hint grammar.\npub(crate) mod h {\n", tok[g.eof], none-1)
	for _, n := range names {
		if ht[n] {
			v, ok := htok[code(n)]
			if !ok {
				v = none
			}
			fmt.Fprintf(&b, "    pub(crate) const %s: u16 = %d;\n", tokenConst(n), v)
		}
	}
	fmt.Fprintf(&b, "    pub(crate) const EOF: u16 = %d;\n}\n\n", htok[h.eof])
	// Key words.
	type word struct{ plain, fn, win int }
	all := map[string]*word{}
	get := func(k string) *word {
		if all[k] == nil {
			all[k] = &word{none, none, none}
		}
		return all[k]
	}
	num := func(e ast.Expr) int {
		if v, ok := tok[w.intOf(e)]; ok {
			return v
		}
		return none
	}
	ks, vs := w.mapLit(base, "tokenMap")
	for i, k := range ks {
		get(k).plain = num(vs[i])
	}
	ks, vs = w.mapLit(base, "btFuncTokenMap")
	for i, k := range ks {
		get(k).fn = num(vs[i])
	}
	ks, vs = w.mapLit(base, "windowFuncTokenMap")
	for i, k := range ks {
		get(k).win = num(vs[i])
	}
	hash := func(table string, words []string, entry func(k string) string) {
		size := 1
		for size < 4*len(words) {
			size *= 2
		}
		slots := make([]string, size)
		longest := 0
		probes := 0
		for _, k := range words {
			longest = max(longest, len(k))
			i := int(wordHash(k)) & (size - 1)
			for slots[i] != "" {
				i = (i + 1) & (size - 1)
				probes++
			}
			slots[i] = k
		}
		fmt.Println(table, len(words), "words, size", size, "extra probes", probes, "longest", longest)
		fmt.Fprintf(&b, "pub(crate) const %s_LONGEST: usize = %d;\n#[rustfmt::skip]\npub(crate) static %s: [(&str, %s); %d] = [\n", table, longest, table, map[bool]string{true: "[u16; 3]", false: "u16"}[table == "WORDS"], size)
		for _, k := range slots {
			fmt.Fprintf(&b, "    (%q, %s),\n", k, entry(k))
		}
		b.WriteString("];\n")
	}
	hash("WORDS", sorted(all), func(k string) string {
		if k == "" {
			return fmt.Sprintf("[%d, %d, %d]", none, none, none)
		}
		x := all[k]
		return fmt.Sprintf("[%d, %d, %d]", x.plain, x.fn, x.win)
	})
	hints := map[string]int{}
	ks, vs = w.mapLit(base, "hintTokenMap")
	for i, k := range ks {
		hints[k] = htok[w.intOf(vs[i])]
	}
	hash("HINT_WORDS", sorted(hints), func(k string) string {
		if k == "" {
			return strconv.Itoa(none)
		}
		return strconv.Itoa(hints[k])
	})
	b.WriteString("/// The words of MySQL and TiDB: the word, whether it is reserved, and its group.\n#[rustfmt::skip]\npub static KEYWORDS: &[(&str, bool, &str)] = &[\n")
	_, vs = w.mapLit(base, "Keywords")
	for _, v := range vs {
		c := v.(*ast.CompositeLit)
		fmt.Fprintf(&b, "    (%s, %s, %s),\n", w.info.Types[c.Elts[0]].Value.ExactString(), w.info.Types[c.Elts[1]].Value.ExactString(), w.info.Types[c.Elts[2]].Value.ExactString())
	}
	b.WriteString("];\n")
	write("out/tokens.rs", b.String())
	m.emitMysql()
	m.emitErrs()
}

// wordHash is the same as word_hash in lexer.rs.
func wordHash(s string) uint32 {
	h := uint32(len(s))
	for i := 0; i < len(s); i++ {
		h = (h ^ uint32(s[i])) * 0x01000193
	}
	return h ^ h>>15
}

// tokenDecls are the names of tokens in a .y file.
func tokenDecls(w *world, file string) map[string]bool {
	out := map[string]bool{}
	s := readFile(w.dir + "/" + file)
	i, j := strings.Index(s, "\n%}"), strings.Index(s, "\n%%\n")
	head := s[i+3 : j]
	u := strings.Index(head, "%union")
	head = head[u+strings.Index(head[u:], "}")+1:]
	on := false
	for _, t := range lexY(head) {
		switch {
		case t[0] == '%':
			on = t == "%token"
		case t[0] == '<' || t[0] == '"' || t[0] == '\'':
		case on:
			if _, ok := w.pkgs[base].types.Scope().Lookup(t).(*types.Const); ok {
				out[t] = true
			}
		}
	}
	return out
}

func (m *model) emitMysql() {
	w := m.w
	var b strings.Builder
	b.WriteString(header + "//! Numbers of MySQL: types, flags of columns, character sets.\n\n")
	s := w.pkgs[base+"/mysql"].types.Scope()
	for _, n := range s.Names() {
		c, ok := s.Lookup(n).(*types.Const)
		if !ok || m.mysqlConst(n) == "" {
			continue
		}
		ty := "u64"
		if strings.HasPrefix(n, "Type") {
			ty = "u8"
		}
		fmt.Fprintf(&b, "pub const %s: %s = %s;\n", strings.ToUpper(snake(n)), ty, c.Val().ExactString())
	}
	b.WriteString("\n/// Default lengths and numbers of decimals of types in CAST.\npub(crate) static CAST_LENGTHS: &[(u8, i64, i64)] = &[\n")
	ks, vs := w.mapLit(base+"/mysql", "defaultLengthAndDecimalForCast")
	for i, k := range ks {
		c := vs[i].(*ast.CompositeLit)
		fmt.Fprintf(&b, "    (%s, %d, %d),\n", k, w.intOf(c.Elts[0]), w.intOf(c.Elts[1]))
	}
	b.WriteString("];\n\n/// Character sets that are supported: name and default collation.\npub(crate) static SUPPORTED_CHARSETS: &[(&str, &str)] = &[\n")
	ks, vs = w.mapLit(base+"/charset", "CharacterSetInfos")
	for i := range ks {
		c := vs[i].(*ast.CompositeLit)
		fmt.Fprintf(&b, "    (%s, %s),\n", w.info.Types[c.Elts[0]].Value.ExactString(), w.info.Types[c.Elts[1]].Value.ExactString())
	}
	b.WriteString("];\n\n/// All character sets: name and default collation.\npub(crate) static CHARSETS: &[(&str, &str)] = &[\n")
	ks, vs = w.mapLit(base+"/charset", "charsets")
	for i := range ks {
		c := vs[i].(*ast.CompositeLit)
		var name, co string
		for _, e := range c.Elts {
			kv := e.(*ast.KeyValueExpr)
			switch types.ExprString(kv.Key) {
			case "Name":
				name = w.info.Types[kv.Value].Value.ExactString()
			case "DefaultCollation":
				co = w.info.Types[kv.Value].Value.ExactString()
			}
		}
		fmt.Fprintf(&b, "    (%s, %s),\n", name, co)
	}
	b.WriteString("];\n\n/// Collations: name and character set.\npub(crate) static COLLATIONS: &[(&str, &str)] = &[\n")
	_, vs = w.mapLit(base+"/charset", "collations")
	for _, v := range vs {
		c := v.(*ast.CompositeLit)
		fmt.Fprintf(&b, "    (%s, %s),\n", w.info.Types[c.Elts[2]].Value.ExactString(), w.info.Types[c.Elts[1]].Value.ExactString())
	}
	b.WriteString("];\n\n/// Names of SQL modes and their bits.\npub(crate) static SQL_MODES: &[(&str, u64)] = &[\n")
	ks, vs = w.mapLit(base+"/mysql", "Str2SQLMode")
	ks2, vs2 := ks, vs
	for i, k := range ks {
		fmt.Fprintf(&b, "    (%q, %s),\n", k, w.info.Types[vs[i]].Value.ExactString())
	}
	b.WriteString("];\n\n/// Operators: how Restore writes them, whether they are words.\npub(crate) static OPS: &[(u8, &str, &str, bool)] = &[\n")
	ks, vs = w.mapLit(base+"/opcode", "ops")
	rows := map[int]string{}
	for i, k := range ks {
		x := map[string]string{}
		for _, e := range vs[i].(*ast.CompositeLit).Elts {
			kv := e.(*ast.KeyValueExpr)
			x[types.ExprString(kv.Key)] = w.info.Types[kv.Value].Value.ExactString()
		}
		n, err := strconv.Atoi(k)
		check(err)
		rows[n] = fmt.Sprintf("    (%s, %s, %s, %s),\n", k, x["name"], x["literal"], x["isKeyword"])
	}
	for k := 1; k < 64; k++ {
		b.WriteString(rows[k])
	}
	b.WriteString("];\n")
	def := uint64(0)
	str := constant.StringVal(s.Lookup("DefaultSQLMode").(*types.Const).Val())
	for i, k := range ks2 {
		if strings.Contains(","+str+",", ","+k+",") {
			n, _ := constant.Uint64Val(w.info.Types[vs2[i]].Value)
			def |= n
		}
	}
	fmt.Fprintf(&b, "\n/// The SQL mode of a new parser.\npub const MODE_DEFAULT: u64 = %d;\n", def)
	b.WriteString("\n/// Privileges: number and name.\npub(crate) static PRIVILEGES: &[(i64, &str)] = &[\n")
	ks, vs = w.mapLit(base+"/mysql", "Priv2Str")
	for i, k := range ks {
		fmt.Fprintf(&b, "    (%s, %s),\n", k, w.info.Types[vs[i]].Value.ExactString())
	}
	b.WriteString("];\n")
	write("out/mysql.rs", b.String())
}

// emitErrs makes the errors that the parser gives.
func (m *model) emitErrs() {
	w := m.w
	var b strings.Builder
	b.WriteString(header + "#![allow(dead_code)]\n\nuse crate::base::ErrorKind;\n\n")
	seen := map[string]bool{}
	for _, path := range []string{base, base + "/ast", base + "/types", base + "/charset"} {
		for _, f := range w.pkgs[path].files {
			ast.Inspect(f, func(n ast.Node) bool {
				v, ok := n.(*ast.ValueSpec)
				if !ok || len(v.Values) != 1 {
					return true
				}
				c, ok := v.Values[0].(*ast.CallExpr)
				if !ok {
					return true
				}
				fn := types.ExprString(c.Fun)
				if !strings.HasPrefix(fn, "terror.Class") || !strings.HasSuffix(fn, ".NewStd") && !strings.HasSuffix(fn, ".NewStdErr") {
					return true
				}
				code := w.intOf(c.Args[0])
				class := strings.ToLower(strings.TrimPrefix(strings.Split(fn, ".")[1], "Class"))
				if class == "types" {
					class = "types"
				}
				msg := ""
				if strings.HasSuffix(fn, ".NewStdErr") {
					if x, ok := c.Args[1].(*ast.CallExpr); ok {
						msg = constant.StringVal(w.info.Types[x.Args[0]].Value)
					}
				} else {
					msg = mysql.MySQLErrName[uint16(code)].Raw
				}
				name := errName(path, v.Names[0].Name)
				if seen[name] {
					return true
				}
				seen[name] = true
				fmt.Fprintf(&b, "pub(crate) static %s: ErrorKind = ErrorKind { class: %q, code: %d, message: %s };\n", name, class, code, rustString(msg))
				return true
			})
		}
	}
	write("out/errs.rs", b.String())
}

// errName is the name of an error. Package ast has some again, with another class.
func errName(path, name string) string {
	s := strings.ToUpper(snake(name))
	if strings.HasSuffix(path, "/ast") {
		s = "AST_" + s
	}
	return s
}
