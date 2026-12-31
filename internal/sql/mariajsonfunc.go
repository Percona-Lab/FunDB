package sql

import (
	"math"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// jsonness tells whether a text is a document, which only MariaDB asks for: MySQL has a type
// of its own for them.
type jsonness uint8

const (
	noJSON       jsonness = iota
	asDocument            // a column with CHECK (json_valid(...)), or the result of a JSON function
	extractedDoc          // of JSON_EXTRACT, which is what it stands for in comparisons
)

// nodeCall is one evaluation of a JSON function of MariaDB.
type nodeCall struct {
	name string
	args []*expr
	vals []store.Value
	env  *env
}

// complain adds a warning about argument i.
func (c *nodeCall) complain(level string, i int, f *jsonFault) {
	if c.env != nil && c.env.execution != nil {
		c.env.warn(level, f.code, f.message(c.name, i))
	}
}

// message tells what is wrong with argument i of a function.
func (f *jsonFault) message(function string, i int) string {
	where, message := "argument "+strconv.Itoa(i+1)+" to function '"+function+"'", ""
	switch f.code {
	case jsonBroken:
		message = "Broken JSON string in " + where
	case jsonDisallowed:
		message = "Character disallowed in JSON in " + where
	case jsonEnds:
		message = "Unexpected end of JSON text in " + where
	case jsonSyntax:
		message = "Syntax error in JSON text in " + where
	case jsonEscape:
		message = "Incorrect escaping in JSON text in " + where
	case jsonPathEnds:
		message = "Unexpected end of JSON path in " + where
	case jsonPathSyntax:
		message = "Syntax error in JSON path in " + where
	case jsonNoWildcard:
		message = "Wildcards or range in JSON path not allowed in " + where
	case jsonOneOrAll:
		message = "Argument " + strconv.Itoa(i+1) + " to function '" + function + "' must be \"one\" or \"all\"."
	case jsonNoRoot:
		message = "Path expression '$' is not allowed in " + where + "."
	}
	switch f.code {
	case jsonBroken, jsonDisallowed, jsonSyntax, jsonEscape, jsonPathSyntax:
		message += " at position " + strconv.Itoa(f.at)
	}
	return message
}

// doc returns argument i as a document, or nil after a warning.
func (c *nodeCall) doc(i int) *jsonNode {
	n, f := parseNode(c.vals[i].String())
	if f != nil {
		c.complain("Warning", i, f)
		return nil
	}
	return n
}

// path returns the path in argument i.
func (c *nodeCall) path(i int, wild bool) ([]jsonLeg, bool) {
	legs, f := parseNodePath(c.vals[i].String())
	if f == nil && !wild && wildPath(legs) {
		f = &jsonFault{code: jsonNoWildcard}
	}
	if f != nil {
		c.complain("Warning", i, f)
		return nil, false
	}
	return legs, true
}

// member writes argument i as a part of a document.
func (c *nodeCall) member(b []byte, i int) []byte { return appendMember(b, c.args[i], c.vals[i]) }

func appendMember(b []byte, e *expr, v store.Value) []byte {
	switch {
	case v.IsNull():
		return append(b, "null"...)
	case v.K == store.JSON, e.json != noJSON:
		return append(b, v.String()...)
	case e.truth && v.IsInteger():
		return strconv.AppendBool(b, v.N != 0)
	case v.IsInteger(), v.K == store.Decimal:
		return append(b, v.String()...)
	case v.K == store.Float:
		if f := v.Float(); f == math.Trunc(f) && math.Abs(f) < 1e15 {
			return strconv.AppendFloat(b, f, 'f', -1, 64)
		}
		return append(b, v.String()...)
	}
	return appendJSONText(b, v.String())
}

// memberNode is argument i as a node, or nil after a warning.
func (c *nodeCall) memberNode(i int) *jsonNode {
	if c.vals[i].K != store.JSON && c.args[i].json == noJSON {
		n, _ := parseNode(string(c.member(nil, i)))
		return n
	}
	return c.doc(i)
}

// nodeFunction returns a function whose result is NULL if one of its first strict arguments is.
func nodeFunction(name string, low, high, strict int, t typ, f func(c *nodeCall) store.Value) function {
	return function{low, high, func(args []*expr) *expr {
		t := t
		if t.kind == store.String && t.coll == 0 && t.length > 12 || t.json != noJSON {
			from := textOf(args)
			if t.firm = min(from.firm, implicit); from.kind == store.String {
				t.coll = from.coll
			}
		}
		return applyIn(t, false, args, func(e *env, a []store.Value) (store.Value, error) {
			for i, v := range a {
				if i < strict && v.IsNull() {
					return v, nil
				}
			}
			return f(&nodeCall{name, args, a, e}), nil
		})
	}}
}

var (
	textJSON  = typ{kind: store.String, length: math.MaxUint32 / 4, json: asDocument}
	plainJSON = typ{kind: store.String, length: math.MaxUint32 / 4, coll: store.BinaryPad}
)

// nodeSetter is JSON_SET, JSON_INSERT or JSON_REPLACE.
func nodeSetter(name string, kind jsonChangeKind) function {
	return nodeModifier(name, func(c *nodeCall, doc *jsonNode, legs []jsonLeg, v *jsonNode) bool {
		doc.set(legs, v, kind)
		return true
	})
}

// nodeModifier is for functions that change documents at paths.
func nodeModifier(name string, change func(c *nodeCall, doc *jsonNode, legs []jsonLeg, v *jsonNode) bool) function {
	return nodeFunction(name, 3, many, 1, textJSON, func(c *nodeCall) store.Value {
		doc := c.doc(0)
		if doc == nil {
			return store.Value{}
		}
		for i := 1; i+1 < len(c.vals); i += 2 {
			if c.vals[i].IsNull() {
				return store.Value{}
			}
			legs, ok := c.path(i, false)
			if !ok {
				return store.Value{}
			}
			v := c.memberNode(i + 1)
			if v == nil || !change(c, doc, legs, v) {
				return store.Value{}
			}
		}
		return store.StringValue(doc.loose())
	})
}

func nodeMerger(name string, merge func(a, b *jsonNode) *jsonNode) function {
	return nodeFunction(name, 2, many, 0, textJSON, func(c *nodeCall) store.Value {
		var doc *jsonNode
		null := false
		for i, v := range c.vals {
			if v.IsNull() {
				null = true
				continue
			}
			d := c.doc(i)
			switch {
			case d == nil:
				return store.Value{}
			case i == 0 || null && name == "json_merge_patch" && d.kind != '{':
				doc, null = d, false
			case !null:
				doc = merge(doc, d)
			}
		}
		if null {
			return store.Value{}
		}
		return store.StringValue(doc.loose())
	})
}

func nodeExtract(c *nodeCall) store.Value {
	doc := c.doc(0)
	if doc == nil {
		return store.Value{}
	}
	var found []*jsonNode
	single := len(c.vals) == 2
	paths := make([][]jsonLeg, 0, 2)
	for i := 1; i < len(c.vals); i++ {
		if c.vals[i].IsNull() {
			return store.Value{}
		}
		legs, ok := c.path(i, true)
		if !ok {
			return store.Value{}
		}
		single = single && !wildPath(legs)
		paths = append(paths, legs)
	}
	if single {
		if v := doc.first(paths[0]); v != nil {
			return store.Value{K: store.String, S: v.loose(), N: extractedMark}
		}
		return store.Value{}
	}
	for _, legs := range paths {
		doc.find(legs, func(v *jsonNode) bool { found = append(found, v); return true })
	}
	if len(found) == 0 {
		return store.Value{}
	}
	slices.SortStableFunc(found, func(a, b *jsonNode) int { return a.at - b.at })
	return listOf(found)
}

func listOf(items []*jsonNode) store.Value {
	return store.StringValue((&jsonNode{kind: '[', items: items}).loose())
}

func (c *nodeCall) oneOrAll(i int) (all, ok bool) {
	switch strings.ToLower(c.vals[i].String()) {
	case "one":
		return false, true
	case "all":
		return true, true
	}
	c.complain("Warning", i, &jsonFault{code: jsonOneOrAll})
	return false, false
}

func nodeSearch(c *nodeCall) store.Value {
	all, ok := c.oneOrAll(1)
	if !ok {
		return store.Value{}
	}
	doc := c.doc(0)
	if doc == nil {
		return store.Value{}
	}
	escape := '\\'
	if len(c.vals) > 3 && !c.vals[3].IsNull() && c.vals[3].String() != "" {
		escape = []rune(c.vals[3].String())[0]
	}
	coll := c.args[0].coll
	if coll == 0 {
		coll = store.IgnoreCase
	}
	match := store.LikePattern(c.vals[2].String(), escape, coll)
	within := map[*jsonNode]bool{}
	for i := 4; i < len(c.vals); i++ {
		if c.vals[i].IsNull() {
			return store.Value{}
		}
		legs, ok := c.path(i, true)
		if !ok {
			return store.Value{}
		}
		doc.find(legs, func(v *jsonNode) bool { within[v] = true; return true })
	}
	var found []*jsonNode
	var walk func(v *jsonNode, path string, inside bool)
	walk = func(v *jsonNode, path string, inside bool) {
		if len(found) > 0 && !all {
			return
		}
		if inside = inside || within[v]; v.scalar() {
			if inside && match(v.text()) {
				found = append(found, &jsonNode{kind: '"', raw: `"` + path + `"`})
			}
			return
		}
		for i, x := range v.items {
			if v.kind == '{' {
				walk(x, path+"."+v.keys[i], inside)
			} else {
				walk(x, path+"["+strconv.Itoa(i)+"]", inside)
			}
		}
	}
	walk(doc, "$", len(c.vals) <= 4)
	switch len(found) {
	case 0:
		return store.Value{}
	case 1:
		return store.StringValue(found[0].raw)
	}
	return listOf(found)
}

// part returns what the path in argument i leads to in document 0 if there is one, and
// whether the function goes on.
func (c *nodeCall) part(i int) (n *jsonNode, ok bool) {
	doc := c.doc(0)
	if doc == nil || i >= len(c.vals) {
		return doc, doc != nil
	}
	legs, ok := c.path(i, false)
	if !ok {
		return nil, false
	}
	n = doc.first(legs)
	return n, true
}

// mariaJSON has the functions that work on documents the way MariaDB does.
var mariaJSON = map[string]function{}

func init() {
	truth := typ{kind: store.Int, truth: true, length: 1}
	number := typ{kind: store.Int, length: 10}
	extracted := textJSON
	extracted.json = extractedDoc
	normalJSON := plainJSON
	normalJSON.json = asDocument
	sameText := typ{kind: store.String, length: math.MaxUint32 / 4}
	null := store.Value{}
	numberOf := func(n int) store.Value { return store.IntValue(int64(n)) }
	add := func(name string, low, high, strict int, t typ, f func(c *nodeCall) store.Value) {
		mariaJSON[name] = nodeFunction(name, low, high, strict, t, f)
	}
	for name, f := range map[string]function{
		"json_set":     nodeSetter("json_set", jsonChangeKind{true, true}),
		"json_insert":  nodeSetter("json_insert", jsonChangeKind{false, true}),
		"json_replace": nodeSetter("json_replace", jsonChangeKind{true, false}),
		"json_array_append": nodeModifier("json_array_append", func(_ *nodeCall, doc *jsonNode, legs []jsonLeg, v *jsonNode) bool {
			at := doc.first(legs)
			if at == nil {
				return false
			}
			if at.kind != '[' {
				old := *at
				*at = jsonNode{kind: '[', at: old.at, items: []*jsonNode{&old}}
			}
			at.items = append(at.items, v)
			return true
		}),
		"json_array_insert": nodeModifier("json_array_insert", func(_ *nodeCall, doc *jsonNode, legs []jsonLeg, v *jsonNode) bool {
			if len(legs) == 0 || legs[len(legs)-1].kind != '[' {
				return false
			}
			if at := doc.first(legs[:len(legs)-1]); at != nil && at.kind == '[' {
				i := legs[len(legs)-1].from
				if i < 0 {
					i += len(at.items) + 1
				}
				if i >= 0 {
					at.items = slices.Insert(at.items, min(i, len(at.items)), v)
				}
			}
			return true
		}),
		"json_merge_preserve": nodeMerger("json_merge_preserve", mergeNodes),
		"json_merge":          nodeMerger("json_merge_preserve", mergeNodes),
		"json_merge_patch":    nodeMerger("json_merge_patch", patchNode),
	} {
		mariaJSON[name] = f
	}
	add("json_valid", 1, 1, 1, truth, func(c *nodeCall) store.Value {
		if f := faultOf(c.vals[0].String()); f != nil {
			c.complain("Note", 0, f)
			return boolean(false)
		}
		return boolean(true)
	})
	add("json_type", 1, 1, 1, typ{kind: store.String, length: 12}, func(c *nodeCall) store.Value {
		doc := c.doc(0)
		if doc == nil {
			return null
		}
		return store.StringValue(doc.typeName())
	})
	add("json_extract", 2, many, 1, extracted, nodeExtract)
	add("json_unquote", 1, 1, 1, plainJSON, func(c *nodeCall) store.Value {
		s := c.vals[0].String()
		if t := strings.TrimLeft(s, " \t\r\n"); t == "" || t[0] != '"' {
			return store.StringValue(s)
		}
		p := &nodeParser{s: s}
		n := p.value()
		if p.fault != nil {
			c.complain("Warning", 0, p.fault)
			return store.StringValue(s)
		}
		return store.StringValue(n.text())
	})
	mariaJSON["json_quote"] = function{1, 1, func(args []*expr) *expr {
		t := plainJSON
		t.length = args[0].chars()*6 + 2
		return applyIn(t, true, args, func(_ *env, a []store.Value) (store.Value, error) {
			if !args[0].isText() && !args[0].isList() {
				return null, nil
			}
			return store.StringValue(string(appendJSONText(nil, a[0].String()))), nil
		})
	}}
	build := func(name string, f func(c *nodeCall) (store.Value, error)) {
		mariaJSON[name] = function{0, many, func(args []*expr) *expr {
			t := textJSON
			t.length, t.notNull = 2, true
			from := textOf(args)
			if t.firm = min(from.firm, implicit); from.kind == store.String {
				t.coll = from.coll
			}
			for _, a := range args {
				t.length += a.chars() + 7
			}
			return applyIn(t, false, args, func(e *env, a []store.Value) (store.Value, error) { return f(&nodeCall{name, args, a, e}) })
		}}
	}
	build("json_array", func(c *nodeCall) (store.Value, error) {
		b := []byte{'['}
		for i := range c.vals {
			if i > 0 {
				b = append(b, ", "...)
			}
			b = c.member(b, i)
		}
		return store.StringValue(string(append(b, ']'))), nil
	})
	build("json_object", func(c *nodeCall) (store.Value, error) {
		if len(c.vals)%2 != 0 {
			return null, mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, "json_object")
		}
		b := []byte{'{'}
		for i := 0; i < len(c.vals); i += 2 {
			if i > 0 {
				b = append(b, ", "...)
			}
			key := ""
			if !c.vals[i].IsNull() {
				key = c.vals[i].String()
			}
			b = c.member(append(appendJSONText(b, key), ": "...), i+1)
		}
		return store.StringValue(string(append(b, '}'))), nil
	})
	add("json_remove", 2, many, many, textJSON, func(c *nodeCall) store.Value {
		doc := c.doc(0)
		if doc == nil {
			return null
		}
		for i := 1; i < len(c.vals); i++ {
			legs, ok := c.path(i, false)
			if !ok {
				return null
			}
			if len(legs) == 0 {
				c.complain("Warning", i, &jsonFault{code: jsonNoRoot})
				return null
			}
			doc.remove(legs)
		}
		return store.StringValue(doc.loose())
	})
	add("json_contains", 2, 3, 3, truth, func(c *nodeCall) store.Value {
		part, ok := c.part(2)
		if !ok {
			return null
		}
		want := c.doc(1)
		if want == nil {
			return null
		}
		return boolean(part != nil && part.holds(want))
	})
	add("json_overlaps", 2, 2, 2, truth, func(c *nodeCall) store.Value {
		a := c.doc(0)
		if a == nil {
			return null
		}
		b := c.doc(1)
		return boolean(b != nil && a.overlaps(b))
	})
	add("json_contains_path", 3, many, 2, truth, func(c *nodeCall) store.Value {
		all, ok := c.oneOrAll(1)
		if !ok {
			return null
		}
		doc := c.doc(0)
		if doc == nil {
			return null
		}
		result := all
		for i := 2; i < len(c.vals); i++ {
			if c.vals[i].IsNull() {
				return null
			}
			legs, ok := c.path(i, true)
			if !ok {
				return null
			}
			if found := doc.first(legs) != nil; found != all {
				result = found
			}
		}
		return boolean(result)
	})
	add("json_exists", 2, 2, 2, truth, func(c *nodeCall) store.Value {
		doc := c.doc(0)
		if doc == nil {
			return null
		}
		legs, ok := c.path(1, true)
		if !ok {
			return null
		}
		return boolean(doc.first(legs) != nil)
	})
	add("json_keys", 1, 2, 2, sameText, func(c *nodeCall) store.Value {
		part, _ := c.part(1)
		if part == nil || part.kind != '{' {
			return null
		}
		var keys []*jsonNode
		seen := map[string]bool{}
		for _, k := range part.keys {
			if !seen[k] {
				seen[k] = true
				keys = append(keys, &jsonNode{kind: '"', raw: `"` + k + `"`})
			}
		}
		return listOf(keys)
	})
	add("json_length", 1, 2, 2, number, func(c *nodeCall) store.Value {
		part, _ := c.part(1)
		switch {
		case part == nil:
			return null
		case part.scalar():
			return numberOf(1)
		}
		return numberOf(len(part.items))
	})
	add("json_depth", 1, 1, 1, number, func(c *nodeCall) store.Value {
		doc := c.doc(0)
		if doc == nil {
			return null
		}
		return numberOf(doc.depth())
	})
	add("json_search", 3, many, 3, textJSON, nodeSearch)
	written := func(name string, tab int) {
		high := 1
		if tab >= 0 {
			high = 2
		}
		add(name, 1, high, 1, textJSON, func(c *nodeCall) store.Value {
			doc, tab := c.doc(0), tab
			if doc == nil {
				return null
			}
			if len(c.vals) == 2 {
				if c.vals[1].IsNull() {
					return null
				}
				tab = int(min(max(whole(toNumber(c.vals[1])), 0), mostTabs))
			}
			return store.StringValue(string(doc.append(nil, tab, 0)))
		})
	}
	written("json_loose", jsonLoose)
	written("json_compact", jsonCompact)
	written("json_detailed", jsonTabWidth)
	written("json_pretty", jsonTabWidth)
	add("json_value", 2, 2, 2, sameText, func(c *nodeCall) store.Value {
		doc := c.doc(0)
		if doc == nil {
			return null
		}
		legs, ok := c.path(1, false)
		if !ok {
			return null
		}
		var found *jsonNode
		doc.find(legs, func(v *jsonNode) bool {
			if v.scalar() {
				found = v
			}
			return found == nil
		})
		return scalarText(found)
	})
	add("json_query", 2, 2, 2, textJSON, func(c *nodeCall) store.Value {
		doc := c.doc(0)
		if doc == nil {
			return null
		}
		legs, ok := c.path(1, true)
		if !ok {
			return null
		}
		result := null
		doc.find(legs, func(v *jsonNode) bool {
			if !v.scalar() {
				result = store.StringValue(v.raw)
			}
			return v.scalar()
		})
		return result
	})
	add("json_normalize", 1, 1, 1, normalJSON, func(c *nodeCall) store.Value {
		doc := c.doc(0)
		if doc == nil {
			return null
		}
		return store.StringValue(string(doc.normal(nil)))
	})
	add("json_equals", 2, 2, 2, truth, func(c *nodeCall) store.Value {
		a := c.doc(0)
		if a == nil {
			return null
		}
		b := c.doc(1)
		if b == nil {
			return null
		}
		return boolean(string(a.normal(nil)) == string(b.normal(nil)))
	})
	add("json_array_intersect", 2, 2, 2, textJSON, func(c *nodeCall) store.Value {
		b := c.doc(1)
		if b != nil && b.kind != '[' {
			c.complain("Warning", 1, &jsonFault{jsonSyntax, 1})
			return null
		}
		a := c.doc(0)
		if a == nil || b == nil || a.kind != '[' {
			return null
		}
		have := map[string]int{}
		for _, x := range a.items {
			have[string(x.normal(nil))]++
		}
		var both []*jsonNode
		for _, x := range b.items {
			if key := string(x.normal(nil)); have[key] > 0 {
				have[key]--
				both = append(both, x)
			}
		}
		if both == nil {
			return null
		}
		return listOf(both)
	})
	add("json_object_to_array", 1, 1, 1, textJSON, func(c *nodeCall) store.Value {
		doc := c.doc(0)
		if doc == nil || doc.kind != '{' {
			return null
		}
		var pairs []*jsonNode
		for i, v := range doc.items {
			pairs = append(pairs, &jsonNode{kind: '[', items: []*jsonNode{{kind: '"', raw: `"` + doc.keys[i] + `"`}, v}})
		}
		return listOf(pairs)
	})
	add("json_object_filter_keys", 2, 2, 2, textJSON, func(c *nodeCall) store.Value {
		doc, keys := c.doc(0), c.doc(1)
		if doc == nil || keys == nil || doc.kind != '{' || keys.kind != '[' {
			return null
		}
		coll := textOf(c.args).coll
		out := &jsonNode{kind: '{'}
		for i, k := range doc.keys {
			if slices.ContainsFunc(keys.items, func(x *jsonNode) bool {
				return x.kind == '"' && store.CompareText(x.raw[1:len(x.raw)-1], k, coll) == 0
			}) {
				out.keys, out.items = append(out.keys, k), append(out.items, doc.items[i])
			}
		}
		if len(out.keys) == 0 {
			return null
		}
		return store.StringValue(out.loose())
	})
	add("json_key_value", 2, 2, 2, textJSON, func(c *nodeCall) store.Value {
		doc := c.doc(0)
		if doc == nil {
			return null
		}
		legs, ok := c.path(1, true)
		if !ok {
			return null
		}
		part := doc.first(legs)
		if part == nil || part.kind != '{' {
			return null
		}
		var pairs []*jsonNode
		for i, v := range part.items {
			pairs = append(pairs, &jsonNode{kind: '{', keys: []string{"key", "value"}, items: []*jsonNode{{kind: '"', raw: `"` + part.keys[i] + `"`}, {kind: '0', raw: v.raw}}})
		}
		return listOf(pairs)
	})
}

