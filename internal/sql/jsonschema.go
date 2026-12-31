package sql

import (
	"math"
	"net/url"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file checks documents against a JSON schema: draft 4 for MySQL, and the keywords of
// newer drafts for MariaDB.

const (
	erSchemaKeyword   = 4193
	erSchemaReference = 4194
	erNotAnObject     = 3853
)

// schemaFailure is the first thing in a document that a schema does not allow.
type schemaFailure struct{ keyword, schema, doc string }

func (f *schemaFailure) reason() string {
	return "The JSON document location '" + f.doc + "' failed requirement '" + f.keyword + "' at JSON Schema location '" + f.schema + "'"
}

type schemaCheck struct {
	root  any
	maria bool
	depth int
	regex map[string]*regexp.Regexp
	err   error // about the schema itself
}

// pointer adds a step to a JSON pointer that is part of a URL.
func pointer(at, step string) string {
	step = strings.ReplaceAll(strings.ReplaceAll(step, "~", "~0"), "/", "~1")
	return at + "/" + url.PathEscape(step)
}

func (o jsonObject) get(key string) (any, bool) {
	if i, found := o.find(key); found {
		return o[i].val, true
	}
	return nil, false
}

func (c *schemaCheck) matches(pattern, s string) bool {
	re, known := c.regex[pattern]
	if !known {
		re, _ = regexp.Compile(pattern)
		if c.regex == nil {
			c.regex = map[string]*regexp.Regexp{}
		}
		c.regex[pattern] = re
	}
	if re == nil { // the servers do not complain about such a pattern
		return !c.maria
	}
	return re.MatchString(s)
}

// find returns the schema that a reference within the document leads to.
func (c *schemaCheck) find(ref string) (any, bool) {
	at := c.root
	ref, _ = url.PathUnescape(strings.TrimPrefix(ref, "#"))
	for _, step := range strings.Split(ref, "/")[1:] {
		step = strings.ReplaceAll(strings.ReplaceAll(step, "~1", "/"), "~0", "~")
		var found bool
		switch x := at.(type) {
		case jsonObject:
			at, found = x.get(step)
		case []any:
			i, err := strconv.Atoi(step)
			if found = err == nil && i >= 0 && i < len(x); found {
				at = x[i]
			}
		}
		if !found {
			return nil, false
		}
	}
	return at, true
}

func isJSONNumber(v any) bool { return jsonRank(v) == 1 }

func schemaType(name string, v any) bool {
	switch name {
	case "object":
		return jsonRank(v) == 3
	case "array":
		return jsonRank(v) == 4
	case "string":
		return jsonRank(v) == 2
	case "null":
		return v == nil
	case "boolean":
		return jsonRank(v) == 5
	case "number":
		return isJSONNumber(v)
	case "integer":
		switch v.(type) {
		case int64, uint64:
			return true
		}
	}
	return false
}

// check returns what is wrong with v, or nil.
func (c *schemaCheck) check(schema, v any, at, doc string) *schemaFailure {
	fail := func(keyword string) *schemaFailure { return &schemaFailure{keyword, at, doc} }
	if allowed, isBool := schema.(bool); isBool && c.maria && !allowed {
		return fail("false")
	}
	s, isObject := schema.(jsonObject)
	if !isObject || c.err != nil {
		return nil
	}
	if c.depth++; c.depth > maxJSONDepth {
		c.depth--
		return nil
	}
	defer func() { c.depth-- }()
	if ref, has := s.get("$ref"); has {
		text, isText := ref.(string)
		if isText && !strings.HasPrefix(text, "#") {
			c.err = mysql.NewDefaultError(mysql.ER_NOT_SUPPORTED_YET, "references to external JSON Schema documents")
			return nil
		}
		if to, found := c.find(text); isText && found {
			return c.check(to, v, "#"+strings.TrimPrefix(text, "#"), doc)
		}
		return nil
	}
	if kinds, has := s.get("type"); has {
		list, isList := kinds.([]any)
		if !isList {
			list = []any{kinds}
		}
		if !slices.ContainsFunc(list, func(k any) bool { name, _ := k.(string); return schemaType(name, v) }) {
			return fail("type")
		}
	}
	var f *schemaFailure
	switch x := v.(type) {
	case string:
		f = c.checkText(s, x, fail)
	case []any:
		f = c.checkArray(s, x, at, doc, fail)
	case jsonObject:
		f = c.checkObject(s, x, at, doc, fail)
	default:
		if isJSONNumber(v) {
			f = c.checkNumber(s, v, fail)
		}
	}
	if f == nil && c.maria {
		f = c.checkRest(s, v, at, doc)
	}
	if f != nil || c.err != nil {
		return f
	}
	if list, has := s.get("enum"); has {
		if a, isList := list.([]any); isList && !slices.ContainsFunc(a, func(e any) bool { return compareJSON(e, v) == 0 }) {
			return fail("enum")
		}
	}
	if want, has := s.get("const"); has && c.maria && compareJSON(want, v) != 0 {
		return fail("const")
	}
	passes := func(key string) (n, of int, has bool) {
		list, has := s.get(key)
		a, _ := list.([]any)
		if !has || len(a) == 0 {
			return 0, 0, false
		}
		for i, sub := range a {
			if c.check(sub, v, pointer(pointer(at, key), strconv.Itoa(i)), doc) == nil {
				n++
			}
		}
		return n, len(a), true
	}
	if n, of, has := passes("allOf"); has && n < of {
		return fail("allOf")
	}
	if n, _, has := passes("anyOf"); has && n == 0 {
		return fail("anyOf")
	}
	if n, _, has := passes("oneOf"); has && n != 1 {
		return fail("oneOf")
	}
	if sub, has := s.get("not"); has && c.check(sub, v, pointer(at, "not"), doc) == nil && c.err == nil {
		return fail("not")
	}
	if cond, has := s.get("if"); has && c.maria {
		next := "then"
		if c.check(cond, v, pointer(at, "if"), doc) != nil {
			next = "else"
		}
		if sub, has := s.get(next); has {
			return c.check(sub, v, pointer(at, next), doc)
		}
	}
	return nil
}

// limit returns the value of a keyword that is a number.
func (c *schemaCheck) limit(s jsonObject, key string) (any, bool) {
	n, has := s.get(key)
	return n, has && isJSONNumber(n)
}

// size checks a number of characters, items or members.
func (c *schemaCheck) size(s jsonObject, least, most string, n int, fail func(string) *schemaFailure) *schemaFailure {
	if limit, has := c.limit(s, least); has && compareJSON(int64(n), limit) < 0 {
		return fail(least)
	}
	if limit, has := c.limit(s, most); has && compareJSON(int64(n), limit) > 0 {
		return fail(most)
	}
	return nil
}

func (c *schemaCheck) checkText(s jsonObject, v string, fail func(string) *schemaFailure) *schemaFailure {
	if f := c.size(s, "minLength", "maxLength", utf8.RuneCountInString(v), fail); f != nil {
		return f
	}
	if p, has := s.get("pattern"); has {
		if pattern, isText := p.(string); isText && !c.matches(pattern, v) {
			return fail("pattern")
		}
	}
	return nil
}

func (c *schemaCheck) checkNumber(s jsonObject, v any, fail func(string) *schemaFailure) *schemaFailure {
	for _, k := range []struct {
		key, exclusive string
		sign           int
	}{{"minimum", "exclusiveMinimum", 1}, {"maximum", "exclusiveMaximum", -1}} {
		limit, has := c.limit(s, k.key)
		way := 1
		if has {
			way = compareJSON(v, limit) * k.sign
		}
		if c.maria {
			if limit, has := c.limit(s, k.exclusive); has && compareJSON(v, limit)*k.sign <= 0 {
				return fail(k.exclusive)
			}
		} else if x, _ := s.get(k.exclusive); x == true && way == 0 {
			way = -1
		}
		if way < 0 {
			return fail(k.key)
		}
	}
	if m, has := c.limit(s, "multipleOf"); has {
		unit, n := jsonNumeric(m).Float(), jsonNumeric(v).Float()
		whole, isWhole := m.(int64)
		if of, both := v.(int64); c.maria && isWhole && both {
			if of%whole != 0 {
				return fail("multipleOf")
			}
		} else if unit > 0 {
			if q := n / unit; math.Abs(q-math.Round(q)) > 1e-9*math.Max(1, math.Abs(q)) {
				return fail("multipleOf")
			}
		}
	}
	return nil
}

func (c *schemaCheck) checkArray(s jsonObject, v []any, at, doc string, fail func(string) *schemaFailure) *schemaFailure {
	items, _ := s.get("items")
	list, isList := items.([]any)
	first, rest, restKey := []any(nil), items, "items"
	if c.maria {
		if p, has := s.get("prefixItems"); has {
			first, _ = p.([]any)
			if more, has := s.get("additionalItems"); has && rest == nil {
				rest, restKey = more, "additionalItems"
			}
		}
	} else if isList {
		first, restKey = list, "additionalItems"
		rest, _ = s.get(restKey)
	}
	firstKey := "items"
	if c.maria {
		firstKey = "prefixItems"
	}
	unique, _ := s.get("uniqueItems")
	for i, x := range v {
		here := pointer(doc, strconv.Itoa(i))
		if unique == true && slices.ContainsFunc(v[:i], func(y any) bool { return compareJSON(x, y) == 0 }) {
			return &schemaFailure{"uniqueItems", at, here}
		}
		var f *schemaFailure
		switch {
		case i < len(first):
			f = c.check(first[i], x, pointer(pointer(at, firstKey), strconv.Itoa(i)), here)
		case rest == false:
			f = &schemaFailure{restKey, at, here}
		default:
			f = c.check(rest, x, pointer(at, restKey), here)
		}
		if f != nil {
			return f
		}
	}
	if sub, has := s.get("contains"); has && c.maria {
		n := 0
		for _, x := range v {
			if c.check(sub, x, at, doc) == nil {
				n++
			}
		}
		if least, has := c.limit(s, "minContains"); has && compareJSON(int64(n), least) < 0 || !has && n == 0 {
			return fail("contains")
		}
		if most, has := c.limit(s, "maxContains"); has && compareJSON(int64(n), most) > 0 {
			return fail("contains")
		}
	}
	return c.size(s, "minItems", "maxItems", len(v), fail)
}

func (c *schemaCheck) checkObject(s, v jsonObject, at, doc string, fail func(string) *schemaFailure) *schemaFailure {
	object := func(key string) jsonObject {
		x, _ := s.get(key)
		o, _ := x.(jsonObject)
		return o
	}
	properties, patterns := object("properties"), object("patternProperties")
	more, hasMore := s.get("additionalProperties")
	names, hasNames := s.get("propertyNames")
	for _, m := range v {
		here, known := pointer(doc, m.key), false
		if hasNames && c.maria {
			if c.check(names, m.key, at, doc) != nil {
				return fail("propertyNames")
			}
		}
		if sub, has := properties.get(m.key); has {
			known = true
			if f := c.check(sub, m.val, pointer(pointer(at, "properties"), m.key), here); f != nil {
				return f
			}
		}
		for _, p := range patterns {
			if c.matches(p.key, m.key) {
				known = true
				if c.check(p.val, m.val, at, here) != nil {
					return &schemaFailure{"patternProperties", at, here}
				}
			}
		}
		if hasMore && !known {
			if more == false {
				return &schemaFailure{"additionalProperties", at, here}
			}
			if f := c.check(more, m.val, pointer(at, "additionalProperties"), here); f != nil {
				return f
			}
		}
	}
	lacks := func(list any) bool {
		names, _ := list.([]any)
		return slices.ContainsFunc(names, func(n any) bool {
			name, isText := n.(string)
			_, has := v.get(name)
			return isText && !has
		})
	}
	if list, has := s.get("required"); has && lacks(list) {
		return fail("required")
	}
	if f := c.size(s, "minProperties", "maxProperties", len(v), fail); f != nil {
		return f
	}
	keyword := "dependencies"
	if c.maria {
		keyword = "dependentRequired"
	}
	for _, d := range object(keyword) {
		if _, has := v.get(d.key); !has {
			continue
		}
		if _, isList := d.val.([]any); isList && lacks(d.val) || !isList && c.check(d.val, v, at, doc) != nil {
			return fail(keyword)
		}
	}
	if c.maria {
		for _, d := range object("dependentSchemas") {
			if _, has := v.get(d.key); has && c.check(d.val, v, at, doc) != nil {
				return fail("dependentSchemas")
			}
		}
	}
	return nil
}

func schemaFunction(name string, t typ, result func(c *jsonCall, f *schemaFailure) store.Value) function {
	return jsonFunction(name, 2, 2, 2, t, func(c *jsonCall) (store.Value, error) {
		schema, err := c.doc(0)
		if err != nil {
			return store.Value{}, err
		}
		if _, isObject := schema.(jsonObject); !isObject {
			return store.Value{}, stated(erNotAnObject, "22032", "Invalid JSON type in argument 1 to function "+name+"; an object is required.")
		}
		doc, err := c.doc(1)
		if err != nil {
			return store.Value{}, err
		}
		check := &schemaCheck{root: schema}
		f := check.check(schema, doc, "#", "#")
		return result(c, f), check.err
	})
}

func init() {
	functions["json_schema_valid"] = schemaFunction("json_schema_valid", typ{kind: store.Int, truth: true, length: 1}, func(c *jsonCall, f *schemaFailure) store.Value {
		if f != nil && c.env != nil && c.env.execution != nil {
			c.env.mu.Lock()
			c.env.unfit = f.reason()
			c.env.mu.Unlock()
		}
		return boolean(f == nil)
	})
	functions["json_schema_validation_report"] = schemaFunction("json_schema_validation_report", jsonType, func(_ *jsonCall, f *schemaFailure) store.Value {
		if f == nil {
			return jsonValue(jsonObject{{key: "valid", val: true}})
		}
		return jsonValue(jsonObject{{key: "valid", val: false}, {key: "reason", val: f.reason()}, {key: "schema-location", val: f.schema},
			{key: "document-location", val: f.doc}, {key: "schema-failed-keyword", val: f.keyword}})
	})
	valid := func(args []*expr) *expr {
		var last atomic.Pointer[mariaSchema] // nearly always, all documents have the same schema
		return applyIn(typ{kind: store.Int, truth: true, length: 1}, true, args, func(e *env, a []store.Value) (store.Value, error) {
			c := &nodeCall{"json_schema_valid", args, a, e}
			schema := last.Load()
			if text := a[0].String(); schema == nil || schema.text != text {
				if c.doc(0) == nil {
					return store.Value{}, nil
				}
				schema = &mariaSchema{text: strings.Clone(text), regex: map[string]*regexp.Regexp{}}
				doc, _ := parseJSON(text)
				schema.doc, schema.err = schema.prepare(doc)
				last.Store(schema)
			}
			if schema.err != nil {
				return store.Value{}, schema.err
			}
			if c.doc(1) == nil {
				return boolean(false), nil
			}
			doc, _ := parseJSON(a[1].String())
			check := &schemaCheck{root: schema.doc, maria: true, regex: schema.regex}
			return boolean(check.check(schema.doc, doc, "#", "#") == nil), nil
		})
	}
	mariaJSON["json_schema_valid"] = function{2, 2, valid}
}
