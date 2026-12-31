package sql

import (
	"regexp"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
)

// mariaSchema is a schema that has been checked. MariaDB complains about keywords with
// values that they cannot have, whether or not a document needs them.
type mariaSchema struct {
	text  string
	doc   any
	regex map[string]*regexp.Regexp // all that are in it
	err   error
}

// schemaKeywords are the keywords that MariaDB knows in upper or lower case, and what their
// values are: a schema, one that can be true or false, a list or an object of schemas, a
// number, a size, true or false, a text, names, or an object of names.
var schemaKeywords = map[string]string{}

func init() {
	for kind, names := range map[string]string{
		"schema":  "if then else not contains propertyNames",
		"allowed": "items additionalItems unevaluatedItems additionalProperties unevaluatedProperties",
		"list":    "allOf anyOf oneOf prefixItems",
		"object":  "properties patternProperties dependentSchemas",
		"number":  "minimum maximum exclusiveMinimum exclusiveMaximum multipleOf",
		"size":    "minLength maxLength minItems maxItems minContains maxContains minProperties maxProperties",
		"bool":    "uniqueItems",
		"text":    "pattern",
		"names":   "required",
		"needs":   "dependentRequired",
		"other":   "type enum const",
		"refused": "$ref $id $anchor $defs",
	} {
		for _, name := range strings.Fields(names) {
			schemaKeywords[strings.ToLower(name)] = kind + " " + name
		}
	}
}

// prepare checks a schema, and writes its keywords as the standard has them.
func (m *mariaSchema) prepare(schema any) (any, error) {
	s, isObject := schema.(jsonObject)
	if !isObject {
		return schema, nil
	}
	out := make(jsonObject, len(s))
	for i, member := range s {
		kind, name, known := strings.Cut(schemaKeywords[strings.ToLower(member.key)], " ")
		if out[i] = member; !known {
			continue
		}
		out[i].key = name
		if kind == "refused" {
			return nil, mysql.NewError(erSchemaReference, name+" keyword is not supported")
		}
		val, fits, err := m.value(kind, name, member.val)
		if err != nil {
			return nil, err
		}
		if !fits {
			return nil, mysql.NewError(erSchemaKeyword, "Invalid value for keyword "+name)
		}
		out[i].val = val
	}
	return normalObject(out), nil
}

func (m *mariaSchema) value(kind, name string, v any) (_ any, fits bool, err error) {
	list, isList := v.([]any)
	object, isObject := v.(jsonObject)
	_, isBool := v.(bool)
	switch kind {
	case "schema", "allowed":
		if !isObject {
			return v, isBool && kind == "allowed", nil
		}
		v, err = m.prepare(v)
	case "list":
		if !isList {
			return v, false, nil
		}
		out := make([]any, len(list))
		for i, x := range list {
			if out[i], err = m.prepare(x); err != nil {
				return nil, false, err
			}
		}
		v = out
	case "object":
		if !isObject {
			return v, false, nil
		}
		out := slices.Clone(object)
		for i, x := range object {
			if name == "patternProperties" {
				m.compile(x.key)
			}
			if out[i].val, err = m.prepare(x.val); err != nil {
				return nil, false, err
			}
		}
		v = out
	case "number":
		return v, isJSONNumber(v) && (name != "multipleOf" || compareJSON(v, int64(0)) > 0), nil
	case "size":
		return v, isJSONNumber(v) && compareJSON(v, int64(0)) >= 0, nil
	case "bool":
		return v, isBool, nil
	case "text":
		text, isText := v.(string)
		if isText {
			m.compile(text)
		}
		return v, isText, nil
	case "names":
		return v, areNames(v), nil
	case "needs":
		return v, isObject && !slices.ContainsFunc(object, func(x jsonMember) bool { return !areNames(x.val) }), nil
	default:
		return v, fitsKeyword(name, v), nil
	}
	return v, err == nil, err
}