// scalarText is what JSON_VALUE makes of a value.
func scalarText(n *jsonNode) store.Value {
	switch {
	case n == nil || n.kind == 'n':
		return store.Value{}
	case n.kind == 't':
		return store.StringValue("1")
	case n.kind == 'f':
		return store.StringValue("0")
	}
	return store.StringValue(n.text())
}

// asCompared is what e, which is compared with other, stands for: MariaDB takes the text of a
// string that JSON_EXTRACT returns.
func asCompared(e, other *expr) *expr {
	if e.json != extractedDoc || other.json == extractedDoc || other.isTime() || other.kind == store.Time || other.isInteger() || other.kind == store.Decimal || other.kind == store.Float {
		return e
	}
	t := e.typ
	t.json = noJSON
	return apply(t, true, []*expr{e}, func(a []store.Value) (store.Value, error) {
		if n, f := parseNode(a[0].S); f == nil && n.kind == '"' {
			return store.StringValue(n.text()), nil
		}
		return a[0], nil
	})
}

// extractedMark in N of a text tells that it comes from JSON_EXTRACT, which matters for its
// number.
const extractedMark = 1

// documentNumber is what the result of JSON_EXTRACT is in a calculation.
func documentNumber(s string) store.Value {
	n, f := parseNode(s)
	switch {
	case f != nil:
		return toNumber(store.StringValue(s))
	case n.kind == 't':
		return store.IntValue(1)
	case !n.scalar(), n.kind == 'f', n.kind == 'n':
		return store.IntValue(0)
	}
	return toNumber(store.StringValue(n.text()))
}

// castNode is CAST(... AS JSON), which MariaDB does not know.
var castNode = nodeFunction("cast_as_json", 1, 1, 1, textJSON, func(c *nodeCall) store.Value {
	if c.args[0].isText() {
		if n := c.doc(0); n != nil {
			return store.StringValue(n.loose())
		}
		return store.Value{}
	}
	return store.StringValue(string(c.member(nil, 0)))
})

// jsonMark is the separator of the GROUP_CONCAT that JSON_ARRAYAGG is to the parser if it has
// DISTINCT, ORDER BY or LIMIT.
const jsonMark = "\x06"

// arrayCuts makes such a JSON_ARRAYAGG a GROUP_CONCAT.
func (t tokens) arrayCuts() (cuts []cut) {
	for i := range t.list {
		if !t.at(i, "JSON_ARRAYAGG", "(") || t.at(i-1, ".") {
			continue
		}
		end, depth, more := t.closing(i+1), 0, t.at(i+2, "DISTINCT")
		if end == len(t.list) {
			continue
		}
		for j := i + 1; j < end; j++ {
			switch {
			case t.at(j, "("):
				depth++
			case t.at(j, ")"):
				depth--
			case depth == 1:
				more = more || t.at(j, "ORDER", "BY") || t.at(j, "LIMIT")
			}
		}
		if !more {
			continue
		}
		cuts = append(cuts, cut{t.start(i), t.after(i), "GROUP_CONCAT"})
		if limit, ok := t.concatLimit(i + 1); ok {
			limit[0].text = strings.Replace(limit[0].text, ";,'", ";"+jsonMark+"'", 1)
			cuts = append(cuts, limit...)
		} else {
			cuts = append(cuts, cut{t.start(end), t.start(end), " SEPARATOR '" + jsonMark + "'"})
		}
	}
	return cuts
}