func (m *mariaSchema) compile(pattern string) {
	m.regex[pattern], _ = regexp.Compile(pattern)
}

func areNames(v any) bool {
	list, isList := v.([]any)
	return isList && !slices.ContainsFunc(list, func(x any) bool { _, isText := x.(string); return !isText })
}

func fitsKeyword(name string, v any) bool {
	list, isList := v.([]any)
	switch name {
	case "type":
		if !isList {
			list = []any{v}
		}
		return !slices.ContainsFunc(list, func(k any) bool {
			name, _ := k.(string)
			return !slices.Contains([]string{"object", "array", "string", "null", "boolean", "number", "integer"}, name)
		})
	case "enum":
		for i, x := range list {
			if slices.ContainsFunc(list[:i], func(y any) bool { return compareJSON(x, y) == 0 }) {
				return false
			}
		}
		return len(list) > 0
	}
	return true
}

// seen are the members or items of a value that some keyword was about.
type seen struct {
	keys  map[string]bool
	items int
	all   bool
}

// look finds out what a schema says something about, for unevaluatedProperties and
// unevaluatedItems.
func (c *schemaCheck) look(s jsonObject, v any, at *seen) {
	object, isObject := v.(jsonObject)
	list, _ := v.([]any)
	if isObject {
		properties, _ := s.get("properties")
		patterns, _ := s.get("patternProperties")
		named, _ := properties.(jsonObject)
		matched, _ := patterns.(jsonObject)
		for _, m := range object {
			if _, has := named.get(m.key); has || slices.ContainsFunc(matched, func(p jsonMember) bool { return c.matches(p.key, m.key) }) {
				at.keys[m.key] = true
			}
		}
		_, more := s.get("additionalProperties")
		_, rest := s.get("unevaluatedProperties")
		at.all = at.all || more || rest
	} else {
		first, _ := s.get("prefixItems")
		prefix, _ := first.([]any)
		at.items = max(at.items, min(len(prefix), len(list)))
		_, items := s.get("items")
		_, more := s.get("additionalItems")
		_, rest := s.get("unevaluatedItems")
		at.all = at.all || items || more || rest
	}
	within := func(sub any) bool {
		o, _ := sub.(jsonObject)
		if c.check(sub, v, "#", "#") != nil {
			return false
		}
		c.look(o, v, at)
		return true
	}
	for _, key := range []string{"allOf", "anyOf", "oneOf"} {
		x, _ := s.get(key)
		subs, _ := x.([]any)
		for _, sub := range subs {
			within(sub)
		}
	}
	if cond, has := s.get("if"); has {
		next := "else"
		if within(cond) {
			next = "then"
		}
		if sub, has := s.get(next); has {
			within(sub)
		}
	}
	if x, has := s.get("dependentSchemas"); has && isObject {
		for _, d := range x.(jsonObject) {
			if _, has := object.get(d.key); has {
				within(d.val)
			}
		}
	}
}

// checkRest checks what no other keyword of the schema was about.
func (c *schemaCheck) checkRest(s jsonObject, v any, at, doc string) *schemaFailure {
	object, isObject := v.(jsonObject)
	keyword := "unevaluatedItems"
	if isObject {
		keyword = "unevaluatedProperties"
	}
	sub, has := s.get(keyword)
	if !has {
		return nil
	}
	own := slices.DeleteFunc(slices.Clone(s), func(m jsonMember) bool { return m.key == keyword })
	known := &seen{keys: map[string]bool{}}
	if c.look(own, v, known); known.all {
		return nil
	}
	fits := func(x any) bool { return c.check(sub, x, at, doc) == nil }
	if isObject {
		for _, m := range object {
			if !known.keys[m.key] && !fits(m.val) {
				return &schemaFailure{keyword, at, doc}
			}
		}
		return nil
	}
	list, _ := v.([]any)
	for _, x := range list[known.items:] {
		if !fits(x) {
			return &schemaFailure{keyword, at, doc}
		}
	}
	return nil
}