// addText adds to a JSON_ARRAYAGG or JSON_OBJECTAGG of MariaDB.
func (t *total) addText(a *aggregate, e *env, v store.Value) error {
	var p part
	switch {
	case a.kind == aggJSONObject:
		if v.IsNull() {
			return nil
		}
		val, err := a.args[1].eval(e)
		if err != nil {
			return err
		}
		p.text = string(appendMember(append(appendJSONText(nil, v.String()), ':'), a.args[1], a.args[1].coerce(val)))
	default:
		p.text = string(appendMember(nil, a.arg, v))
	}
	if a.distinct {
		weight := string(appendWeight(nil, v, false))
		if _, dup := t.seen[weight]; dup {
			return nil
		}
		t.note(weight, store.Value{})
		p.key = weight
	}
	if len(a.order) > 0 {
		var key []byte
		for _, o := range a.order {
			k, err := o.eval(e)
			if err != nil {
				return err
			}
			key = appendWeight(key, o.coerce(k), o.desc)
		}
		p.key = string(key)
	}
	t.count++
	t.parts = append(t.parts, p)
	return e.grow(2*len(p.text) + 2*len(p.key) + 64)
}

// joined is the result of what addText has gathered.
func (t *total) joined(a *aggregate) store.Value {
	parts := t.parts
	if len(a.order) > 0 || a.distinct {
		parts = slices.Clone(parts)
		slices.SortStableFunc(parts, func(x, y part) int { return strings.Compare(x.key, y.key) })
	}
	if a.limited {
		parts = parts[min(a.offset, uint64(len(parts))):]
		parts = parts[:min(a.count, uint64(len(parts)))]
	}
	begin, between, end := "[", ",", "]"
	if a.kind == aggJSONObject {
		begin, between, end = "{", ", ", "}"
	}
	var b strings.Builder
	b.WriteString(begin)
	for i, p := range parts {
		if i > 0 {
			b.WriteString(between)
		}
		b.WriteString(p.text)
	}
	b.WriteString(end)
	return a.result.coerce(store.StringValue(b.String()))
}

// asText makes a a function of MariaDB, whose result is a text.
func (a *aggregate) asText(s *Session) typ {
	a.text = true
	t := textOf(a.args)
	if t.kind != store.String || !slices.ContainsFunc(a.args, func(e *expr) bool { return e.comparesAsText() }) {
		t = typ{kind: store.String, coll: s.text}
	}
	t.length, t.json, t.notNull = 1<<22-1, asDocument, false
	a.result = t
	return t
}

// addNodes is add for MariaDB.
func (t *jsonRows) addNodes(plan *jsonPlan, v *jsonNode, row store.Row) (err error) {
	number := int64(0)
	v.find(plan.path, func(item *jsonNode) bool {
		number++
		row := slices.Clone(row)
		for _, c := range plan.cols {
			if row[c.at], err = t.nodeValue(c, item, number); err != nil {
				return false
			}
		}
		before := len(t.rows)
		for _, n := range plan.nested {
			if err = t.addNodes(n, item, row); err != nil {
				return false
			}
		}
		if len(t.rows) == before {
			t.rows = append(t.rows, row)
			if err = t.session.interrupted(); err == nil {
				err = t.keep(row)
			}
		}
		return err == nil
	})
	return err
}

const (
	erNodeNotSet      = 4176
	erNodeAlias       = 4177
	erNodeNotScalar   = 4178
	erNodeManyMatches = 4179
)

// nodeValue is value for MariaDB, where only documents and several matches are errors: other
// values are changed to fit, with a warning.
func (t *jsonRows) nodeValue(c *jsonColumn, item *jsonNode, number int64) (store.Value, error) {
	if c.kind == 'o' {
		return store.IntValue(number), nil
	}
	fit := func(v store.Value) (store.Value, error) {
		return assignIn(t.execution, c.Column, v, len(t.rows)+1, true)
	}
	otherwise := func(o jsonOtherwise, code uint16, message string) (store.Value, error) {
		switch o.kind {
		case 'e':
			return store.Value{}, mysql.NewError(code, strings.ReplaceAll(strings.ReplaceAll(message, "%c", "'"+c.Name+"'"), "%t", "JSON_TABLE '"+t.alias+"'"))
		case 'd':
			return fit(store.StringValue(o.text))
		}
		return store.Value{}, nil
	}
	var found []*jsonNode
	item.find(c.path, func(v *jsonNode) bool { found = append(found, v); return len(found) < 2 })
	if c.kind != 'e' && len(found) == 2 && !wildPath(c.path) {
		found = found[:1]
	}
	switch {
	case c.kind == 'e':
		return fit(boolean(len(found) > 0))
	case len(found) == 0:
		return otherwise(c.onEmpty, erNodeNotSet, "Field %c can't be set for %t.")
	case len(found) > 1:
		return otherwise(c.onError, erNodeManyMatches, "Can't store multiple matches of the path in the column %c of %t.")
	case c.document:
		return store.StringValue(found[0].raw).Collated(c.Collation), nil
	case !found[0].scalar():
		return otherwise(c.onError, erNodeNotScalar, "Can't store an array or an object in the scalar column %c of %t.")
	case found[0].kind == 'n':
		return store.Value{}, nil
	}
	v := store.StringValue(found[0].text())
	if !c.Type.IsText() {
		v = scalarText(found[0]) // 1 for true
	}
	return fit(v)
}
